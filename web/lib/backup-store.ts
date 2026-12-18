// The operator binds one migrated repository to its own private original.
// The public API can request a retry, but cannot select or change a destination.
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

const eligible = `FROM github_backups b
  JOIN workspace_repos r ON r.id = b.repo_id AND r.workspace_id = b.workspace_id
  JOIN github_installations i ON i.installation_id = b.installation_id AND i.workspace_id = b.workspace_id
  WHERE i.backup_only AND i.status = 'active' AND r.enabled AND r.private
    AND r.storage_provider = 'managed_github' AND r.provisioning_state = 'ready' AND r.default_branch = 'main'
    AND r.migrated_from_github_repo_id = b.target_repo_id AND r.storage_repo_id <> b.target_repo_id
    AND r.storage_installation_id <> b.installation_id AND i.account_login = split_part(b.target_repo, '/', 1)`;

/** One short statement, no connection or transaction held across GitHub calls. */
export async function claimBackup(db: Queryable) {
  const { rows } = await db.query(
    `WITH job AS (
       SELECT b.repo_id, r.github_repo, r.storage_installation_id, r.storage_repo_id, i.account_id
       ${eligible} AND b.next_run_at <= now() AND (b.lease_until IS NULL OR b.lease_until <= now())
       ORDER BY b.next_run_at LIMIT 1 FOR UPDATE OF b SKIP LOCKED
     )
     UPDATE github_backups b SET lease_id = gen_random_uuid(), lease_until = now() + interval '5 minutes'
     FROM job WHERE job.repo_id = b.repo_id
     RETURNING b.*, job.github_repo, job.storage_installation_id, job.storage_repo_id, job.account_id`,
  );
  const row = rows[0];
  if (!row) return null;
  return {
    id: String(row.repo_id), lease: String(row.lease_id),
    source: { fullName: String(row.github_repo), id: Number(row.storage_repo_id), installationId: Number(row.storage_installation_id) },
    target: { fullName: String(row.target_repo), id: Number(row.target_repo_id), installationId: Number(row.installation_id), ownerId: Number(row.account_id) },
  };
}

export type BackupJob = NonNullable<Awaited<ReturnType<typeof claimBackup>>>;
export type BackupFailure = "identity" | "diverged" | "unavailable";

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

export async function finishBackup(db: Queryable, job: BackupJob, result: { sha: string } | { error: BackupFailure }) {
  await db.query(
    `UPDATE github_backups SET lease_id = NULL, lease_until = NULL, last_checked_at = now(),
       next_run_at = now() + CASE WHEN $3::text IS NULL THEN interval '2 minutes' ELSE interval '10 minutes' END,
       last_error = $3, last_sha = coalesce($4, last_sha),
       last_success_at = CASE WHEN $3 IS NULL THEN now() ELSE last_success_at END
     WHERE repo_id = $1 AND lease_id = $2 AND lease_until > now()`,
    [job.id, job.lease, "error" in result ? result.error : null, "sha" in result ? result.sha : null],
  );
}
