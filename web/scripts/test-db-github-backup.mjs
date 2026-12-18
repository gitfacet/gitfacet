// Runs in the disposable database created by test-migrations.sh.
import assert from "node:assert/strict";
import pg from "pg";
import { lockServingInstallation, configureBackup, claimBackup, finishBackup, stillAuthorized } from "../lib/backup-store.ts";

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
  await db.query("UPDATE github_backups SET lease_until = now() - interval '1 minute'");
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
  console.log("OK: opt-in, ownership, leases, revocation and detach preserve the managed repository");
} finally {
  await db.end();
}
