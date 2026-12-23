// Outbound copies of a managed repository's main, one after each change (`next_run_at`: when the
// next one is due, `infinity` when the copy is up to date). Two ways to bind a destination:
// an operator binds a migrated repository to its own private original (configureBackup), and a
// workspace admin binds any managed repository to a new, empty one (configureOwnBackup).
import type { Queryable } from "./server/db.ts";
import { isValidRepo } from "./repo-token.ts";

export type BackupBinding = {
  workspace: string;
  repo: string;
  installationId: number;
  target: string;
  targetId: number;
};

/** Call inside the sync transaction. A sync may have enumerated repositories
 * before conversion, so lock and recheck when persisting a serving origin. */
export async function lockServingInstallation(db: Queryable, installationId: number, workspaceId: string) {
  const { rows } = await db.query(
    `SELECT 1 FROM github_installations WHERE installation_id = $1 AND workspace_id = $2
      AND status = 'active' AND NOT backup_only FOR SHARE`,
    [installationId, workspaceId],
  );
  return rows.length === 1;
}

export class BackupConfigurationError extends Error {}

/** Run inside a transaction. Serialize conversion with new BYO links. */
export async function configureBackup(db: Queryable, input: BackupBinding) {
  if (!isValidRepo(input.target) || ![input.targetId, input.installationId].every((id) => Number.isSafeInteger(id) && id > 0))
    throw new BackupConfigurationError("Invalid backup destination");
  const { rows } = await db.query(
    `SELECT r.id, w.id AS workspace_id FROM workspaces w
       JOIN workspace_repos r ON r.workspace_id = w.id
       JOIN github_installations i ON i.workspace_id = w.id AND i.org_id = w.org_id
      WHERE w.slug = $1 AND r.repo_slug = $2 AND i.installation_id = $3 AND i.account_login = $4
        AND i.status = 'active' AND r.migrated_from_github_repo_id = $5
        AND r.storage_provider = 'managed_github' AND r.provisioning_state = 'ready'
        AND r.enabled AND r.private AND r.default_branch = 'main'
        AND r.storage_repo_id <> $5 AND r.storage_installation_id <> $3
      FOR UPDATE OF i, r`,
    [input.workspace, input.repo, input.installationId, input.target.split("/")[0], input.targetId],
  );
  if (rows.length !== 1) throw new BackupConfigurationError("No matching active installation and migrated private repository");
  const { id, workspace_id } = rows[0];
  const linked = await db.query("SELECT 1 FROM workspace_repos WHERE github_app_installation_id = $1 LIMIT 1", [input.installationId]);
  if (linked.rows.length) throw new BackupConfigurationError("The installation still serves repositories");
  const saved = await db.query(
    `INSERT INTO github_backups (workspace_id, repo_id, installation_id, target_repo_id, target_repo)
     VALUES ($1, $2, $3, $4, $5)
     ON CONFLICT (repo_id) DO UPDATE SET next_run_at = now()
     WHERE github_backups.installation_id = EXCLUDED.installation_id
       AND github_backups.target_repo_id = EXCLUDED.target_repo_id AND github_backups.target_repo = EXCLUDED.target_repo
     RETURNING repo_id`,
    [workspace_id, id, input.installationId, input.targetId, input.target],
  );
  if (!saved.rows.length) throw new BackupConfigurationError("A different backup is already configured");
  await db.query("UPDATE github_installations SET backup_only = true, updated_at = now() WHERE installation_id = $1", [input.installationId]);
}

export type OwnBackupInput = {
  workspaceId: string;
  repoId: string;
  installationId: number;
  target: string;
  targetId: number;
  userId: string;
};
export type OwnBackupResult = "ok" | "not_ready" | "already_configured" | "in_use";

/**
 * Run inside a transaction, once the destination was verified on GitHub (empty, private, in this
 * installation) and the admin's rights were checked. The destination stops being served.
 */
export async function configureOwnBackup(db: Queryable, input: OwnBackupInput): Promise<OwnBackupResult> {
  if (!isValidRepo(input.target) || ![input.targetId, input.installationId].every((id) => Number.isSafeInteger(id) && id > 0))
    throw new BackupConfigurationError("Invalid backup destination");
  // The installation lock keeps a concurrent sync from adding the destination back (upsertRepo).
  const { rows } = await db.query(
    `SELECT 1 FROM workspace_repos r JOIN github_installations i ON i.workspace_id = r.workspace_id
      WHERE r.id = $1 AND r.workspace_id = $2 AND i.installation_id = $3 AND i.account_login = $4
        AND i.status = 'active' AND r.storage_provider = 'managed_github' AND r.provisioning_state = 'ready'
        AND r.enabled AND r.private AND r.default_branch = 'main'
        AND r.storage_repo_id <> $5 AND r.storage_installation_id <> $3
      FOR UPDATE OF i, r`,
    [input.repoId, input.workspaceId, input.installationId, input.target.split("/")[0], input.targetId],
  );
  if (rows.length !== 1) return "not_ready";
  if ((await db.query("SELECT 1 FROM github_backups WHERE repo_id = $1", [input.repoId])).rows.length) return "already_configured";
  // Never the original of another repository, nor one that service accounts already use.
  const used = await db.query(
    `SELECT 1 FROM workspace_repos r
      WHERE (r.migrated_from_github_repo_id = $1 AND r.id <> $2)
         OR (r.github_repo_id = $1 AND (r.workspace_id <> $3 OR r.storage_provider <> 'byo_github'
             OR EXISTS (SELECT 1 FROM workspace_service_accounts s WHERE s.repo_id = r.id)))
      LIMIT 1`,
    [input.targetId, input.repoId, input.workspaceId],
  );
  if (used.rows.length) return "in_use";
  const saved = await db.query(
    `INSERT INTO github_backups (workspace_id, repo_id, installation_id, target_repo_id, target_repo, configured_by)
     VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING RETURNING repo_id`,
    [input.workspaceId, input.repoId, input.installationId, input.targetId, input.target, input.userId],
  );
  if (!saved.rows.length) return "in_use";
  await db.query("INSERT INTO github_backup_destinations (github_repo_id) VALUES ($1) ON CONFLICT DO NOTHING", [input.targetId]);
  await db.query("DELETE FROM workspace_repos WHERE github_repo_id = $1 AND workspace_id = $2 AND storage_provider = 'byo_github'",
    [input.targetId, input.workspaceId]);
  return "ok";
}

/** Stops future copies. What GitHub already received stays there, and is still never served. */
export async function removeBackup(db: Queryable, workspaceId: string, repoId: string): Promise<boolean> {
  const { rows } = await db.query("DELETE FROM github_backups WHERE workspace_id = $1 AND repo_id = $2 RETURNING repo_id", [workspaceId, repoId]);
  return rows.length > 0;
}

/**
 * Main changed: its copy is due now. Written before the push is answered, so a restart can't lose it.
 * `repo` is the storage name the gateway knows. Returns the repository to copy, if it has a backup.
 */
export async function requestBackup(db: Queryable, workspaceId: string, repo: string): Promise<string | null> {
  const { rows } = await db.query(
    `UPDATE github_backups b SET next_run_at = now() FROM workspace_repos r
      WHERE r.id = b.repo_id AND b.workspace_id = $1 AND r.storage_provider = 'managed_github' AND lower(r.github_repo) = lower($2)
      RETURNING b.repo_id`,
    [workspaceId, repo],
  );
  return rows.length ? String(rows[0].repo_id) : null;
}

/** GitHub may still have answered with the commit before the change: look once more shortly. */
export async function recheckBackup(db: Queryable, repoId: string): Promise<void> {
  await db.query("UPDATE github_backups SET next_run_at = LEAST(next_run_at, now() + interval '30 seconds') WHERE repo_id = $1", [repoId]);
}

/** Asks for another copy, at most once per 30 seconds. */
export async function retryBackup(db: Queryable, workspaceId: string, repoId: string): Promise<void> {
  await db.query(
    `UPDATE github_backups
        SET next_run_at = LEAST(next_run_at, GREATEST(now(), last_checked_at + interval '30 seconds'))
      WHERE workspace_id = $1 AND repo_id::text = $2 AND (lease_until IS NULL OR lease_until <= now())
        AND next_run_at > now()`,
    [workspaceId, repoId],
  );
}

/** Whether a GitHub repository is, or was, a backup destination: it must never be served. */
export async function isBackupTarget(db: Queryable, githubRepoId: number): Promise<boolean> {
  const { rows } = await db.query(
    `SELECT 1 FROM github_backups WHERE target_repo_id = $1
      UNION ALL SELECT 1 FROM github_backup_destinations WHERE github_repo_id = $1`,
    [githubRepoId],
  );
  return rows.length > 0;
}

const joins = `FROM github_backups b
  JOIN workspace_repos r ON r.id = b.repo_id AND r.workspace_id = b.workspace_id
  JOIN github_installations i ON i.installation_id = b.installation_id AND i.workspace_id = b.workspace_id`;
const active = `(i.status = 'active' AND r.enabled AND r.private
    AND r.storage_provider = 'managed_github' AND r.provisioning_state = 'ready' AND r.default_branch = 'main'
    AND (b.configured_by IS NOT NULL OR (i.backup_only AND r.migrated_from_github_repo_id = b.target_repo_id))
    AND r.storage_repo_id <> b.target_repo_id
    AND r.storage_installation_id <> b.installation_id AND i.account_login = split_part(b.target_repo, '/', 1))`;
const eligible = `${joins} WHERE ${active}`;

export type BackupStatus = {
  repoId: string;
  repoSlug: string;
  target: string;
  /** `active` is false when the repository or the GitHub installation can't be used right now. */
  active: boolean;
  running: boolean;
  queued: boolean;
  lastError: BackupFailure | null;
  lastSuccessAt: string | null;
};

export async function listBackups(db: Queryable, workspaceId: string): Promise<BackupStatus[]> {
  const { rows } = await db.query(
    `SELECT b.repo_id, r.repo_slug, b.target_repo, b.last_error, b.last_success_at,
            coalesce(b.lease_until > now(), false) AS running,
            coalesce(b.next_run_at <= now() OR b.next_run_at <= b.last_checked_at + interval '30 seconds', false) AS queued,
            coalesce(${active}, false) AS active
       ${joins} WHERE b.workspace_id = $1 ORDER BY r.repo_slug`,
    [workspaceId],
  );
  return rows.map((row) => ({
    repoId: String(row.repo_id), repoSlug: String(row.repo_slug), target: String(row.target_repo),
    active: Boolean(row.active), running: Boolean(row.running), queued: Boolean(row.queued),
    lastError: (row.last_error as BackupFailure | null) ?? null,
    lastSuccessAt: row.last_success_at ? new Date(row.last_success_at as string).toISOString() : null,
  }));
}

/** The next due copy, or `repoId`'s if it is due. One short statement, no connection or transaction held across GitHub calls. */
export async function claimBackup(db: Queryable, repoId: string | null = null) {
  const { rows } = await db.query(
    `WITH job AS (
       SELECT b.repo_id, r.github_repo, r.storage_installation_id, r.storage_repo_id, i.account_id, i.org_id
       ${eligible} AND b.next_run_at <= now() AND ($1::uuid IS NULL OR b.repo_id = $1) AND (b.lease_until IS NULL OR b.lease_until <= now())
       ORDER BY b.next_run_at LIMIT 1 FOR UPDATE OF b SKIP LOCKED
     )
     UPDATE github_backups b SET lease_id = gen_random_uuid(), lease_until = now() + interval '5 minutes',
       next_run_at = now() + interval '5 minutes' -- if this worker dies; earlier once main changes meanwhile
     FROM job WHERE job.repo_id = b.repo_id
     RETURNING b.*, job.github_repo, job.storage_installation_id, job.storage_repo_id, job.account_id, job.org_id`,
    [repoId],
  );
  const row = rows[0];
  if (!row) return null;
  return {
    id: String(row.repo_id), lease: String(row.lease_id),
    source: { fullName: String(row.github_repo), id: Number(row.storage_repo_id), installationId: Number(row.storage_installation_id) },
    target: { fullName: String(row.target_repo), id: Number(row.target_repo_id), installationId: Number(row.installation_id), ownerId: Number(row.account_id) },
    // Set for a destination chosen by an admin: their rights bound every copy, and the first one
    // goes to an empty repository.
    admin: row.configured_by == null ? null : { userId: String(row.configured_by), orgId: String(row.org_id), workspaceId: String(row.workspace_id) },
    first: row.configured_by != null && row.last_sha == null,
  };
}

export type BackupJob = NonNullable<Awaited<ReturnType<typeof claimBackup>>>;
export type BackupFailure = "identity" | "diverged" | "unavailable" | "access";

export async function stillAuthorized(db: Queryable, job: BackupJob) {
  const { rows } = await db.query(
    `SELECT 1 ${eligible} AND b.repo_id = $1 AND b.lease_id = $2 AND b.lease_until > now() + interval '100 seconds'
       AND r.storage_repo_id = $3 AND r.github_repo = $4 AND r.storage_installation_id = $5
       AND b.target_repo_id = $6 AND b.target_repo = $7 AND b.installation_id = $8 AND i.account_id = $9`,
    [job.id, job.lease, job.source.id, job.source.fullName, job.source.installationId,
     job.target.id, job.target.fullName, job.target.installationId, job.target.ownerId],
  );
  return rows.length === 1;
}

/** Up to date until the next change, unless one came during the copy. A failed copy is tried again. */
export async function finishBackup(db: Queryable, job: BackupJob, result: { sha: string } | { error: BackupFailure }) {
  await db.query(
    `UPDATE github_backups SET lease_id = NULL, lease_until = NULL, last_checked_at = now(),
       next_run_at = CASE WHEN next_run_at < lease_until THEN next_run_at
         WHEN $3::text IS NULL THEN 'infinity' ELSE now() + interval '10 minutes' END,
       last_error = $3, last_sha = coalesce($4, last_sha),
       last_success_at = CASE WHEN $3 IS NULL THEN now() ELSE last_success_at END
     WHERE repo_id = $1 AND lease_id = $2 AND lease_until > now()`,
    [job.id, job.lease, "error" in result ? result.error : null, "sha" in result ? result.sha : null],
  );
}
