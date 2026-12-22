// Periodic CI cleanup: expired run logs, runs nobody claimed or reported, then orphaned
// secrets of every repository, including those nobody pushes to anymore.
import { createHash } from "node:crypto";
import { CI_LOG_PURGE_BATCH, overdueCiRepos, purgeCiLogs } from "./server/ci-lifecycle.ts";
import type { Queryable } from "./server/db.ts";

const MAX_PURGE_BATCHES = 20;
const SWEEP_WINDOW_SECONDS = 24 * 60 * 60;

export type CiMaintenanceSteps = {
  /** Closes the overdue runs of a repository, which revokes their one-job runners. */
  expire(repoId: string): Promise<number>;
  sweep(workspaceSlug: string, repoId: string): Promise<{ deleted: number; skipped?: boolean }>;
};

/**
 * True for one caller per repository and per 24 h, across replicas and restarts.
 * The row outlives this short statement, so no lock is held during the sweep.
 */
export async function claimCiSweep(db: Queryable, repoId: string): Promise<boolean> {
  const bucket = createHash("sha256").update(`gitfacet:ci-sweep:v1:${repoId}`).digest();
  const { rows } = await db.query(
    `INSERT INTO web_rate_limits AS r (bucket, hits, expires_at)
     VALUES ($1, 1, statement_timestamp() + $2 * interval '1 second')
     ON CONFLICT (bucket) DO UPDATE SET expires_at = EXCLUDED.expires_at
     WHERE r.expires_at <= statement_timestamp()
     RETURNING 1`,
    [bucket, SWEEP_WINDOW_SECONDS],
  );
  return rows.length === 1;
}

export async function runCiMaintenance(db: Queryable, { expire, sweep }: CiMaintenanceSteps) {
  const counts = { purged: 0, expired: 0, swept: 0, skipped: 0, failed: 0, deleted: 0 };
  for (let batch = 0; batch < MAX_PURGE_BATCHES; batch++) {
    const purged = await purgeCiLogs(db);
    counts.purged += purged;
    if (purged < CI_LOG_PURGE_BATCH) break;
  }
  for (const repoId of await overdueCiRepos(db)) {
    try {
      counts.expired += await expire(repoId);
    } catch {
      counts.failed++;
    }
  }
  const { rows } = await db.query<{ id: string; slug: string }>(
    `SELECT r.id, w.slug FROM workspace_repos r JOIN workspaces w ON w.id = r.workspace_id
      WHERE r.enabled AND (EXISTS (SELECT 1 FROM ci_runner_repos c WHERE c.repo_id = r.id::text)
        OR EXISTS (SELECT 1 FROM ci_pool_secrets s WHERE s.repo_id = r.id))`,
  );
  for (const { id, slug } of rows) {
    try {
      if (!(await claimCiSweep(db, id))) continue;
      const result = await sweep(slug, id);
      if (result.skipped) counts.skipped++;
      else counts.swept++;
      counts.deleted += result.deleted;
    } catch {
      counts.failed++;
    }
  }
  return counts;
}
