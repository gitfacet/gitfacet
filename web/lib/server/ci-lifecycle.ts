import type { CiRun } from "../ci-dispatch.ts";
import type { CiConclusion } from "../ci-callback-service.ts";
import { CiRunNotFound } from "../ci-runs-service.ts";
import { syncCiCheckRun } from "./ci-check-runs.ts";
import type { Queryable } from "./db.ts";

// The caller supplies the same transaction for the run, its log and PR check.
export async function insertCiRun(tx: Queryable, run: CiRun) {
  await tx.query(
    `INSERT INTO ci_runs(
       job_id,workspace_id,repo_id,trigger_event,ref,head_sha,job_name,workflow_dir,workflow_digest,
       secrets_from,trigger_identity,branch_pushers,agent_identity,runner_repo,runner_org,
       runner_installation_id,log_scope_folders,status,conclusion,reason,claim_deadline,
       timeout_minutes,ci_minutes_reserved,ci_minutes_used,pr_number,runner_provider
     ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12::jsonb,$13,$14,$15,$16,$17::jsonb,
              $18,$19,$20,$21,$22,$23,$24,$25,$26)`,
    [run.job_id, run.workspace_id, run.repo_id, run.trigger_event, run.ref, run.head_sha, run.job_name,
      run.workflow_dir, run.workflow_digest, run.secrets_from ?? null, run.trigger_identity, JSON.stringify(run.branch_pushers),
      run.agent_identity, run.runner_repo, run.runner_org, run.runner_installation_id, JSON.stringify(run.log_scope_folders),
      run.status, run.conclusion ?? null, run.reason ?? null, run.claim_deadline, run.timeout_minutes, run.ci_minutes_reserved,
      run.ci_minutes_used, run.pr_number ?? null, run.runner_provider],
  );
  await syncCiCheckRun(tx, run);
}

export async function bindFlyMachine(tx: Queryable, run: CiRun, id: string) {
  const result = await tx.query(
    `UPDATE ci_runs SET runner_machine_id=$1 WHERE job_id=$2 AND runner_provider IN ('fly','mock')
     AND status='queued' AND runner_machine_id IS NULL`, [id, run.job_id]);
  if (result.rowCount !== 1) throw new Error("CI machine binding failed");
}

export async function consumeCiRun(tx: Queryable, run: CiRun, githubRunId: number | null, callbackHash: string, jti: string, now: Date) {
  const result = await tx.query(
    `UPDATE ci_runs SET status='running', github_run_id=$1, callback_token_hash=$2, git_token_jti=$3, started_at=$4
     WHERE job_id=$5 AND status='queued' AND github_run_id IS NULL AND claim_deadline >= $4
     AND runner_provider=$6 AND runner_machine_id IS NOT DISTINCT FROM $7`,
    [githubRunId, callbackHash, jti, now, run.job_id, run.runner_provider, run.runner_machine_id ?? null]);
  if (result.rowCount) await syncCiCheckRun(tx, { ...run, status: "running" });
  return result.rowCount === 1;
}

export async function completeCiRun(tx: Queryable, run: CiRun, conclusion: CiConclusion, used: number, now: Date, logs?: string) {
  const result = await tx.query(
    `UPDATE ci_runs SET status='completed', conclusion=$1, ci_minutes_used=$2, ci_minutes_reserved=0,
     callback_token_hash=NULL, finished_at=$3 WHERE job_id=$4 AND status='running'`,
    [conclusion, used, now, run.job_id]);
  if (result.rowCount !== 1) return false;
  await revokeEphemeralRunners(tx, [run.runner_id]);
  if (logs !== undefined) {
    await tx.query("INSERT INTO ci_run_logs(job_id,body) VALUES($1,$2)", [run.job_id, Buffer.from(logs)]);
  }
  await syncCiCheckRun(tx, { ...run, status: "completed", conclusion });
  return true;
}

/** An ephemeral runner lives for one job: it goes with it, however the job ended. Others stay. */
export async function revokeEphemeralRunners(tx: Queryable, runnerIds: (string | null | undefined)[]) {
  const ids = runnerIds.filter((id): id is string => !!id);
  if (ids.length) await tx.query("UPDATE ci_runners SET status='revoked', revoked_at=now() WHERE id=ANY($1::uuid[]) AND ephemeral AND revoked_at IS NULL", [ids]);
}

const UNCLAIMED = "status='queued' AND claim_deadline < now()";
const UNREPORTED = "status='running' AND started_at + ((timeout_minutes + 5) * interval '1 minute') < now()";

/** Repositories that hold runs for `expireCiRuns` to close. */
export async function overdueCiRepos(db: Queryable): Promise<string[]> {
  const { rows } = await db.query<{ repo_id: string }>(`SELECT DISTINCT repo_id FROM ci_runs WHERE (${UNCLAIMED}) OR (${UNREPORTED})`);
  return rows.map((row) => row.repo_id);
}

/** Closes the runs of a repository that nobody claimed, or whose runner never reported. */
export async function expireCiRuns(tx: Queryable, repoId: string): Promise<number> {
  await purgeCiLogs(tx);
  const expiredQueued = await tx.query<CiRun>(
    `UPDATE ci_runs SET status='cancelled', conclusion='cancelled', reason='claim_expired', ci_minutes_used=0, ci_minutes_reserved=0, finished_at=now()
     WHERE repo_id=$1 AND ${UNCLAIMED}
     RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha,workflow_dir,secrets_from,log_scope_folders,status,conclusion`,
    [repoId],
  );
  const expiredRunning = await tx.query<CiRun>(
    `UPDATE ci_runs SET status='completed', conclusion='timed_out', reason='timeout', ci_minutes_used=timeout_minutes, ci_minutes_reserved=0, callback_token_hash=NULL, finished_at=now()
     WHERE repo_id=$1 AND ${UNREPORTED}
     RETURNING job_id,workspace_id,repo_id,pr_number,job_name,head_sha,workflow_dir,secrets_from,log_scope_folders,status,conclusion,runner_id`,
    [repoId],
  );
  // A runner that died never calls back: this is where a one-job runner loses its credential.
  await revokeEphemeralRunners(tx, expiredRunning.rows.map((run) => run.runner_id));
  for (const run of [...expiredQueued.rows, ...expiredRunning.rows]) await syncCiCheckRun(tx, run);
  return (expiredQueued.rowCount ?? 0) + (expiredRunning.rowCount ?? 0);
}

export const CI_LOG_PURGE_BATCH = 500;

/** Deletes one batch of expired logs and returns how many rows it removed. */
export async function purgeCiLogs(tx: Queryable) {
  const { rowCount } = await tx.query(`DELETE FROM ci_run_logs WHERE job_id IN
    (SELECT job_id FROM ci_run_logs WHERE expires_at <= now() ORDER BY expires_at LIMIT ${CI_LOG_PURGE_BATCH})`);
  return rowCount ?? 0;
}

export async function readCiLogs(tx: Queryable, jobId: string) {
  const { rows } = await tx.query<{ body: Buffer }>("SELECT body FROM ci_run_logs WHERE job_id=$1 AND expires_at > now()", [jobId]);
  if (!rows.length) throw new CiRunNotFound();
  return rows[0].body;
}
