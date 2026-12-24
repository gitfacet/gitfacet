// External runner pools (ADR-030). Every statement is scoped by workspace, and by pool where one
// is known: a runner never sees another pool's jobs or secrets.
import { poolTarget, type RunnerTarget } from "../ci-provider.ts";
import type { CiRun, RunnerRefusal } from "../ci-dispatch.ts";
import { envShadowsSecret, jobRunsOn, managedSize, type CiJob } from "../ci-workflow.ts";
import type { RepoModel } from "../acl.ts";
import { declarationsReadable } from "../ci-reconcile.ts";
import { CiRunnerNotConfiguredError } from "../github-ci-config.ts";
import { CiClaimRefused } from "../ci-claim-service.ts";
import {
  encryptionKeyId, LEASE_SECONDS, matchesLabels, newRegistrationToken, POOL_QUEUE_MINUTES,
  REGISTRATION_TOKEN_MINUTES, registrationTokenHash, type RegisterInput,
} from "../ci-runner-pools.ts";
import { syncCiCheckRun } from "./ci-check-runs.ts";
import { revokeEphemeralRunners } from "./ci-lifecycle.ts";
import type { Queryable } from "./db.ts";

export type Pool = {
  id: string; workspace_id: string; name: string; labels: string[];
  encryption_key_id: string | null; encryption_public_key_b64: string | null; created_at: Date;
};
export type Runner = {
  id: string; pool_id: string; workspace_id: string; ephemeral: boolean; signing_public_key_b64: string;
  /** Holds the pool's private key, so it may receive jobs with secrets. */
  opens_secrets: boolean;
};
const POOL = "id, workspace_id, name, labels, encryption_key_id, encryption_public_key_b64, created_at";

export async function listPools(db: Queryable, workspaceId: string): Promise<Pool[]> {
  return (await db.query<Pool>(`SELECT ${POOL} FROM ci_runner_pools WHERE workspace_id=$1 AND disabled_at IS NULL ORDER BY created_at, id`, [workspaceId])).rows;
}

export async function getPool(db: Queryable, workspaceId: string, poolId: string): Promise<Pool | null> {
  return (await db.query<Pool>(`SELECT ${POOL} FROM ci_runner_pools WHERE workspace_id=$1 AND id=$2 AND disabled_at IS NULL`, [workspaceId, poolId])).rows[0] ?? null;
}

export type RunnerView = {
  id: string; name: string; ephemeral: boolean; labels: string[]; created_at: Date; last_seen_at: Date | null;
  encryption_public_key_b64: string | null; opens_secrets: boolean;
};
export async function listRunners(db: Queryable, workspaceId: string, poolId: string): Promise<RunnerView[]> {
  return (await db.query<RunnerView>(
    `SELECT r.id, r.name, r.ephemeral, r.labels, r.created_at, r.last_seen_at, r.encryption_public_key_b64,
            COALESCE(r.encryption_public_key_b64 = p.encryption_public_key_b64, false) AS opens_secrets
     FROM ci_runners r JOIN ci_runner_pools p ON p.id=r.pool_id
     WHERE r.workspace_id=$1 AND r.pool_id=$2 AND r.revoked_at IS NULL ORDER BY r.created_at DESC, r.id LIMIT 200`,
    [workspaceId, poolId])).rows;
}

/** Null when an active pool of the workspace already has this name. */
export async function createPool(tx: Queryable, workspaceId: string, input: { name: string; labels: string[]; encryption_public_key_b64?: string }, userId: string): Promise<Pool | null> {
  const key = input.encryption_public_key_b64;
  const { rows } = await tx.query<Pool>(
    `INSERT INTO ci_runner_pools(workspace_id,name,labels,encryption_key_id,encryption_public_key_b64,created_by)
     VALUES($1,$2,$3::jsonb,$4,$5,$6)
     ON CONFLICT (workspace_id, name) WHERE disabled_at IS NULL DO NOTHING RETURNING ${POOL}`,
    [workspaceId, input.name, JSON.stringify(input.labels), key ? encryptionKeyId(key) : null, key ?? null, userId]);
  return rows[0] ?? null;
}

/** A new encryption key makes every stored ciphertext unreadable: they are deleted with it. */
export async function updatePool(tx: Queryable, workspaceId: string, poolId: string, patch: { labels?: string[]; encryption_public_key_b64?: string }): Promise<Pool | null> {
  const key = patch.encryption_public_key_b64;
  const { rows: [pool] } = await tx.query<Pool>(
    `UPDATE ci_runner_pools SET labels=COALESCE($3::jsonb,labels), encryption_key_id=COALESCE($4,encryption_key_id),
       encryption_public_key_b64=COALESCE($5,encryption_public_key_b64)
     WHERE workspace_id=$1 AND id=$2 AND disabled_at IS NULL RETURNING ${POOL}`,
    [workspaceId, poolId, patch.labels ? JSON.stringify(patch.labels) : null, key ? encryptionKeyId(key) : null, key ?? null]);
  if (pool && key) await tx.query("DELETE FROM ci_pool_secrets WHERE pool_id=$1 AND key_id<>$2", [poolId, pool.encryption_key_id]);
  return pool ?? null;
}

/** Stops the pool: its runners, tokens, secrets and waiting jobs go. Running jobs may still report. */
export async function disablePool(tx: Queryable, workspaceId: string, poolId: string): Promise<boolean> {
  const disabled = await tx.query("UPDATE ci_runner_pools SET disabled_at=now() WHERE workspace_id=$1 AND id=$2 AND disabled_at IS NULL RETURNING id", [workspaceId, poolId]);
  if (!disabled.rows.length) return false;
  await tx.query("UPDATE ci_runners SET status='revoked', revoked_at=now() WHERE pool_id=$1 AND revoked_at IS NULL", [poolId]);
  await tx.query("DELETE FROM ci_runner_registration_tokens WHERE pool_id=$1 AND used_at IS NULL", [poolId]);
  await tx.query("DELETE FROM ci_pool_secrets WHERE pool_id=$1", [poolId]);
  const { rows } = await tx.query<CiRun>(
    `UPDATE ci_runs SET status='cancelled', conclusion='cancelled', ci_minutes_reserved=0, finished_at=now()
     WHERE workspace_id=$1 AND runner_pool_id=$2 AND status='queued' RETURNING *`, [workspaceId, poolId]);
  for (const run of rows) await syncCiCheckRun(tx, run);
  return true;
}

/** The token is returned once. Only its hash is stored. */
export async function mintRegistrationToken(tx: Queryable, workspaceId: string, poolId: string, ephemeralOnly: boolean, userId: string) {
  const { token, hash } = newRegistrationToken();
  const { rows: [row] } = await tx.query<{ expires_at: Date }>(
    `INSERT INTO ci_runner_registration_tokens(pool_id,workspace_id,token_hash,ephemeral_only,expires_at,created_by)
     SELECT id, workspace_id, $3, $4, now() + $5 * interval '1 minute', $6 FROM ci_runner_pools
     WHERE workspace_id=$1 AND id=$2 AND disabled_at IS NULL RETURNING expires_at`,
    [workspaceId, poolId, hash, ephemeralOnly, REGISTRATION_TOKEN_MINUTES, userId]);
  return row ? { registration_token: token, ephemeral_only: ephemeralOnly, expires_at: new Date(row.expires_at).toISOString() } : null;
}

export async function revokeRunner(tx: Queryable, workspaceId: string, poolId: string, runnerId: string): Promise<boolean> {
  const { rows } = await tx.query(
    "UPDATE ci_runners SET status='revoked', revoked_at=now() WHERE workspace_id=$1 AND pool_id=$2 AND id=$3 AND revoked_at IS NULL RETURNING id",
    [workspaceId, poolId, runnerId]);
  return rows.length === 1;
}

/** Spends the token and stores the runner in one transaction. Null for any unusable token. `gave_key`: the pool now encrypts for this runner's key. */
export async function registerRunner(tx: Queryable, input: RegisterInput): Promise<{ runner_id: string; pool_id: string; workspace_id: string; gave_key: boolean } | null> {
  const { rows: [token] } = await tx.query<{ pool_id: string; workspace_id: string }>(
    `UPDATE ci_runner_registration_tokens t SET used_at=now() FROM ci_runner_pools p
     WHERE t.token_hash=$1 AND t.used_at IS NULL AND t.expires_at > now() AND ($2 OR NOT t.ephemeral_only)
       AND p.id=t.pool_id AND p.disabled_at IS NULL RETURNING t.pool_id, t.workspace_id`,
    [registrationTokenHash(input.registration_token), input.ephemeral]);
  if (!token) return null;
  const key = input.encryption_public_key_b64;
  // The first lasting runner gives a pool its key. An ephemeral one would take the key with it.
  const gaveKey = !!key && !input.ephemeral && (await tx.query(
    "UPDATE ci_runner_pools SET encryption_key_id=$2, encryption_public_key_b64=$3 WHERE id=$1 AND encryption_public_key_b64 IS NULL RETURNING id",
    [token.pool_id, encryptionKeyId(key), key])).rows.length === 1;
  const { rows: [runner] } = await tx.query<{ id: string }>(
    `INSERT INTO ci_runners(pool_id,workspace_id,name,ephemeral,labels,signing_public_key_b64,encryption_public_key_b64)
     VALUES($1,$2,$3,$4,$5::jsonb,$6,$7) RETURNING id`,
    [token.pool_id, token.workspace_id, input.name, input.ephemeral, JSON.stringify(input.labels ?? []), input.signing_public_key_b64, key ?? null]);
  return { runner_id: runner.id, pool_id: token.pool_id, workspace_id: token.workspace_id, gave_key: gaveKey };
}

export async function loadActiveRunner(db: Queryable, runnerId: string): Promise<Runner | null> {
  return (await db.query<Runner>(
    `SELECT r.id, r.pool_id, r.workspace_id, r.ephemeral, r.signing_public_key_b64,
            COALESCE(r.encryption_public_key_b64 = p.encryption_public_key_b64, false) AS opens_secrets
     FROM ci_runners r JOIN ci_runner_pools p ON p.id=r.pool_id AND p.workspace_id=r.workspace_id
     WHERE r.id=$1 AND r.revoked_at IS NULL AND p.disabled_at IS NULL`, [runnerId])).rows[0] ?? null;
}

/**
 * Whether runner `r` of pool `p` still has every label of run `c`. An admin may have removed one
 * since the job was routed. The labels a runner reports can only narrow what it gets; a runner that
 * reports none takes every job of its pool. A run without recorded labels matches nothing.
 */
const HAS_LABELS = "p.labels @> c.requested_labels AND (r.labels = '[]'::jsonb OR r.labels @> c.requested_labels)";

/** Leases the oldest waiting job this runner can execute. SKIP LOCKED: two polls never share one. */
export async function leaseJob(db: Queryable, runner: Runner, docker: boolean) {
  await db.query("UPDATE ci_runners SET last_seen_at=now() WHERE id=$1 AND (last_seen_at IS NULL OR last_seen_at < now() - interval '30 seconds')", [runner.id]);
  const { rows: [lease] } = await db.query<{ job_id: string; lease_id: string; lease_expires_at: Date }>(
    `WITH next AS MATERIALIZED (
       SELECT c.job_id FROM ci_runs c JOIN ci_runner_pools p ON p.id=c.runner_pool_id JOIN ci_runners r ON r.pool_id=p.id AND r.id=$3
       WHERE c.workspace_id=$1 AND c.runner_pool_id=$2 AND c.runner_provider='pool' AND c.status='queued' AND c.claim_deadline > now()
         AND (c.lease_id IS NULL OR c.lease_expires_at < now()) AND ${HAS_LABELS}
         AND (c.requested_image IS NULL OR $4) AND (c.secrets_from IS NULL OR $5)
         AND NOT ($6 AND EXISTS (SELECT 1 FROM ci_runs mine WHERE mine.runner_id=$3 AND mine.started_at IS NOT NULL))
       ORDER BY c.created_at, c.job_id LIMIT 1 FOR UPDATE OF c SKIP LOCKED)
     UPDATE ci_runs c SET runner_id=$3, lease_id=gen_random_uuid(), lease_expires_at=LEAST(now() + $7 * interval '1 second', c.claim_deadline)
     FROM next WHERE c.job_id=next.job_id RETURNING c.job_id, c.lease_id, c.lease_expires_at`,
    [runner.workspace_id, runner.pool_id, runner.id, docker, runner.opens_secrets, runner.ephemeral, LEASE_SECONDS]);
  return lease ? { job_id: lease.job_id, lease_id: lease.lease_id, claim_deadline: new Date(lease.lease_expires_at).toISOString() } : null;
}

/** Whether this runner holds this job's live lease. The claim repeats the test atomically. */
export function holdsLease(run: CiRun | null, runner: Runner, leaseId: string, now: Date): run is CiRun {
  return !!run && run.runner_provider === "pool" && run.status === "queued" && run.workspace_id === runner.workspace_id &&
    run.runner_pool_id === runner.pool_id && run.runner_id === runner.id && run.lease_id === leaseId &&
    !!run.lease_expires_at && new Date(run.lease_expires_at) >= now && run.claim_deadline >= now &&
    (!run.secrets_from || runner.opens_secrets);
}

/**
 * Runs a claim for the runner that holds the job's lease. A one-job runner gets a single claim: any
 * refusal revokes it. That never touches another runner's lease, nor a job it already started, whose
 * callback has its own token. Other errors leave it active, so it can try again.
 */
export async function claimLeasedRun<T>(db: Queryable, runner: Runner, run: CiRun | null, leaseId: string, now: Date, claim: (run: CiRun) => Promise<T>): Promise<T> {
  try {
    if (!holdsLease(run, runner, leaseId, now)) throw new CiClaimRefused();
    return await claim(run);
  } catch (error) {
    if (error instanceof CiClaimRefused) await revokeEphemeralRunners(db, [runner.id]);
    throw error;
  }
}

/** queued → running, for the runner that holds the lease, is still active and still has the labels. */
export async function consumePoolRun(tx: Queryable, runner: Runner, leaseId: string, run: CiRun, callbackHash: string, jti: string, now: Date): Promise<boolean> {
  // Locks the runner: two claims of an ephemeral runner, or a claim and its revocation, are ordered.
  const { rows: [locked] } = await tx.query(
    `SELECT r.id FROM ci_runners r JOIN ci_runner_pools p ON p.id=r.pool_id
     WHERE r.id=$1 AND r.revoked_at IS NULL AND p.disabled_at IS NULL FOR UPDATE OF r`, [runner.id]);
  if (!locked) return false;
  if (runner.ephemeral && (await tx.query("SELECT 1 FROM ci_runs WHERE runner_id=$1 AND started_at IS NOT NULL LIMIT 1", [runner.id])).rows.length) return false;
  const { rows } = await tx.query(
    `UPDATE ci_runs c SET status='running', callback_token_hash=$1, git_token_jti=$2, started_at=$3
     FROM ci_runners r JOIN ci_runner_pools p ON p.id=r.pool_id
     WHERE c.job_id=$4 AND c.status='queued' AND c.runner_provider='pool' AND c.workspace_id=$5 AND c.runner_pool_id=$6 AND c.runner_id=$7
       AND r.id=c.runner_id AND p.id=c.runner_pool_id AND ${HAS_LABELS}
       AND c.lease_id=$8 AND c.lease_expires_at >= $3 AND c.claim_deadline >= $3 RETURNING c.job_id`,
    [callbackHash, jti, now, run.job_id, runner.workspace_id, runner.pool_id, runner.id, leaseId]);
  if (rows.length) await syncCiCheckRun(tx, { ...run, status: "running" });
  return rows.length === 1;
}

/** Closes a job whose claim was refused, for the runner that holds its lease. */
export async function refusePoolRun(tx: Queryable, runner: Runner, leaseId: string, run: CiRun) {
  const { rows } = await tx.query(
    `UPDATE ci_runs SET status='refused', conclusion='refused', reason='claim_refused', ci_minutes_reserved=0, finished_at=now()
     WHERE job_id=$1 AND status='queued' AND runner_id=$2 AND lease_id=$3 RETURNING job_id`, [run.job_id, runner.id, leaseId]);
  if (rows.length) await syncCiCheckRun(tx, { ...run, status: "refused" });
}

/** Turns an inserted run into a pool request, in the same transaction. */
export async function recordPoolRequest(tx: Queryable, run: CiRun, target: RunnerTarget, job: CiJob) {
  if (target.provider !== "pool") return;
  await tx.query(
    `UPDATE ci_runs SET runner_pool_id=$2, requested_labels=$3::jsonb, requested_image=$4,
       claim_deadline=created_at + $5 * interval '1 minute' WHERE job_id=$1`,
    [run.job_id, target.poolId ?? null, JSON.stringify(jobRunsOn(job)), job.image ?? null, POOL_QUEUE_MINUTES]);
}

/** The runner a job's labels select. A refusal is recorded on the run instead of failing the push. */
export async function jobRunner(db: Queryable, workspaceId: string, job: CiJob, model: RepoModel, managed: () => Promise<RunnerTarget>): Promise<{ runner: RunnerTarget; refusal?: RunnerRefusal }> {
  const shadow = envShadowsSecret(job, model) ? { refusal: "env_shadows_secret" as const } : {};
  const unavailable = { runner: poolTarget(), refusal: "ci_runner_not_configured" as const };
  if (managedSize(job)) {
    const runner = await managed().catch((error) => {
      if (error instanceof CiRunnerNotConfiguredError) return null;
      throw error;
    });
    if (!runner) return unavailable;
    // The machine boots GitFacet's own image: another one could not claim the job.
    return job.image ? { runner, refusal: "image_requires_pool" } : { runner, ...shadow };
  }
  const pool = (await listPools(db, workspaceId)).find((candidate) => matchesLabels(jobRunsOn(job), candidate.labels));
  if (!pool) return unavailable;
  if (shadow.refusal) return { runner: poolTarget(pool.id), ...shadow };
  // No runner can open secrets without the pool's key, and none could be deposited (secretTarget).
  return job.secrets_from && !pool.encryption_key_id ? unavailable : { runner: poolTarget(pool.id) };
}

/**
 * Where a folder's secrets are deposited: the pool named by the caller, or the one runner that the
 * jobs reading this folder on main use. A folder nobody reads yet goes to the workspace's default
 * runner, else to its only pool.
 */
export async function secretTarget(db: Queryable, workspaceId: string, jobs: CiJob[], managed: () => Promise<RunnerTarget>, poolId?: string | null): Promise<RunnerTarget> {
  const pools = await listPools(db, workspaceId);
  const usable = (pool: Pool | undefined): RunnerTarget => {
    if (!pool) throw new CiRunnerNotConfiguredError("No active runner pool matches this folder.");
    if (!pool.encryption_key_id) throw new CiRunnerNotConfiguredError(`Runner pool "${pool.name}" has no encryption key yet. Register a runner that is not ephemeral first.`);
    return poolTarget(pool.id);
  };
  if (poolId) return usable(pools.find((pool) => pool.id === poolId));
  const wanted = new Map(jobs.map((job) => {
    const pool = managedSize(job) ? null : pools.find((candidate) => matchesLabels(jobRunsOn(job), candidate.labels));
    return [pool === null ? "managed" : pool?.id ?? "none", pool] as const;
  }));
  if (wanted.size > 1) throw new CiRunnerNotConfiguredError("Jobs that read this folder's secrets use different runners. Give each runner its own secrets folder.");
  const [only] = wanted.values();
  if (only !== undefined || wanted.has("none")) return only === null ? managed() : usable(only);
  try { return await managed(); }
  catch (error) {
    if (!(error instanceof CiRunnerNotConfiguredError) || pools.length !== 1) throw error;
    return usable(pools[0]);
  }
}

type SecretScope = { workspaceId: string; poolId: string; repoId: string; folder: string };
const scope = (s: SecretScope) => [s.workspaceId, s.poolId, s.repoId, s.folder];

export async function listPoolSecrets(db: Queryable, s: SecretScope): Promise<string[]> {
  const { rows } = await db.query<{ name: string }>(
    `SELECT s.name FROM ci_pool_secrets s JOIN ci_runner_pools p ON p.id=s.pool_id AND p.encryption_key_id=s.key_id
     WHERE s.workspace_id=$1 AND s.pool_id=$2 AND s.repo_id=$3 AND s.folder=$4 ORDER BY s.name`, scope(s));
  return rows.map((row) => row.name);
}

/** False when the pool's key changed since the caller sealed the value. */
export async function putPoolSecret(db: Queryable, s: SecretScope, name: string, ciphertext: string, keyId: string): Promise<boolean> {
  const { rows } = await db.query(
    `INSERT INTO ci_pool_secrets(workspace_id,pool_id,repo_id,folder,name,key_id,ciphertext_b64)
     SELECT workspace_id, id, $3, $4, $5, encryption_key_id, $6 FROM ci_runner_pools
     WHERE workspace_id=$1 AND id=$2 AND disabled_at IS NULL AND encryption_key_id=$7 FOR SHARE
     ON CONFLICT (pool_id, repo_id, folder, name) DO UPDATE
       SET key_id=EXCLUDED.key_id, ciphertext_b64=EXCLUDED.ciphertext_b64, updated_at=now() RETURNING name`,
    [...scope(s), name, ciphertext, keyId]);
  return rows.length === 1;
}

export async function deletePoolSecret(db: Queryable, s: SecretScope, name: string) {
  await db.query("DELETE FROM ci_pool_secrets WHERE workspace_id=$1 AND pool_id=$2 AND repo_id=$3 AND folder=$4 AND name=$5", [...scope(s), name]);
}

export async function sealedPoolSecrets(db: Queryable, s: SecretScope, declared: readonly string[]) {
  const { rows } = await db.query<{ name: string; key_id: string; ciphertext_b64: string }>(
    `SELECT s.name, s.key_id, s.ciphertext_b64 FROM ci_pool_secrets s JOIN ci_runner_pools p ON p.id=s.pool_id AND p.encryption_key_id=s.key_id
     WHERE s.workspace_id=$1 AND s.pool_id=$2 AND s.repo_id=$3 AND s.folder=$4 AND s.name=ANY($5::text[])`, [...scope(s), declared]);
  return Object.fromEntries(rows.map(({ name, ...sealed }) => [name, sealed]));
}

/**
 * Drops ciphertext whose declaration left main and returns how many. Nobody can restore one, so a
 * malformed `.permissions` file deletes nothing. A deposit stores the ciphertext before main declares
 * it: `model` may be older than a recent one, which waits for a later sweep.
 */
export async function purgeUndeclaredPoolSecrets(db: Queryable, workspaceId: string, repoId: string, model: RepoModel): Promise<number> {
  if (!declarationsReadable(model)) return 0;
  const { rows } = await db.query<{ pool_id: string; folder: string; name: string }>(
    "SELECT pool_id, folder, name FROM ci_pool_secrets WHERE workspace_id=$1 AND repo_id=$2 AND updated_at < now() - interval '1 hour'", [workspaceId, repoId]);
  const undeclared = rows.filter(({ folder, name }) => !model.perms[folder]?.folder.secrets_ci?.includes(name));
  for (const { pool_id, folder, name } of undeclared) await deletePoolSecret(db, { workspaceId, poolId: pool_id, repoId, folder }, name);
  return undeclared.length;
}
