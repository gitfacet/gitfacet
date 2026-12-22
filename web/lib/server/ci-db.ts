import "server-only";
import { purgeCiLogs } from "./ci-lifecycle";
import { syncCiCheckRun } from "./ci-check-runs";
import { query, withTransaction } from "./db";
import type { CiRun } from "@/lib/ci-dispatch";
export function dbRun(row: Record<string, unknown>): CiRun { return { ...(row as CiRun), github_run_id: row.github_run_id == null ? undefined : Number(row.github_run_id), runner_installation_id: Number(row.runner_installation_id), claim_deadline: new Date(String(row.claim_deadline)), created_at: new Date(String(row.created_at)), started_at: row.started_at ? new Date(String(row.started_at)) : undefined, finished_at: row.finished_at ? new Date(String(row.finished_at)) : undefined, branch_pushers: Array.isArray(row.branch_pushers) ? row.branch_pushers as string[] : [], log_scope_folders: Array.isArray(row.log_scope_folders) ? row.log_scope_folders as string[] : [] }; }
export async function listRuns(repoId: string, sha: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND head_sha=$2 ORDER BY created_at DESC`, [repoId, sha]); return result.rows.map((r) => dbRun(r as Record<string, unknown>)); }
export async function getRun(repoId: string, jobId: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND job_id=$2`, [repoId, jobId]); return result.rows[0] ? dbRun(result.rows[0] as Record<string, unknown>) : null; }
export async function expireTimedOutCiRuns(repoId: string): Promise<number> {
  return withTransaction(async (tx) => {
    await purgeCiLogs(tx);
    const expiredQueued = await tx.query<CiRun>(
      `UPDATE ci_runs SET status='cancelled', conclusion='cancelled', reason='claim_expired', ci_minutes_used=0, ci_minutes_reserved=0, finished_at=now()
       WHERE repo_id=$1 AND status='queued' AND claim_deadline < now()
       RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha,workflow_dir,secrets_from,log_scope_folders,status,conclusion`,
      [repoId],
    );
    const expiredRunning = await tx.query<CiRun>(
      `UPDATE ci_runs SET status='completed', conclusion='timed_out', reason='timeout', ci_minutes_used=timeout_minutes, ci_minutes_reserved=0, callback_token_hash=NULL, finished_at=now()
       WHERE repo_id=$1 AND status='running' AND started_at + ((timeout_minutes + 5) * interval '1 minute') < now()
       RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha,workflow_dir,secrets_from,log_scope_folders,status,conclusion`,
      [repoId],
    );
    for (const run of [...expiredQueued.rows, ...expiredRunning.rows]) await syncCiCheckRun(tx, run);
    return (expiredQueued.rowCount ?? 0) + (expiredRunning.rowCount ?? 0);
  });
}
