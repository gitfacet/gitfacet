// syncInstallation(installation_id) (§4.3.6): GitHub is the source of truth, queried with
// the app's identity, never a user's.
import type { GhRepo, GitHubClient } from "./github-app.ts";
import type { InstallationRow, Store } from "./store.ts";
import { isValidRepo } from "./repo-token.ts";

export type SyncDeps = {
  store: Store;
  client: Pick<GitHubClient, "getInstallation" | "listInstallationRepos">;
  appJwt(): string;
  metadataToken(installationId: number): Promise<string>;
  forgetTokens(installationId: number): void;
  purgeTenant?(tenantId: string): Promise<boolean>;
  purgeRepository?(tenantId: string, repo: string): Promise<boolean>;
  log?: (msg: string) => void;
};

export type SyncResult = "synced" | "deleted" | "unknown";

export const BRANCH_RE = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,254}$/;

export async function syncInstallation(installationId: number, deps: SyncDeps): Promise<SyncResult> {
  const log = deps.log ?? ((m: string) => console.error(m));
  const known = await deps.store.getInstallation(installationId);
  if (!known) return "unknown";

  const gh = await deps.client.getInstallation(deps.appJwt(), installationId);
  if (!gh) {
    await deps.store.withTransaction((tx) => tx.markInstallationDeleted(installationId));
    deps.forgetTokens(installationId);
    if (deps.purgeTenant) {
      try {
        await deps.purgeTenant(known.workspaceId);
      } catch {
        log(`sync ${installationId}: gateway tenant purge failed`);
      }
    }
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

  // Keep the GitHub App status current, but never discover a serving origin
  // through an installation dedicated to outbound copies.
  if (known.backupOnly) {
    deps.forgetTokens(installationId);
    await deps.store.setSyncResult(installationId, null);
    return "synced";
  }

  let repos: GhRepo[];
  try {
    repos = await deps.client.listInstallationRepos(await deps.metadataToken(installationId));
  } catch (err) {
    await deps.store.setSyncResult(installationId, "GitHub was unreachable during sync");
    throw err;
  }

  const inst: InstallationRow = { ...known, accountLogin: login, repositorySelection: selection, status, htmlUrl: gh.html_url };
  const conflicts: string[] = [];
  const removed: { workspaceId: string; githubRepo: string }[] = [];
  await deps.store.withTransaction(async (tx) => {
    const seen = new Set<number>();
    for (const r of repos) {
      const name = r.full_name.toLowerCase();
      if (!isValidRepo(name) || !BRANCH_RE.test(r.default_branch) || r.default_branch.includes("..")) {
        conflicts.push(`${name} (unsupported name or branch)`);
        continue;
      }
      seen.add(r.id);
      const res = await tx.upsertRepo(
        inst,
        { githubRepoId: r.id, githubRepo: name, defaultBranch: r.default_branch, private: r.private },
        selection === "selected",
      );
      if (res === "conflict") conflicts.push(`${name} (already linked elsewhere)`);
    }
    const gone = (await tx.listRepos(installationId)).filter((r) => r.githubRepoId !== null && !seen.has(r.githubRepoId));
    removed.push(...gone.map((r) => ({ workspaceId: r.workspaceId, githubRepo: r.githubRepo })));
    if (gone.length) await tx.deleteRepos(gone.map((r) => r.id));
  });

  if (deps.purgeRepository && removed.length) {
    const purgeRepository = deps.purgeRepository;
    let next = 0;
    const worker = async () => {
      while (true) {
        const index = next++;
        if (index >= removed.length) return;
        const repo = removed[index];
        try {
          await purgeRepository(repo.workspaceId, repo.githubRepo);
        } catch {
          log(`sync ${installationId}: gateway repository purge failed`);
        }
      }
    };
    await Promise.all(Array.from({ length: Math.min(8, removed.length) }, worker));
  }

  const error = conflicts.length ? `Skipped repositories: ${conflicts.slice(0, 10).join(", ")}` : null;
  if (error) log(`sync ${installationId}: ${error}`);
  await deps.store.setSyncResult(installationId, error);
  deps.forgetTokens(installationId);
  return "synced";
}
