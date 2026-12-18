import type { Queryable } from "./server/db.ts";
import { encryptSyncToken } from "./facet-sync-crypto.ts";

type Destination = { account_id: string; namespace: string; repo_prefix: string };
export type Target = Destination & { machine_id: string; service_account_name: string };
export type Snapshot = { filter_hash: string; facet_tip: string; main_head: string };
export type SyncJob = Target & {
  id: string; lease_id: string; repo_id: string | null; workspace_id: string; repo: string;
  authorized: boolean; delete_requested: boolean; encrypted_api_token: Buffer;
  generation: number; active_remote_repo: string | null; active_remote_id: string | null;
  pending_generation: number | null; pending_filter_hash: string | null; pending_remote_id: string | null;
  retiring_remote_repo: string | null; retiring_remote_id: string | null;
  last_filter_hash: string | null; last_facet_tip: string | null;
};

export function syncBinding(t: Target) {
  return JSON.stringify([t.machine_id, t.service_account_name, t.account_id, t.namespace, t.repo_prefix]);
}

export async function listTargets(db: Queryable, repoId: string) {
  const { rows } = await db.query(
    `SELECT id, service_account_name, provider, account_id, namespace, repo_prefix, generation,
            active_remote_repo, status, delete_requested, retry_count, next_retry_at, last_error, updated_at
       FROM facet_sync_targets WHERE repo_id = $1 ORDER BY service_account_name`, [repoId],
  );
  return rows;
}

// Recheck the machine binding in the insert itself. Updates rotate only the credential.
// Changing a destination or machine requires retiring its existing generations first.
export async function configureTarget(db: Queryable, repoId: string, t: Target, token: string) {
  const { rows } = await db.query(
    `INSERT INTO facet_sync_targets AS t
       (repo_id, machine_id, service_account_name, account_id, namespace, repo_prefix, encrypted_api_token)
     SELECT r.id, s.machine_id, $3, $4, $5, $6, $7
       FROM workspace_repos r JOIN workspace_service_accounts s ON s.repo_id = r.id AND s.workspace_id = r.workspace_id
      WHERE r.id = $1 AND s.machine_id = $2 AND r.enabled AND r.default_branch = 'main'
     ON CONFLICT (repo_id, service_account_name) DO UPDATE SET
       encrypted_api_token = EXCLUDED.encrypted_api_token, updated_at = now(), next_retry_at = now(), retry_count = 0
     WHERE (t.lease_until IS NULL OR t.lease_until <= now()) AND t.machine_id = EXCLUDED.machine_id
       AND t.account_id = EXCLUDED.account_id AND t.namespace = EXCLUDED.namespace AND t.repo_prefix = EXCLUDED.repo_prefix
     RETURNING id`,
    [repoId, t.machine_id, t.service_account_name, t.account_id, t.namespace, t.repo_prefix, encryptSyncToken(token, syncBinding(t))],
  );
  return rows[0]?.id as string | undefined;
}

export async function scheduleTarget(db: Queryable, repoId: string, id: string, remove: boolean) {
  const { rows } = await db.query(
    `UPDATE facet_sync_targets SET delete_requested = $3, next_retry_at = now(), updated_at = now(), status = 'pending'
      WHERE repo_id = $1 AND id = $2 AND (NOT delete_requested OR $3)
        AND (lease_until IS NULL OR lease_until <= now()) RETURNING id`, [repoId, id, remove],
  );
  return rows.length === 1;
}

const source = `LEFT JOIN workspace_repos r ON r.id = t.repo_id
  LEFT JOIN workspaces w ON w.id = r.workspace_id
  LEFT JOIN workspace_service_accounts s ON s.repo_id = r.id AND s.workspace_id = w.id AND s.machine_id = t.machine_id`;
const eligible = `s.machine_id IS NOT NULL AND r.enabled AND r.default_branch = 'main' AND r.provisioning_state = 'ready'`;
const publicRepo = `CASE WHEN r.storage_provider = 'managed_github' THEN w.slug || '/' || r.repo_slug
                    ELSE w.slug || '/gh/' || r.github_repo END`;

// One statement and no open transaction during provider I/O. Include retired sources so
// unlinking a machine or deleting a workspace cannot silently abandon a remote generation.
export async function claimTarget(db: Queryable, id?: string) {
  const { rows } = await db.query<SyncJob>(
    `WITH job AS (
       SELECT t.id, w.id AS workspace_id, ${publicRepo} AS repo, ${eligible} AS authorized
       FROM facet_sync_targets t ${source}
       WHERE ($1::uuid IS NULL OR t.id = $1) AND next_retry_at <= now()
         AND (lease_until IS NULL OR lease_until <= now())
       ORDER BY next_retry_at LIMIT 1 FOR UPDATE OF t SKIP LOCKED
     )
     UPDATE facet_sync_targets t SET lease_id = gen_random_uuid(), lease_until = now() + interval '5 minutes',
       status = 'syncing', updated_at = now()
     FROM job WHERE t.id = job.id RETURNING t.*, job.workspace_id, job.repo, job.authorized`, [id ?? null],
  );
  return rows[0] ?? null;
}

const leased = "id = $1 AND lease_id = $2 AND lease_until > now()";
export function syncLease(db: Queryable, job: SyncJob) {
  async function update(set: string, args: unknown[] = []) {
    const { rows } = await db.query(
      `UPDATE facet_sync_targets SET updated_at = now(), ${set} WHERE ${leased} RETURNING next_generation`,
      [job.id, job.lease_id, ...args],
    );
    if (!rows.length) throw new Error("Sync lease expired");
    return Number(rows[0].next_generation);
  }
  return {
    async live() {
      const { rows } = await db.query(
        `SELECT 1 FROM facet_sync_targets WHERE ${leased} AND lease_until > now() + interval '10 seconds'`,
        [job.id, job.lease_id],
      );
      if (!rows.length) throw new Error("Sync lease expired");
    },
    async authorized() {
      const { rows } = await db.query(
        `SELECT 1 FROM facet_sync_targets t ${source}
          WHERE t.id = $1 AND t.lease_id = $2 AND t.lease_until > now() + interval '100 seconds'
          AND NOT t.delete_requested AND ${eligible} AND w.id = $3 AND ${publicRepo} = $4`,
        [job.id, job.lease_id, job.workspace_id, job.repo],
      );
      if (!rows.length) throw new Error("Sync authorization expired");
    },
    // Never adopt an existing remote after an ambiguous create. Reserve a fresh name.
    reserve: async () => (await update("next_generation = next_generation + 1")) - 1,
    stage: (generation: number, id: string, hash: string) =>
      update("pending_generation = $3, pending_remote_id = $4, pending_filter_hash = $5", [generation, id, hash]),
    clearPending: () => update("pending_generation = NULL, pending_remote_id = NULL, pending_filter_hash = NULL"),
    clearRetiring: () => update("retiring_remote_repo = NULL, retiring_remote_id = NULL"),
    activate: (snapshot: Snapshot, generation: number, name: string, remoteId: string) =>
      update(`retiring_remote_repo = CASE WHEN active_remote_repo <> $4 THEN active_remote_repo END,
              retiring_remote_id = CASE WHEN active_remote_repo <> $4 THEN active_remote_id END,
              generation = $3, active_remote_repo = $4, active_remote_id = $5,
              last_filter_hash = $6, last_facet_tip = $7, last_main_head = $8,
              pending_generation = NULL, pending_remote_id = NULL, pending_filter_hash = NULL`,
             [generation, name, remoteId, snapshot.filter_hash, snapshot.facet_tip, snapshot.main_head]),
    async finish(status: "ready" | "revoked" | "delete") {
      if (status === "delete") {
        await db.query(`DELETE FROM facet_sync_targets WHERE ${leased}`, [job.id, job.lease_id]);
        return;
      }
      await update(`lease_id = NULL, lease_until = NULL, retry_count = 0, last_error = NULL, status = $3,
                    next_retry_at = now() + interval '2 minutes'` + (status === "revoked" ?
        ", active_remote_repo = NULL, active_remote_id = NULL, last_filter_hash = NULL, last_facet_tip = NULL, last_main_head = NULL" : ""), [status]);
    },
    fail: (reason: "unavailable" | "cleanup") => update(
      `lease_id = NULL, lease_until = NULL, status = 'failed', last_error = $3,
       next_retry_at = now() + interval '30 seconds' * power(2, least(retry_count, 6)), retry_count = retry_count + 1`, [reason]),
  };
}
