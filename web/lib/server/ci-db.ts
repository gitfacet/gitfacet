import "server-only";
import { expireCiRuns } from "./ci-lifecycle";
import { query, withTransaction } from "./db";
import type { CiRun } from "@/lib/ci-dispatch";
export function dbRun(row: Record<string, unknown>): CiRun { return { ...(row as CiRun), github_run_id: row.github_run_id == null ? undefined : Number(row.github_run_id), runner_installation_id: Number(row.runner_installation_id), claim_deadline: new Date(String(row.claim_deadline)), created_at: new Date(String(row.created_at)), started_at: row.started_at ? new Date(String(row.started_at)) : undefined, finished_at: row.finished_at ? new Date(String(row.finished_at)) : undefined, branch_pushers: Array.isArray(row.branch_pushers) ? row.branch_pushers as string[] : [], log_scope_folders: Array.isArray(row.log_scope_folders) ? row.log_scope_folders as string[] : [] }; }
export async function listRuns(repoId: string, sha: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND head_sha=$2 ORDER BY created_at DESC`, [repoId, sha]); return result.rows.map((r) => dbRun(r as Record<string, unknown>)); }
export async function getRun(repoId: string, jobId: string) { const result = await query(`SELECT * FROM ci_runs WHERE repo_id=$1 AND job_id=$2`, [repoId, jobId]); return result.rows[0] ? dbRun(result.rows[0] as Record<string, unknown>) : null; }
export async function expireTimedOutCiRuns(repoId: string): Promise<number> { return withTransaction((tx) => expireCiRuns(tx, repoId)); }
