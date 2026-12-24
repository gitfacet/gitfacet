import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import test, { after, beforeEach } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { claimCiSweep, runCiMaintenance, type CiMaintenanceSteps } from "./ci-maintenance.ts";
import { declarationsReadable } from "./ci-reconcile.ts";
import { buildModel } from "./model.ts";
import { expireCiRuns } from "./server/ci-lifecycle.ts";
import type { Queryable } from "./server/db.ts";

const pg = new PGlite();
await pg.exec(`CREATE TABLE workspaces(id uuid PRIMARY KEY, slug text NOT NULL);
  CREATE TABLE workspace_repos(id uuid PRIMARY KEY, workspace_id uuid REFERENCES workspaces(id), enabled boolean NOT NULL, UNIQUE (id, workspace_id))`);
for (const migration of ["0010_web_rate_limits", "0012_ci_runner_settings", "0013_ci_runs", "0015_ci_fly_machines", "0018_ci_runner_pools"]) {
  await pg.exec(readFileSync(new URL(`../db/migrations/${migration}.sql`, import.meta.url), "utf8"));
}
after(() => pg.close());
beforeEach(async () => { await pg.exec("TRUNCATE workspaces, workspace_repos, ci_runner_repos, ci_runs, ci_run_logs, web_rate_limits CASCADE"); });

const db = {
  async query(sql: string, values: unknown[] = []) {
    const result = await pg.query(sql, values);
    return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
  },
} as unknown as Queryable;

const run = (sweep: CiMaintenanceSteps["sweep"]) => runCiMaintenance(db, { expire: (repo) => expireCiRuns(db, repo), sweep });
const none = { purged: 0, expired: 0, swept: 0, skipped: 0, failed: 0, deleted: 0 };

async function addRepo(slug: string, enabled = true, runners = ["ci-a", "ci-b"]) {
  const workspace = randomUUID(), repo = randomUUID();
  await pg.query("INSERT INTO workspaces(id, slug) VALUES ($1, $2)", [workspace, slug]);
  await pg.query("INSERT INTO workspace_repos VALUES ($1, $2, $3)", [repo, workspace, enabled]);
  // Two runners for one repository still mean one sweep.
  for (const runner of runners) await addRunner(repo, runner);
  return repo;
}

function addRunner(repo: string, runner: string) {
  return pg.query("INSERT INTO ci_runner_repos(repo_id, runner_repo, runner_org, installation_id) VALUES ($1, $2, 'acme', '1')", [repo, runner]);
}

async function addLogs(count: number, from: number, expiresIn: string) {
  await pg.query(
    `INSERT INTO ci_runs(job_id, workspace_id, repo_id, trigger_event, ref, head_sha, job_name, workflow_dir, workflow_digest,
       trigger_identity, agent_identity, runner_repo, runner_org, runner_installation_id, status, claim_deadline, timeout_minutes)
     SELECT lpad(i::text, 26, '0'), gen_random_uuid(), gen_random_uuid(), 'push:main', 'main', repeat('a', 40), 'job', 'app', repeat('b', 64),
       'alice', 'agent-ci', 'gfct-ci-' || repeat('c', 24), 'acme', 1, 'completed', now(), 5
     FROM generate_series($1::int, $2::int) i`, [from, from + count - 1]);
  await pg.query(
    `INSERT INTO ci_run_logs(job_id, body, expires_at)
     SELECT lpad(i::text, 26, '0'), 'log', now() + $3::interval FROM generate_series($1::int, $2::int) i`,
    [from, from + count - 1, expiresIn]);
}

test("expired logs are purged over several batches and live logs are kept", async () => {
  await addLogs(1_100, 1, "-1 minute");
  await addLogs(3, 2_000, "1 day");
  const counts = await run(async () => assert.fail("no runner to sweep"));
  assert.deepEqual(counts, { ...none, purged: 1_100 });
  assert.equal((await pg.query("SELECT 1 FROM ci_run_logs")).rows.length, 3);
});

test("an idle repository is swept once per 24 h, and again afterwards", async () => {
  const repo = await addRepo("acme");
  await addRepo("disabled", false);
  await addRunner(randomUUID(), "ci-gone");
  const seen: string[][] = [];
  const tick = () => run(async (slug, id) => { seen.push([slug, id]); return { deleted: 2 }; });
  assert.deepEqual(await tick(), { ...none, swept: 1, deleted: 2 });
  assert.deepEqual(await tick(), none);
  assert.deepEqual(seen, [["acme", repo]]);

  const { rows: [row] } = await pg.query<{ hours: number }>(
    "SELECT extract(epoch FROM expires_at - now())::float / 3600 AS hours FROM web_rate_limits");
  assert.ok(row.hours > 23.9 && row.hours <= 24);
  await pg.query("UPDATE web_rate_limits SET expires_at = expires_at - interval '24 hours'");
  assert.equal((await tick()).swept, 1);
  assert.equal((await tick()).swept, 0);
  assert.equal(seen.length, 2);
});

test("two concurrent claims give one winner", async () => {
  const repo = randomUUID();
  const race = async () => (await Promise.all([claimCiSweep(db, repo), claimCiSweep(db, repo)])).filter(Boolean).length;
  assert.equal(await race(), 1);
  await pg.query("UPDATE web_rate_limits SET expires_at = now() - interval '1 second'");
  assert.equal(await race(), 1);
  assert.equal(await claimCiSweep(db, randomUUID()), true);
});

/** A pool of the repository's workspace, with one job it started long ago on a one-job runner. */
async function addDeadPoolJob(repo: string) {
  const { rows: [{ pool, workspace }] } = await pg.query<{ pool: string; workspace: string }>(
    `INSERT INTO ci_runner_pools(workspace_id, name, labels, created_by) SELECT workspace_id, 'gpu', '["gpu"]', 'alice' FROM workspace_repos WHERE id=$1
     RETURNING id AS pool, workspace_id AS workspace`, [repo]);
  const { rows: [{ runner }] } = await pg.query<{ runner: string }>(
    `INSERT INTO ci_runners(pool_id, workspace_id, name, ephemeral, signing_public_key_b64) VALUES ($1, $2, 'box', true, 'key') RETURNING id AS runner`, [pool, workspace]);
  await pg.query(
    `INSERT INTO ci_runs(job_id, workspace_id, repo_id, trigger_event, ref, head_sha, job_name, workflow_dir, workflow_digest, trigger_identity,
       agent_identity, runner_provider, runner_repo, runner_org, runner_installation_id, status, claim_deadline, timeout_minutes, started_at, runner_pool_id, runner_id)
     VALUES (repeat('9', 26), $1, $2, 'push:main', 'main', repeat('a', 40), 'job', 'app', repeat('b', 64), 'alice', 'agent-ci', 'pool', 'pool-' || $3::uuid,
       'pool', 0, 'running', now(), 5, now() - interval '11 minutes', $3, $4)`, [workspace, repo, pool, runner]);
  return { workspace, pool, runner };
}

test("an idle repository closes its dead jobs and its one-job runner loses its access", async () => {
  const { runner } = await addDeadPoolJob(await addRepo("acme", true, []));
  const revoked = async () => (await pg.query<{ revoked: boolean }>("SELECT revoked_at IS NOT NULL AS revoked FROM ci_runners WHERE id=$1", [runner])).rows[0].revoked;
  const failing = await runCiMaintenance(db, { expire: async () => { throw new Error("database busy"); }, sweep: async () => assert.fail("no runner to sweep") });
  assert.deepEqual(failing, { ...none, failed: 1 });
  assert.equal(await revoked(), false);
  assert.deepEqual(await run(async () => assert.fail("no runner to sweep")), { ...none, expired: 1 });
  assert.equal(await revoked(), true);
  assert.deepEqual(await run(async () => assert.fail("no runner to sweep")), none);
});

test("a repository whose only secrets belong to an external pool is swept", async () => {
  const repo = await addRepo("pool-only", true, []);
  const { workspace, pool } = await addDeadPoolJob(repo);
  await pg.query("INSERT INTO ci_pool_secrets(pool_id, workspace_id, repo_id, folder, name, key_id, ciphertext_b64) VALUES ($1, $2, $3, 'prod', 'TOKEN', 'k', 'c')", [pool, workspace, repo]);
  const seen: string[] = [];
  const counts = await run(async (_, id) => { seen.push(id); return { deleted: 1 }; });
  assert.deepEqual(counts, { ...none, expired: 1, swept: 1, deleted: 1 });
  assert.deepEqual(seen, [repo]);
});

test("a failing repository does not block the next, and one that cannot be read counts as skipped", async () => {
  for (const slug of ["broken", "malformed", "healthy"]) await addRepo(slug);
  const seen: string[] = [];
  const counts = await run(async slug => {
    seen.push(slug);
    if (slug === "broken") throw new Error("GitHub unavailable");
    return slug === "malformed" ? { deleted: 0, skipped: true } : { deleted: 1 };
  });
  assert.deepEqual(counts, { ...none, swept: 1, skipped: 1, failed: 1, deleted: 1 });
  assert.deepEqual(seen.sort(), ["broken", "healthy", "malformed"]);
});

test("a malformed .permissions file stops the sweep, a stale file entry does not", async () => {
  const readable = async (text: string) => declarationsReadable(await buildModel(
    [{ path: "prod/.permissions", type: "file" }], async () => text));
  const declared = "version: 2\ninherit: false\ngrants:\n  alice: admin\nsecrets:\n  ci: [DEPLOY_TOKEN]\n";
  assert.equal(await readable(declared), true);
  assert.equal(await readable(declared.replace("  ci: [DEPLOY_TOKEN]\n", "  {}\n")), true);
  assert.equal(await readable(declared + "files:\n  gone.md:\n    inherit: false\n"), true);
  for (const broken of [
    "", "just text", declared + "grants: [\n", declared.replace("version: 2\n", ""),
    declared.replace("[DEPLOY_TOKEN]", "DEPLOY_TOKEN"), declared.replace("  ci: [DEPLOY_TOKEN]\n", "  - DEPLOY_TOKEN\n"),
  ]) assert.equal(await readable(broken), false, broken);
});
