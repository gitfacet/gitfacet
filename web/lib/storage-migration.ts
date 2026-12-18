import { chmod, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { spawn } from "node:child_process";
import type { ByoMigrationCandidate, RepoRecord, Store } from "./store.ts";
import { generateOpaqueRepoName, type StorageRepo } from "./github-storage.ts";
import { selectStorageShard, type StorageConfig, type StorageShard } from "./github-storage-config.ts";
import { isManagedRepoSlug, replicaName } from "./workspace-paths.ts";
import { purgeGateway as defaultPurgeGateway, type GatewayPurgeOperation } from "./gateway-purge.ts";

export type MigrationAction = "plan" | "conflict" | "skip";
export type MigrationPlan = {
  action: MigrationAction;
  reason?: string;
  repoId: string;
  workspaceSlug: string;
  repoSlug: string | null;
  serviceAccountCount: number;
  sourceRepo: string;
  targetPublicRepo: string | null;
  oldCacheTarget: string;
  selectedShard?: Pick<StorageShard, "org" | "installationId">;
};

export type MigrationResult = MigrationPlan & {
  migrated?: boolean;
  storageRepoName?: string;
  gatewayPurged?: boolean;
};

export type StorageMigrationDeps = {
  store: Store;
  config: Pick<StorageConfig, "shards">;
  storage: {
    createPrivateRepo(input: { installationId: number; org: string; repoName: string }): Promise<StorageRepo>;
    deletePrivateRepo?(input: { installationId: number; org: string; repoName: string }): Promise<boolean>;
  };
  /** Read token for the existing BYO repository. */
  readInstallationToken(installationId: number, repo: RepoRecord): Promise<string>;
  /** Read a branch head from a GitHub repository. */
  readRef(input: { githubRepo: string; branch: string; token: string }): Promise<string | null>;
  /** Mirrors one branch without exposing either token in argv, URLs, or errors. */
  mirror(input: { sourceRepo: string; targetRepo: string; branch: string; sourceToken: string; targetToken: string }): Promise<void>;
  /** Token scoped to the newly created storage repository. */
  storageToken?(input: { installationId: number; repoName: string }): Promise<string>;
  purgeGateway?(operation: GatewayPurgeOperation): Promise<boolean>;
  now?: () => number;
};

export function safeMigrationMessage(error: unknown, secrets: string[] = []): string {
  let message = error instanceof Error && error.message ? error.message : "migration failed";
  for (const secret of secrets) {
    if (!secret) continue;
    message = message.split(secret).join("[redacted]");
    const basic = Buffer.from(`x-access-token:${secret}`, "utf8").toString("base64");
    message = message.split(basic).join("[redacted]");
  }
  return message
    .replace(/postgres(?:ql)?:\/\/\S+/gi, "[redacted-db-url]")
    .replace(/(?:Bearer|Basic|token|password|secret)[=: ]+[^\s,;]+/gi, "$1 [redacted]")
    .slice(0, 200);
}

/** Derives a public managed slug from an owner/name repository. */
export function deriveManagedSlugForByo(
  githubRepo: string,
  existingSlugs: Iterable<string>,
  override?: string,
): string {
  const name = githubRepo.split("/")[1]?.toLowerCase() ?? "";
  const existing = new Set([...existingSlugs].map((slug) => slug.toLowerCase()));
  const candidate = override?.toLowerCase() ?? name;
  if (!isManagedRepoSlug(candidate)) {
    throw new Error("invalid or reserved managed repository slug");
  }
  if (existing.has(candidate)) throw new Error("managed repository slug already exists");
  return candidate;
}

/** Builds a hardened Git subprocess environment passing GitHub Smart HTTP auth via config env. */
export function gitMirrorEnv(token: string, pathEnv = process.env.PATH ?? "/usr/bin:/bin"): Record<string, string> {
  const basic = Buffer.from(`x-access-token:${token}`, "utf8").toString("base64");
  return {
    PATH: pathEnv,
    HOME: "/nonexistent",
    GIT_TERMINAL_PROMPT: "0",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: "/dev/null",
    GIT_ALLOW_PROTOCOL: "http:https",
    GIT_CONFIG_COUNT: "4",
    GIT_CONFIG_KEY_0: "http.extraHeader",
    GIT_CONFIG_VALUE_0: `Authorization: Basic ${basic}`,
    GIT_CONFIG_KEY_1: "http.followRedirects",
    GIT_CONFIG_VALUE_1: "false",
    GIT_CONFIG_KEY_2: "core.hooksPath",
    GIT_CONFIG_VALUE_2: "/dev/null",
    GIT_CONFIG_KEY_3: "credential.helper",
    GIT_CONFIG_VALUE_3: "",
  };
}

export async function runGit(args: string[], cwd: string, token: string, timeoutMs?: number): Promise<void> {
  await new Promise<void>((resolve, reject) => {
    const child = spawn("git", args, {
      cwd,
      env: gitMirrorEnv(token) as NodeJS.ProcessEnv,
      stdio: "ignore",
      detached: !!timeoutMs && process.platform !== "win32",
    });
    const timer = timeoutMs && setTimeout(() => {
      if (!child.pid) return;
      try {
        if (process.platform === "win32") child.kill("SIGKILL");
        else process.kill(-child.pid, "SIGKILL");
      } catch {
        // Already exited.
      }
    }, timeoutMs);
    child.on("error", () => reject(new Error("git mirror unavailable")));
    child.on("close", (code: number | null) => {
      if (timer) clearTimeout(timer);
      if (code === 0) resolve();
      else reject(new Error("git mirror failed"));
    });
  });
}

/** Hardened branch mirror used by the operator migration. */
export async function mirrorGitRepository(input: {
  sourceRepo: string;
  targetRepo: string;
  branch: string;
  sourceToken: string;
  targetToken: string;
  githubUrl?: string;
}): Promise<void> {
  const root = await mkdtemp(`${tmpdir()}/gitfacet-migrate-`);
  await chmod(root, 0o700);
  try {
    const base = (input.githubUrl ?? "https://github.com").replace(/\/+$/, "");
    const source = `${base}/${input.sourceRepo}.git`;
    const target = `${base}/${input.targetRepo}.git`;
    await runGit(["init", "--bare", "--quiet"], root, input.sourceToken);
    await runGit(["-c", "protocol.file.allow=never", "fetch", "--no-tags", source, `refs/heads/${input.branch}:refs/heads/${input.branch}`], root, input.sourceToken);
    await runGit(["-c", "protocol.file.allow=never", "push", target, `refs/heads/${input.branch}:refs/heads/${input.branch}`], root, input.targetToken);
  } finally {
    await rm(root, { recursive: true, force: true }).catch(() => undefined);
  }
}

/** Wires runtime dependencies cleanly for the CLI migration script with static TypeScript checks. */
export function createCliMigrationDeps(input: {
  store: Store;
  config: Pick<StorageConfig, "shards">;
  storage: StorageMigrationDeps["storage"];
  byot: { readToken(target: { installationId: number; githubRepoId: number; githubRepo: string }): Promise<string> };
  storageTokens: { repoWriteToken(target: { installationId: number; storageRepoName: string }): Promise<{ token: string }> };
  apiUrl?: string;
  webUrl?: string;
  fetchImpl?: typeof fetch;
  mirrorFn?: (arg: { sourceRepo: string; targetRepo: string; branch: string; sourceToken: string; targetToken: string; githubUrl?: string }) => Promise<void>;
  purgeGateway?: StorageMigrationDeps["purgeGateway"];
}): StorageMigrationDeps {
  const api = (input.apiUrl || "https://api.github.com").replace(/\/+$/, "");
  const githubUrl = (input.webUrl || "https://github.com").replace(/\/+$/, "");
  const fetcher = input.fetchImpl ?? fetch;
  const mirrorImpl = input.mirrorFn ?? mirrorGitRepository;
  return {
    store: input.store,
    config: input.config,
    storage: input.storage,
    readInstallationToken: async (installationId, repo) => {
      if (!Number.isInteger(repo.githubRepoId)) throw new Error("source repository id is unavailable");
      return input.byot.readToken({ installationId, githubRepoId: repo.githubRepoId!, githubRepo: repo.githubRepo });
    },
    readRef: async ({ githubRepo, branch, token }) => {
      const response = await fetcher(`${api}/repos/${githubRepo.split("/").map(encodeURIComponent).join("/")}/git/ref/heads/${encodeURIComponent(branch)}`, {
        headers: {
          Accept: "application/vnd.github+json",
          Authorization: `token ${token}`,
          "X-GitHub-Api-Version": "2022-11-28",
        },
      });
      if (response.status === 404) return null;
      if (!response.ok) throw new Error(`GitHub ref unavailable (${response.status})`);
      const sha = ((await response.json()) as { object?: { sha?: unknown } })?.object?.sha;
      return typeof sha === "string" && sha ? sha : null;
    },
    mirror: (args) => mirrorImpl({ ...args, githubUrl }),
    storageToken: async ({ installationId, repoName }) => (await input.storageTokens.repoWriteToken({ installationId, storageRepoName: repoName })).token,
    ...(input.purgeGateway ? { purgeGateway: input.purgeGateway } : {}),
  };
}

function initialPlan(candidate: ByoMigrationCandidate, slug: string | null, shard?: StorageShard, action: MigrationAction = "plan", reason?: string): MigrationPlan {
  return {
    action,
    ...(reason ? { reason } : {}),
    repoId: candidate.repo.id,
    workspaceSlug: candidate.workspace.slug,
    repoSlug: slug,
    serviceAccountCount: candidate.serviceAccountCount,
    sourceRepo: candidate.repo.githubRepo,
    targetPublicRepo: slug ? `${candidate.workspace.slug}/${slug}` : null,
    oldCacheTarget: replicaName(candidate.workspace.slug, candidate.repo.githubRepo),
    ...(shard ? { selectedShard: { org: shard.org, installationId: shard.installationId } } : {}),
  };
}

export async function migrateByoRepos(
  deps: StorageMigrationDeps,
  options: { dryRun?: boolean; workspaceSlug?: string; githubRepo?: string; repoSlugOverride?: string; maxMoveRetries?: number } = {},
): Promise<{ dryRun: boolean; candidates: MigrationResult[]; migrated: number; conflicts: number; skipped: number }> {
  const dryRun = options.dryRun !== false;
  const candidates = await deps.store.listByoRepos({ workspaceSlug: options.workspaceSlug, githubRepo: options.githubRepo });
  if (options.repoSlugOverride && candidates.length > 1) throw new Error("--repo-slug requires exactly one matching repository");
  if (candidates.length === 0) return { dryRun, candidates: [], migrated: 0, conflicts: 0, skipped: 0 };
  const counts = await deps.store.countManagedReposByShard();
  const claimedSlugsByWorkspace = new Map<string, Set<string>>();
  const results: MigrationResult[] = [];
  for (const candidate of candidates) {
    const oldCacheTarget = replicaName(candidate.workspace.slug, candidate.repo.githubRepo);
    let knownSlugs = claimedSlugsByWorkspace.get(candidate.workspace.id);
    if (!knownSlugs) {
      knownSlugs = new Set(candidate.existingManagedSlugs.map((s) => s.toLowerCase()));
      claimedSlugsByWorkspace.set(candidate.workspace.id, knownSlugs);
    }
    let slug: string;
    try {
      slug = deriveManagedSlugForByo(candidate.repo.githubRepo, knownSlugs, options.repoSlugOverride);
    } catch (error) {
      results.push(initialPlan(candidate, null, undefined, "conflict", safeMigrationMessage(error)));
      continue;
    }
    if (candidate.installationStatus !== "active" || candidate.repo.installationId == null) {
      results.push(initialPlan(candidate, slug, undefined, "skip", "BYO GitHub installation is inactive or missing"));
      continue;
    }
    let shard: StorageShard;
    try { shard = selectStorageShard(deps.config.shards, counts); } catch { results.push(initialPlan(candidate, slug, undefined, "conflict", "no storage shard is available")); continue; }
    counts.set(shard.installationId, (counts.get(shard.installationId) ?? 0) + 1);
    knownSlugs.add(slug);
    if (dryRun) { results.push(initialPlan(candidate, slug, shard)); continue; }

    let created: { org: string; installationId: number; repoName: string } | null = null;
    const secrets: string[] = [];
    try {
      const sourceToken = await deps.readInstallationToken(candidate.repo.installationId, candidate.repo);
      secrets.push(sourceToken);
      const initialSha = await deps.readRef({ githubRepo: candidate.repo.githubRepo, branch: candidate.repo.defaultBranch, token: sourceToken });
      if (!initialSha) throw new Error("source branch is unavailable");
      const repoName = generateOpaqueRepoName(deps.now?.());
      const createdRepo = await deps.storage.createPrivateRepo({ installationId: shard.installationId, org: shard.org, repoName });
      if ((createdRepo as StorageRepo & { recovered?: boolean }).recovered) throw new Error("storage repository already existed");
      created = { org: shard.org, installationId: shard.installationId, repoName };
      if (!createdRepo.private || createdRepo.full_name.toLowerCase() !== `${shard.org}/${repoName}`.toLowerCase()) throw new Error("storage repository verification failed");
      if (!deps.storageToken) throw new Error("storage token unavailable");
      const targetToken = await deps.storageToken({ installationId: shard.installationId, repoName });
      secrets.push(targetToken);
      let verified = false;
      const retries = Math.max(0, options.maxMoveRetries ?? 2);
      for (let attempt = 0; attempt <= retries; attempt++) {
        const expectedSha = attempt === 0
          ? initialSha
          : await deps.readRef({ githubRepo: candidate.repo.githubRepo, branch: candidate.repo.defaultBranch, token: sourceToken });
        if (!expectedSha) throw new Error("source branch is unavailable");
        await deps.mirror({ sourceRepo: candidate.repo.githubRepo, targetRepo: `${shard.org}/${repoName}`, branch: candidate.repo.defaultBranch, sourceToken, targetToken });
        const targetSha = await deps.readRef({ githubRepo: `${shard.org}/${repoName}`, branch: candidate.repo.defaultBranch, token: targetToken });
        const postSha = await deps.readRef({ githubRepo: candidate.repo.githubRepo, branch: candidate.repo.defaultBranch, token: sourceToken });
        if (targetSha && targetSha === expectedSha && postSha === expectedSha) { verified = true; break; }
      }
      if (!verified) throw new Error("source or target branch changed during mirror");
      const promoted = await deps.store.promoteByoRepoToManaged({ repoId: candidate.repo.id, repoSlug: slug, storageOrg: shard.org, storageInstallationId: shard.installationId, storageRepoName: repoName, storageRepoId: createdRepo.id, defaultBranch: candidate.repo.defaultBranch });
      if (!promoted) throw new Error("repository was already migrated");
      // Cutover committed in DB: never delete the promoted repository if post-promotion cache purge fails.
      created = null;
      const purged = await (deps.purgeGateway ?? defaultPurgeGateway)({
        operation: "repository",
        tenant_id: candidate.workspace.id,
        repo: oldCacheTarget,
      }).catch(() => false);
      results.push({ ...initialPlan(candidate, slug, shard), migrated: true, storageRepoName: repoName, gatewayPurged: purged });
    } catch (error) {
      if (created && deps.storage.deletePrivateRepo) await deps.storage.deletePrivateRepo(created).catch(() => undefined);
      results.push({ ...initialPlan(candidate, slug, shard, "conflict", safeMigrationMessage(error, secrets)), migrated: false });
    }
  }
  return { dryRun, candidates: results, migrated: results.filter((r) => r.migrated).length, conflicts: results.filter((r) => r.action === "conflict").length, skipped: results.filter((r) => r.action === "skip").length };
}
