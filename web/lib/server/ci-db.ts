import "server-only";
import { query } from "./db";
import type { CiRun } from "@/lib/ci-dispatch";
export function dbRun(row: Record<string, unknown>): CiRun { return { ...(row as CiRun), github_run_id: row.github_run_id == null ? undefined : Number(row.github_run_id), runner_installation_id: Number(row.runner_installation_id), claim_deadline: new Date(String(row.claim_deadline)), created_at: new Date(String(row.created_at)), started_at: row.started_at ? new Date(String(row.started_at)) : undefined, finished_at: row.finished_at ? new Date(String(row.finished_at)) : undefined, branch_pushers: Array.isArray(row.branch_pushers) ? row.branch_pushers as string[] : [], log_scope_folders: Array.isArray(row.log_scope_folders) ? row.log_scope_folders as string[] : [] }; }
export async function listRuns(repoId: string, sha: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND head_sha=$2 ORDER BY created_at DESC`, [repoId, sha]); return result.rows.map((r) => dbRun(r as Record<string, unknown>)); }
export async function getRun(repoId: string, jobId: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND job_id=$2`, [repoId, jobId]); return result.rows[0] ? dbRun(result.rows[0] as Record<string, unknown>) : null; }
export async function expireTimedOutCiRuns(repoId: string): Promise<number> {
  const expiredQueued = await query<{ job_id: string; workspace_id: string; repo_id: string; pr_number: number | null; job_name: string; head_sha: string }>(
    `UPDATE ci_runs SET status='cancelled', conclusion='cancelled', reason='claim_expired', ci_minutes_used=0, ci_minutes_reserved=0, finished_at=now()
     WHERE repo_id=$1 AND status='queued' AND claim_deadline < now()
     RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha`, [repoId]);
  const expiredRunning = await query<{ job_id: string; workspace_id: string; repo_id: string; pr_number: number | null; job_name: string; head_sha: string }>(
    `UPDATE ci_runs SET status='completed', conclusion='timed_out', reason='timeout', ci_minutes_used=timeout_minutes, ci_minutes_reserved=0, callback_token_hash=NULL, finished_at=now()
     WHERE repo_id=$1 AND status='running' AND started_at + ((timeout_minutes + 5) * interval '1 minute') < now()
     RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha`, [repoId]);
  for (const run of [...expiredQueued.rows, ...expiredRunning.rows]) {
    if (!run.pr_number) continue;
    const { rows: [pr] } = await query<{ revision: string }>("SELECT revision FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2 AND number=$3", [run.workspace_id, run.repo_id, run.pr_number]);
    if (!pr) continue;
    await query(`INSERT INTO check_runs(workspace_id,repo_id,number,revision,producer,run_key,name,inputs,state,conclusion) VALUES($1,$2,$3,$4,'gitfacet-ci',$5,$6,$7,'completed','cancelled') ON CONFLICT (workspace_id,repo_id,number,revision,producer,run_key) DO UPDATE SET state='completed',conclusion='cancelled'`, [run.workspace_id, run.repo_id, run.pr_number, pr.revision, run.job_id, run.job_name, JSON.stringify({ job_id: run.job_id, head_sha: run.head_sha })]);
  }
  return (expiredQueued.rowCount ?? 0) + (expiredRunning.rowCount ?? 0);
}
