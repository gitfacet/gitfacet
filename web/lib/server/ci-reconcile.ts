import "server-only";
import type { FacetCaller } from "@/lib/gateway-facet";
import { clampReconcileDeletes, clampReconcileWork, reconcileRunnerSecrets, type OrphanRow, type ReconcileBackend, type RunnerTarget } from "@/lib/ci-reconcile";
import { runnerBackend } from "@/lib/server/ci-runners";
import type { RunnerTarget as ProviderTarget } from "../ci-provider";
import { RunnerRepoNotFoundError } from "@/lib/ci-runners";
import { runnerTarget } from "@/lib/server/ci-secrets";
import { sweepKnownRunners } from "./ci-sweep";
import { findOrgRepoById } from "./repo-access";
import { gatewayRepoPath } from "../workspace-paths";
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

export async function reconcileRepositoryCiSecrets(workspaceSlug: string, repoId: string, caller: FacetCaller, options: Parameters<typeof reconcileRunnerSecrets>[3] = {}) {
  const workspace = await store.getWorkspaceBySlug(workspaceSlug);
  if (!workspace) return { inspected: 0, recorded: 0, deleted: 0, cleared: 0 };
  const repo = await findOrgRepoById(workspace.orgId, repoId);
  let total = { inspected: 0, recorded: 0, deleted: 0, cleared: 0 };
  if (!repo?.enabled || repo.workspaceId !== workspace.id ||
      (repo.storageProvider === "managed_github" && repo.provisioningState !== "ready")) return total;
  const current = await runnerTarget(repo);
  const configuredWork = clampReconcileWork(options.maxWork);
  const configuredDeletes = clampReconcileDeletes(options.maxDeletes, configuredWork);
  // Only ask about runners already provisioned for this installation. Sample
  // within the per-sweep budget so a large history cannot starve later rows.
  const { rows } = await query<{ runner_repo: string }>(
    `SELECT runner_repo FROM ci_runner_repos
     WHERE repo_id = $1 AND lower(runner_org) = lower($2) AND installation_id = $3
     ORDER BY random() LIMIT $4`,
    [repo.id, current.org, String(current.installationId), configuredWork],
  );
  if (!rows.length) return total;
  const names = rows.map(row => row.runner_repo);
  const orphanStore = createPostgresOrphanStore();
  let remainingWork = configuredWork;
  let remainingDeletes = configuredDeletes;
  const sweep = async (runner: ProviderTarget, declared: string[], historical = false) => {
    if (remainingWork <= 0) return;
    const client = runnerBackend(runner);
    let missingRunner = false;
    const backend: ReconcileBackend = {
      ...orphanStore,
      async listSecrets() {
        try { return await client.list(); } catch (error) { if (error instanceof RunnerRepoNotFoundError || isMissingRunner(error)) { missingRunner = true; return []; } throw error; }
      },
      async deleteSecret(_target: RunnerTarget, name: string) { await client.remove(name); },
    };
    const result = await reconcileRunnerSecrets(backend, runner, declared, {
      ...options,
      maxWork: remainingWork,
      maxDeletes: remainingDeletes,
    });
    if (!missingRunner && runner.provider === "github_byo") {
      const noSecret = runner.repoName === current.repoName;
      await client.provision(noSecret, declared);
    }
    // A provider list operation consumes one unit even when the repository is empty.
    // This keeps the aggregate budget bounded across historical runner rows.
    remainingWork = Math.max(0, remainingWork - Math.max(1, result.inspected));
    remainingDeletes = Math.max(0, remainingDeletes - result.deleted);
    if (historical && (missingRunner || (!result.truncated && result.remaining === 0))) {
      await query("DELETE FROM ci_runner_orphans WHERE runner_repo = $1", [runner.repoName]);
      await query("DELETE FROM ci_runner_repos WHERE repo_id = $1 AND runner_repo = $2", [repo.id, runner.repoName]);
    }
    total = {
      inspected: total.inspected + result.inspected,
      recorded: total.recorded + result.recorded,
      deleted: total.deleted + result.deleted,
      cleared: total.cleared + result.cleared,
    };
  };
  await sweepKnownRunners({
    repoPath: gatewayRepoPath(workspace.slug, repo), branch: repo.defaultBranch, caller,
    workspaceId: workspace.id, repoId: repo.id, names,
  }, (repoName, declared, historical) => sweep({ ...current, repoName }, declared, historical));
  return total;
}

export const reconcileRepositorySecrets = reconcileRepositoryCiSecrets;
