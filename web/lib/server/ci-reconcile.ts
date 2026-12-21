import "server-only";
import { clampReconcileDeletes, clampReconcileWork, reconcileRunnerSecrets, type OrphanRow, type ReconcileBackend, type RunnerTarget } from "@/lib/ci-reconcile";
import { ciRunnerClient } from "@/lib/server/ci-runners";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, RunnerRepoNotFoundError } from "@/lib/ci-runners";
import { runnerTarget } from "@/lib/server/ci-secrets";
import { readableRepo } from "@/lib/server/repo-write";
import { store } from "@/lib/server/store";
import { query, type Queryable } from "@/lib/server/db";

export function createPostgresOrphanStore(db: Queryable = { query }): Pick<ReconcileBackend, "getOrphan" | "recordOrphan" | "clearOrphan"> {
  return {
    async getOrphan(runnerRepo, nameDigest) {
      const { rows } = await db.query<{ first_orphaned_at: Date | string }>(
        "SELECT first_orphaned_at FROM ci_runner_orphans WHERE runner_repo = $1 AND name_digest = $2",
        [runnerRepo, nameDigest],
      );
      const row = rows[0];
      return row ? { runnerRepo, nameDigest, firstOrphanedAt: new Date(row.first_orphaned_at).getTime() } : null;
    },
    async recordOrphan(row: OrphanRow) {
      await db.query(
        "INSERT INTO ci_runner_orphans (runner_repo, name_digest, first_orphaned_at) VALUES ($1, $2, to_timestamp($3 / 1000.0)) ON CONFLICT (runner_repo, name_digest) DO NOTHING",
        [row.runnerRepo, row.nameDigest, row.firstOrphanedAt],
      );
    },
    async clearOrphan(runnerRepo, nameDigest) {
      await db.query("DELETE FROM ci_runner_orphans WHERE runner_repo = $1 AND name_digest = $2", [runnerRepo, nameDigest]);
    },
  };
}

function isMissingRunner(error: unknown): boolean {
  return typeof error === "object" && error !== null && Number((error as { status?: unknown }).status) === 404;
}

export async function reconcileRepositoryCiSecrets(workspaceSlug: string, repoId: string, options: Parameters<typeof reconcileRunnerSecrets>[3] = {}) {
  const workspace = await store.getWorkspaceBySlug(workspaceSlug);
  if (!workspace) return { inspected: 0, recorded: 0, deleted: 0, cleared: 0 };
  const targetRepo = await readableRepo(workspace.orgId, repoId);
  if (targetRepo instanceof Response) return { inspected: 0, recorded: 0, deleted: 0, cleared: 0 };
  const head = await targetRepo.deps.loadHead();
  const orphanStore = createPostgresOrphanStore();
  const current = await runnerTarget(targetRepo.repo);
  const client = ciRunnerClient();
  let total = { inspected: 0, recorded: 0, deleted: 0, cleared: 0 };
  const visited = new Set<string>();
  const configuredWork = clampReconcileWork(options.maxWork);
  const configuredDeletes = clampReconcileDeletes(options.maxDeletes, configuredWork);
  let remainingWork = configuredWork;
  let remainingDeletes = configuredDeletes;
  const sweep = async (runner: RunnerTarget, declared: string[], historical = false) => {
    if (visited.has(runner.repoName) || remainingWork <= 0) return;
    visited.add(runner.repoName);
    let missingRunner = false;
    const backend: ReconcileBackend = {
      ...orphanStore,
      async listSecrets(target: RunnerTarget) {
        try { return await client.listSecrets(target); } catch (error) { if (error instanceof RunnerRepoNotFoundError || isMissingRunner(error)) { missingRunner = true; return []; } throw error; }
      },
      async deleteSecret(target: RunnerTarget, name: string) { await client.deleteSecret(target, name); },
    };
    const result = await reconcileRunnerSecrets(backend, runner, declared, {
      ...options,
      maxWork: remainingWork,
      maxDeletes: remainingDeletes,
    });
    if (!missingRunner) {
      const noSecret = runner.repoName === deriveNoSecretRunnerRepo(workspace.id, targetRepo.repo.id);
      await client.provisionRunner(runner, noSecret, declared);
    }
    // A GitHub list operation consumes one unit even when the repository is empty.
    // This keeps the aggregate budget bounded across historical runner rows.
    remainingWork = Math.max(0, remainingWork - Math.max(1, result.inspected));
    remainingDeletes = Math.max(0, remainingDeletes - result.deleted);
    if (historical && (missingRunner || (!result.truncated && result.remaining === 0))) {
      await query("DELETE FROM ci_runner_orphans WHERE runner_repo = $1", [runner.repoName]);
      await query("DELETE FROM ci_runner_repos WHERE repo_id = $1 AND runner_repo = $2", [targetRepo.repo.id, runner.repoName]);
    }
    total = {
      inspected: total.inspected + result.inspected,
      recorded: total.recorded + result.recorded,
      deleted: total.deleted + result.deleted,
      cleared: total.cleared + result.cleared,
    };
  };
  for (const folder of Object.keys(head.model.perms)) {
    const perm = head.model.perms[folder];
    if (!folder || perm.folder.inherit || perm.folder.grants.some((grant) => grant.principal === "@all")) continue;
    const declared = perm.folder.secrets_ci || [];
    const runner = { ...current, repoName: deriveSecretRunnerRepo(workspace.id, targetRepo.repo.id, folder) };
    await sweep(runner, declared);
  }
  const { rows: oldRunners } = await query<{ runner_repo: string; runner_org: string; installation_id: string }>(
    "SELECT runner_repo, runner_org, installation_id FROM ci_runner_repos WHERE repo_id = $1",
    [targetRepo.repo.id],
  );
  for (const row of oldRunners) {
    // Clearing or switching installations revokes background mutations as well.
    if (row.runner_org.toLowerCase() !== current.org.toLowerCase() || Number(row.installation_id) !== current.installationId) continue;
    await sweep({ ...current, repoName: row.runner_repo }, [], true);
  }
  return total;
}

export const reconcileRepositorySecrets = reconcileRepositoryCiSecrets;
