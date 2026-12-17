#!/usr/bin/env node
import pg from "pg";

const HELP = `Usage: node scripts/migrate-byo-to-managed.mjs [options]

Options:
  --dry-run                 Plan migrations without GitHub or database writes (default)
  --apply                   Mirror and promote repositories
  --workspace <slug>        Limit to one workspace
  --repo <owner/name>       Limit to one GitHub repository
  --repo-slug <slug>        Override the managed public slug (one candidate only)
  --json                    Print machine-readable output
  --help                    Show this help
`;

function parseArgs(argv) {
  const out = { dryRun: true, json: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") out.help = true;
    else if (arg === "--dry-run") out.dryRun = true;
    else if (arg === "--apply") out.dryRun = false;
    else if (arg === "--json") out.json = true;
    else if (["--workspace", "--repo", "--repo-slug"].includes(arg)) {
      const value = argv[++i];
      if (!value) throw new Error(`${arg} requires a value`);
      out[{ "--workspace": "workspaceSlug", "--repo": "githubRepo", "--repo-slug": "repoSlugOverride" }[arg]] = value;
    } else throw new Error(`unknown option: ${arg}`);
  }
  return out;
}

function cleanError(error) {
  return error instanceof Error ? error.message.replace(/Bearer\s+\S+/gi, "Bearer [redacted]").slice(0, 500) : "migration failed";
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) { process.stdout.write(HELP); return; }
  const { DATABASE_URL, GITHUB_APP_ID, GITHUB_APP_PRIVATE_KEY } = process.env;
  if (!DATABASE_URL) throw new Error("DATABASE_URL is missing");
  if (!GITHUB_APP_ID || !GITHUB_APP_PRIVATE_KEY) throw new Error("GITHUB_APP_ID and GITHUB_APP_PRIVATE_KEY are required");

  const [{ createGitHubClient, createTokenProvider, parsePrivateKey }, storageMod, configMod, migrationMod] = await Promise.all([
    import("../lib/github-app.ts"),
    import("../lib/github-storage.ts"),
    import("../lib/github-storage-config.ts"),
    import("../lib/storage-migration.ts"),
  ]);
  const config = configMod.parseStorageConfig(process.env);
  if (config.mode === "disabled") throw new Error("managed storage is disabled");
  const byot = createTokenProvider({
    appId: GITHUB_APP_ID,
    privateKey: () => parsePrivateKey(GITHUB_APP_PRIVATE_KEY),
    client: createGitHubClient({ apiUrl: process.env.GITHUB_API_URL || "https://api.github.com", webUrl: process.env.GITHUB_WEB_URL || "https://github.com", fetch }),
  });
  const storageTokens = storageMod.createStorageTokenProvider({ appId: config.appId, privateKey: () => parsePrivateKey(config.privateKey), apiUrl: process.env.GITHUB_API_URL, fetch });
  const storage = storageMod.createStorageClient({ tokens: storageTokens, apiUrl: process.env.GITHUB_API_URL, maxRetries: config.maxRetries });
  const client = new pg.Client({ connectionString: DATABASE_URL, connectionTimeoutMillis: 10_000 });
  await client.connect();
  const store = createPgStore(client);
  const api = (process.env.GITHUB_API_URL || "https://api.github.com").replace(/\/+$/, "");
  const readRef = async ({ githubRepo, branch, token }) => {
    const response = await fetch(`${api}/repos/${githubRepo.split("/").map(encodeURIComponent).join("/")}/git/ref/heads/${encodeURIComponent(branch)}`, { headers: { Accept: "application/vnd.github+json", Authorization: `token ${token}`, "X-GitHub-Api-Version": "2022-11-28" } });
    if (response.status === 404) return null;
    if (!response.ok) throw new Error(`GitHub ref unavailable (${response.status})`);
    const sha = (await response.json())?.object?.sha;
    return typeof sha === "string" && sha ? sha : null;
  };
  const result = await migrationMod.migrateByoRepos({
    store,
    config,
    storage,
    readInstallationToken: async (id, repo) => {
      if (!Number.isInteger(repo.githubRepoId)) throw new Error("source repository id is unavailable");
      return (await byot.readToken({ installationId: id, githubRepoId: repo.githubRepoId, githubRepo: repo.githubRepo })).token;
    },
    readRef,
    mirror: migrationMod.mirrorGitRepository,
    storageToken: async ({ installationId, repoName }) => (await storageTokens.repoWriteToken({ installationId, storageRepoName: repoName })).token,
  }, { dryRun: args.dryRun, workspaceSlug: args.workspaceSlug, githubRepo: args.githubRepo, repoSlugOverride: args.repoSlugOverride });
  process.stdout.write(args.json ? `${JSON.stringify(result)}\n` : `${result.dryRun ? "Dry-run" : "Migration"} complete: ${result.migrated} migrated, ${result.conflicts} conflicts, ${result.skipped} skipped\n`);
  await client.end();
}

function createPgStore(client) {
  const repoCols = `id, workspace_id, storage_provider, repo_slug, github_app_installation_id, github_repo, github_repo_id, storage_org, storage_installation_id, storage_repo_name, storage_repo_id, provisioning_state, provisioning_error, default_branch, private, enabled`;
  const repo = (r) => ({ id: String(r.id), workspaceId: String(r.workspace_id), storageProvider: r.storage_provider, repoSlug: r.repo_slug, installationId: r.github_app_installation_id == null ? null : Number(r.github_app_installation_id), githubRepo: String(r.github_repo), githubRepoId: r.github_repo_id == null ? null : Number(r.github_repo_id), storageOrg: r.storage_org, storageInstallationId: r.storage_installation_id == null ? null : Number(r.storage_installation_id), storageRepoName: r.storage_repo_name, storageRepoId: r.storage_repo_id == null ? null : Number(r.storage_repo_id), provisioningState: r.provisioning_state, provisioningError: r.provisioning_error, defaultBranch: String(r.default_branch), private: Boolean(r.private), enabled: Boolean(r.enabled) });
  return {
    async listByoRepos(filter = {}) {
      const params = []; const where = ["r.storage_provider = 'byo_github'"];
      if (filter.workspaceSlug) { params.push(filter.workspaceSlug.toLowerCase()); where.push(`lower(w.slug) = $${params.length}`); }
      if (filter.githubRepo) { params.push(filter.githubRepo.toLowerCase()); where.push(`lower(r.github_repo) = $${params.length}`); }
      const { rows } = await client.query(`SELECT ${repoCols}, w.id AS workspace_id, w.org_id, w.slug, w.name, i.status AS installation_status, (SELECT count(*)::int FROM workspace_service_accounts s WHERE s.repo_id=r.id) AS service_account_count, COALESCE((SELECT array_agg(m.repo_slug ORDER BY m.repo_slug) FROM workspace_repos m WHERE m.workspace_id=r.workspace_id AND m.storage_provider='managed_github' AND m.repo_slug IS NOT NULL), ARRAY[]::text[]) AS existing_managed_slugs FROM workspace_repos r JOIN workspaces w ON w.id=r.workspace_id LEFT JOIN github_installations i ON i.installation_id=r.github_app_installation_id AND i.workspace_id=r.workspace_id WHERE ${where.join(" AND ")} ORDER BY w.slug,r.github_repo`, params);
      return rows.map((r) => ({ repo: repo(r), workspace: { id: String(r.workspace_id), orgId: String(r.org_id), slug: String(r.slug), name: String(r.name) }, installationStatus: r.installation_status == null ? null : String(r.installation_status), serviceAccountCount: Number(r.service_account_count), existingManagedSlugs: (r.existing_managed_slugs || []).map(String) }));
    },
    async countManagedReposByShard() { const { rows } = await client.query("SELECT storage_installation_id, count(*)::int AS count FROM workspace_repos WHERE storage_provider='managed_github' GROUP BY storage_installation_id"); return new Map(rows.filter((r) => r.storage_installation_id != null).map((r) => [Number(r.storage_installation_id), Number(r.count)])); },
    async promoteByoRepoToManaged(input) { const { rows } = await client.query(`UPDATE workspace_repos SET storage_provider='managed_github', github_app_installation_id=NULL, private=true, repo_slug=$2, storage_org=$3, storage_installation_id=$4, storage_repo_name=$5, storage_repo_id=$6, github_repo=$3 || '/' || $5, github_repo_id=$6, default_branch=$7, provisioning_state='ready', provisioning_error=NULL, updated_at=now() WHERE id=$1 AND storage_provider='byo_github' RETURNING ${repoCols}`, [input.repoId, input.repoSlug.toLowerCase(), input.storageOrg.toLowerCase(), input.storageInstallationId, input.storageRepoName, input.storageRepoId, input.defaultBranch]); return rows[0] ? repo(rows[0]) : null; },
  };
}

main().catch((error) => { console.error(`migrate-byo-to-managed: ${cleanError(error)}`); process.exitCode = 1; });
