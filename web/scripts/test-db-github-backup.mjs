// Runs in the disposable database created by test-migrations.sh.
import assert from "node:assert/strict";
import pg from "pg";
import { lockServingInstallation, configureBackup, configureOwnBackup, claimBackup, finishBackup, isBackupTarget, listBackups, recheckBackup, removeBackup, requestBackup, stillAuthorized } from "../lib/backup-store.ts";

const db = new pg.Pool({ connectionString: process.env.DATABASE_URL });
if (new URL(process.env.DATABASE_URL).hostname !== "127.0.0.1") throw new Error("Local test database required");
try {
  await db.query(`INSERT INTO github_installations
    (installation_id, workspace_id, org_id, account_id, account_login, account_type, repository_selection,
     html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login)
    SELECT 123, id, org_id, 321, 'acme', 'Organization', 'selected', 'test', 'user_a', 1, 'a'
    FROM workspaces WHERE slug = 'acme'`);
  await db.query("UPDATE workspace_repos SET enabled = true, default_branch = 'main' WHERE migrated_from_github_repo_id = 555");
  const input = { workspace: "acme", repo: "byo-promote", installationId: 123, target: "acme/byo-promote", targetId: 555 };
  const configure = async (options) => {
    const tx = await db.connect();
    try {
      await tx.query("BEGIN");
      await configureBackup(tx, options);
      await tx.query("COMMIT");
    } catch (error) {
      await tx.query("ROLLBACK");
      throw error;
    } finally {
      tx.release();
    }
  };
  assert.equal(await claimBackup(db), null);
  for (const bad of [{ workspace: "other" }, { target: "other/byo-promote" }, { targetId: 777 }, { repo: "workspace" }])
    await assert.rejects(() => configure({ ...input, ...bad }), /No matching/);
  const workspaceId = (await db.query("SELECT id FROM workspaces WHERE slug = 'acme'")).rows[0].id;
  const sync = await db.connect();
  const operator = await db.connect();
  try {
    await sync.query("BEGIN");
    assert.equal(await lockServingInstallation(sync, 123, workspaceId), true);
    await operator.query("BEGIN");
    await operator.query("SET LOCAL lock_timeout = '150ms'");
    await assert.rejects(() => configureBackup(operator, input), { code: "55P03" });
    await operator.query("ROLLBACK");
    await sync.query("COMMIT");
    await configure(input);
    // A sync that enumerated repos before conversion cannot insert them now.
    assert.equal(await lockServingInstallation(sync, 123, workspaceId), false);
  } finally {
    await sync.query("ROLLBACK");
    await operator.query("ROLLBACK");
    sync.release();
    operator.release();
  }
  await configure(input);
  await assert.rejects(() => configure({ ...input, target: "acme/redirect" }), /different backup/);
  const claims = (await Promise.all(Array.from({ length: 8 }, () => claimBackup(db)))).filter(Boolean);
  assert.equal(claims.length, 1);
  const job = claims[0];
  assert.equal(job.source.id, 556);
  assert.equal(job.target.id, 555);
  assert.equal(await stillAuthorized(db, job), true);
  await db.query("UPDATE github_backups SET lease_until = now() + interval '60 seconds'");
  assert.equal(await stillAuthorized(db, job), false);
  assert.equal(await claimBackup(db), null);
  await db.query("UPDATE github_backups SET lease_until = now() - interval '1 minute', next_run_at = now() - interval '1 minute'");
  const retry = await claimBackup(db);
  assert.notEqual(job.lease, retry.lease);
  assert.equal(await stillAuthorized(db, job), false);
  await finishBackup(db, job, { error: "diverged" });
  assert.equal(await stillAuthorized(db, retry), true);
  await finishBackup(db, retry, { sha: "c".repeat(40) });
  assert.equal(await claimBackup(db), null);
  await configure(input);
  await finishBackup(db, await claimBackup(db), { error: "diverged" });
  const status = (await db.query("SELECT last_sha, last_error FROM github_backups")).rows[0];
  assert.deepEqual(status, { last_sha: "c".repeat(40), last_error: "diverged" });
  await configure(input);
  const running = await claimBackup(db);
  await db.query("UPDATE github_installations SET status = 'suspended' WHERE installation_id = 123");
  assert.equal(await stillAuthorized(db, running), false);
  await db.query("DELETE FROM github_installations WHERE installation_id = 123");
  assert.equal((await db.query("SELECT * FROM github_backups")).rowCount, 0);
  assert.equal((await db.query("SELECT * FROM workspace_repos WHERE storage_repo_id = 556 AND enabled")).rowCount, 1);

  // A destination an admin chose: a serving installation, no provenance, a new empty repository.
  await db.query(`INSERT INTO github_installations
    (installation_id, workspace_id, org_id, account_id, account_login, account_type, repository_selection,
     html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login)
    SELECT 124, id, org_id, 322, 'acme', 'Organization', 'all', 'test', 'user_a', 1, 'a'
    FROM workspaces WHERE slug = 'acme'`);
  const managed = (await db.query("SELECT id FROM workspace_repos WHERE repo_slug = 'workspace' AND workspace_id = $1", [workspaceId])).rows[0].id;
  await db.query("UPDATE workspace_repos SET default_branch = 'main' WHERE id = $1", [managed]);
  for (const [id, name] of [[900, "acme/new-backup"], [901, "acme/served"]])
    await db.query(`INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id, default_branch, private, enabled, storage_provider, provisioning_state)
      VALUES ($1, $2, 124, $3, 'main', true, true, 'byo_github', 'ready')`, [workspaceId, name, id]);
  await db.query(`INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id)
    SELECT 'mch_backup901', workspace_id, id FROM workspace_repos WHERE github_repo_id = 901`);
  const mine = { workspaceId, repoId: managed, installationId: 124, target: "acme/new-backup", targetId: 900, userId: "user_a" };
  const own = async (change = {}) => {
    const tx = await db.connect();
    try {
      await tx.query("BEGIN");
      const result = await configureOwnBackup(tx, { ...mine, ...change });
      await tx.query("COMMIT");
      return result;
    } finally {
      tx.release();
    }
  };
  const other = (await db.query("SELECT id FROM workspaces WHERE slug = 'other'")).rows[0].id;
  assert.equal(await own({ workspaceId: other }), "not_ready");
  assert.equal(await own({ target: "elsewhere/new-backup" }), "not_ready");
  assert.equal(await own({ targetId: 555, target: "acme/byo-promote" }), "in_use");
  assert.equal(await own({ targetId: 901, target: "acme/served" }), "in_use");
  assert.equal((await db.query("SELECT * FROM github_backups")).rowCount, 0);
  assert.equal(await own(), "ok");
  assert.equal(await own({ targetId: 902, target: "acme/second" }), "already_configured");
  assert.equal(await isBackupTarget(db, 900), true);
  assert.equal((await db.query("SELECT * FROM workspace_repos WHERE github_repo_id = 900")).rowCount, 0);
  assert.equal((await db.query("SELECT backup_only FROM github_installations WHERE installation_id = 124")).rows[0].backup_only, false);
  const [listed] = await listBackups(db, workspaceId);
  assert.deepEqual([listed.repoId, listed.target, listed.active, listed.queued], [managed, "acme/new-backup", true, true]);
  // Setup copies this repository right away, never another one, and not twice at once.
  assert.equal(await claimBackup(db, "00000000-0000-4000-8000-000000000009"), null);
  const firstCopy = await claimBackup(db, managed);
  assert.equal(await claimBackup(db), null);
  assert.equal(firstCopy.first, true);
  assert.deepEqual(firstCopy.admin, { userId: "user_a", orgId: "org_ok", workspaceId });
  assert.equal(await stillAuthorized(db, firstCopy), true);
  await finishBackup(db, firstCopy, { sha: "d".repeat(40) });
  // Up to date: nothing to do until main changes.
  const due = async () => (await db.query("SELECT next_run_at::text AS at FROM github_backups")).rows[0].at;
  assert.equal(await due(), "infinity");
  assert.equal((await listBackups(db, workspaceId))[0].queued, false);
  const storage = firstCopy.source.fullName;
  assert.equal(await requestBackup(db, other, storage), null);
  assert.equal(await requestBackup(db, workspaceId, "gitfacet-repos/unknown"), null);
  assert.equal(await requestBackup(db, workspaceId, storage.toUpperCase()), managed);
  const secondCopy = await claimBackup(db, managed);
  assert.equal(secondCopy.first, false);
  // Main changes during the copy: another one is due as soon as it ends.
  assert.equal(await requestBackup(db, workspaceId, storage), managed);
  assert.equal(await claimBackup(db, managed), null);
  await finishBackup(db, secondCopy, { sha: "e".repeat(40) });
  const thirdCopy = await claimBackup(db, managed);
  assert.ok(thirdCopy);
  await finishBackup(db, thirdCopy, { sha: "f".repeat(40) });
  assert.equal(await due(), "infinity");
  // A stale answer from GitHub, then a failure: both come back on their own.
  await recheckBackup(db, managed);
  assert.notEqual(await due(), "infinity");
  assert.equal(await claimBackup(db), null);
  await db.query("UPDATE github_backups SET next_run_at = now()");
  const lastCopy = await claimBackup(db);
  await finishBackup(db, lastCopy, { error: "access" });
  assert.notEqual(await due(), "infinity");
  assert.equal((await listBackups(db, workspaceId))[0].lastError, "access");
  assert.deepEqual(await listBackups(db, other), []);
  assert.equal(await removeBackup(db, other, managed), false);
  assert.equal(await removeBackup(db, workspaceId, managed), true);
  // Stopping, then losing the installation, must not let a sync serve the copy.
  assert.equal((await db.query("SELECT * FROM github_backups")).rowCount, 0);
  assert.equal(await isBackupTarget(db, 900), true);
  await db.query("DELETE FROM github_installations WHERE installation_id = 124");
  assert.equal(await isBackupTarget(db, 900), true);
  assert.equal(await isBackupTarget(db, 902), false);
  console.log("OK: opt-in, ownership, leases, revocation and detach preserve the managed repository");
} finally {
  await db.end();
}
