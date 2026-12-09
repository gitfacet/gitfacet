// syncInstallation(installation_id) (§4.3.6) : GitHub est la source de vérité, interrogé avec
// l'identité de l'application, jamais celle d'un utilisateur.
import type { GhRepo, GitHubClient } from "./github-app.ts";
import type { InstallationRow, Store } from "./store.ts";
import { isValidRepo } from "./repo-token.ts";

export type SyncDeps = {
  store: Store;
  client: Pick<GitHubClient, "getInstallation" | "listInstallationRepos">;
  appJwt(): string;
  metadataToken(installationId: number): Promise<string>;
  forgetTokens(installationId: number): void;
  log?: (msg: string) => void;
};

export type SyncResult = "synced" | "deleted" | "unknown";

const BRANCH_RE = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,254}$/;

export async function syncInstallation(installationId: number, deps: SyncDeps): Promise<SyncResult> {
  const log = deps.log ?? ((m: string) => console.error(m));
  const known = await deps.store.getInstallation(installationId);
  if (!known) return "unknown";

  const gh = await deps.client.getInstallation(deps.appJwt(), installationId);
  if (!gh) {
    await deps.store.withTransaction((tx) => tx.markInstallationDeleted(installationId));
    deps.forgetTokens(installationId);
    return "deleted";
  }

  const selection = gh.repository_selection === "all" ? "all" : "selected";
  const status = gh.suspended_at ? "suspended" : "active";
  const login = (gh.account?.login ?? known.accountLogin).toLowerCase();
  await deps.store.updateInstallation(installationId, {
    accountLogin: login,
    repositorySelection: selection,
    htmlUrl: gh.html_url,
    status,
  });
  if (status === "suspended") {
    deps.forgetTokens(installationId);
    await deps.store.setSyncResult(installationId, null);
    return "synced";
  }

  let repos: GhRepo[];
  try {
    repos = await deps.client.listInstallationRepos(await deps.metadataToken(installationId));
  } catch (err) {
    await deps.store.setSyncResult(installationId, "GitHub injoignable pendant la synchronisation");
    throw err;
  }

  const inst: InstallationRow = { ...known, accountLogin: login, repositorySelection: selection, status, htmlUrl: gh.html_url };
  const conflicts: string[] = [];
  await deps.store.withTransaction(async (tx) => {
    const seen = new Set<number>();
    for (const r of repos) {
      const name = r.full_name.toLowerCase();
      if (!isValidRepo(name) || !BRANCH_RE.test(r.default_branch) || r.default_branch.includes("..")) {
        conflicts.push(`${name} (nom ou branche non pris en charge)`);
        continue;
      }
      seen.add(r.id);
      const res = await tx.upsertRepo(
        inst,
        { githubRepoId: r.id, githubRepo: name, defaultBranch: r.default_branch, private: r.private },
        selection === "selected",
      );
      if (res === "conflict") conflicts.push(`${name} (déjà rattaché ailleurs)`);
    }
    const gone = (await tx.listRepos(installationId)).filter((r) => !seen.has(r.githubRepoId)).map((r) => r.id);
    if (gone.length) await tx.deleteRepos(gone);
  });

  const error = conflicts.length ? `Dépôts ignorés : ${conflicts.slice(0, 10).join(", ")}` : null;
  if (error) log(`sync ${installationId}: ${error}`);
  await deps.store.setSyncResult(installationId, error);
  deps.forgetTokens(installationId);
  return "synced";
}
