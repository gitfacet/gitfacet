import assert from "node:assert/strict";
import { generateKeyPairSync, randomBytes, randomUUID, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import test, { after } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { buildModel } from "./model.ts";
import { CiClaimRefused, claimVerifiedRun } from "./ci-claim-service.ts";
import { authorizeDispatch, refuseDispatch, type CiRun } from "./ci-dispatch.ts";
import { poolTarget, resolveRunnerTarget, type RunnerTarget } from "./ci-provider.ts";
import { runnerPoolSettings, type PoolSettingsDeps } from "./ci-runner-pool-settings.ts";
import {
  canonicalRunnerRequest, createPoolSchema, encryptionKeyId, matchesLabels, readRunnerSignature, registerSchema, validCiphertext, verifyEd25519,
} from "./ci-runner-pools.ts";
import { parseCiWorkflow, type CiJob } from "./ci-workflow.ts";
import { CiRunnerNotConfiguredError } from "./github-ci-config.ts";
import { sealSecret } from "./sealed-box.ts";
import { completeCiRun, expireCiRuns, insertCiRun } from "./server/ci-lifecycle.ts";
import * as pools from "./server/ci-runner-pools.ts";
import type { Queryable } from "./server/db.ts";
import { authenticateRunner } from "./server/runner-auth.ts";

const HEAD = "c".repeat(40);
const boxKey = () => generateKeyPairSync("x25519").publicKey.export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
const signingKey = () => {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  return { privateKey, public: publicKey.export({ format: "der", type: "spki" }).subarray(-32).toString("base64") };
};
const files: Record<string, string> = {
  ".permissions": "version: 2\ngrants:\n  alice: admin\n  agent-ci: read\n",
  ".org/identities.yaml": "version: 3\nidentities:\n  alice: { type: user, sub: user_alice }\n  agent-ci: { type: service, sub: mch_ci }\n",
  "prod/.permissions": "version: 2\ngrants:\n  alice: admin\n  agent-ci: read\nsecrets:\n  ci: [DEPLOY_KEY, OTHER_KEY]\n",
};
const model = await buildModel(Object.keys(files).map((path) => ({ path, type: "file" as const })), async (path) => files[path]);
const job = (fields: Record<string, unknown> = {}): CiJob => parseCiWorkflow(".gitfacet/ci.yaml",
  JSON.stringify({ version: 1, jobs: { build: { on: ["push:main"], as: "agent-ci", run: ["true"], runs_on: ["gpu"], ...fields } } }), "").jobs.build;

// Starting PGlite takes seconds: every test shares one, and works in its own workspaces.
const pg = new PGlite();
after(() => pg.close());
const shared = migrate();
async function migrate() {
  await pg.exec("CREATE TABLE workspaces(id uuid PRIMARY KEY); CREATE TABLE workspace_repos(id uuid PRIMARY KEY, workspace_id uuid, UNIQUE(id,workspace_id))");
  for (const name of ["0010_web_rate_limits", "0011_pull_requests", "0012_ci_runner_settings", "0013_ci_runs", "0015_ci_fly_machines", "0018_ci_runner_pools"]) {
    await pg.exec(readFileSync(new URL(`../db/migrations/${name}.sql`, import.meta.url), "utf8"));
  }
  const db = {
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
  } as unknown as Queryable;
  return { pg, db };
}

async function database() {
  const { db } = await shared;
  async function workspace() {
    const id = randomUUID(), repo = randomUUID();
    await pg.query("INSERT INTO workspaces(id) VALUES($1)", [id]);
    await pg.query("INSERT INTO workspace_repos VALUES($1,$2)", [repo, id]);
    return { id, repo };
  }
  type Workspace = Awaited<ReturnType<typeof workspace>>;
  const pool = async (ws: Workspace, name = "gpu", labels = ["gpu", "linux"], key?: string) =>
    (await pools.createPool(db, ws.id, { name, labels, encryption_public_key_b64: key }, "user_alice"))!;
  async function runner(ws: Workspace, poolId: string, input: { ephemeral?: boolean; key?: string; labels?: string[] } = {}) {
    const { registration_token } = (await pools.mintRegistrationToken(db, ws.id, poolId, false, "user_alice"))!;
    const keys = signingKey();
    const registered = (await pools.registerRunner(db, {
      registration_token, name: "box", ephemeral: input.ephemeral ?? false, labels: input.labels,
      signing_public_key_b64: keys.public, encryption_public_key_b64: input.key,
    }))!;
    const load = async () => (await pools.loadActiveRunner(db, registered.runner_id))!;
    return { ...keys, id: registered.runner_id, load, active: await load() };
  }
  async function dispatch(ws: Workspace, spec: CiJob, managed: () => Promise<RunnerTarget> = async () => { throw new CiRunnerNotConfiguredError(); }) {
    const selected = await pools.jobRunner(db, ws.id, spec, model, managed);
    const { run } = refuseDispatch(authorizeDispatch({
      model, job: { ...spec, id: "build" }, workflowDir: "", workspaceId: ws.id, repoId: ws.repo, ref: "main", headSha: HEAD,
      triggerEvent: "push:main", triggerIdentity: "alice", runner: selected.runner,
    }), selected.refusal);
    await insertCiRun(db, run);
    await pools.recordPoolRequest(db, run, selected.runner, spec);
    return read(run.job_id);
  }
  const read = async (id: string) => (await pg.query<CiRun>("SELECT * FROM ci_runs WHERE job_id=$1", [id])).rows[0];
  const consume = async (active: pools.Runner, lease: { job_id: string; lease_id: string }, hash = randomBytes(32).toString("hex")) =>
    pools.consumePoolRun(db, active, lease.lease_id, await read(lease.job_id), hash, randomBytes(16).toString("hex"), new Date());
  return { db, workspace, pool, runner, dispatch, read, consume };
}

test("labels, pool names, keys and ciphertexts are validated strictly", () => {
  assert.ok(matchesLabels(["gpu"], ["linux", "gpu"]));
  assert.ok(!matchesLabels(["gpu", "arm64"], ["linux", "gpu"]));
  assert.ok(!matchesLabels([], ["gpu"]));
  const valid = { name: "gpu", labels: ["gpu"] };
  assert.ok(createPoolSchema.safeParse(valid).success);
  for (const bad of [{ name: "GPU" }, { labels: [] }, { labels: ["managed:small"] }, { labels: ["a", "a"] }, { labels: ["a b"] },
    { encryption_public_key_b64: Buffer.alloc(31).toString("base64") }, { extra: 1 }]) {
    assert.ok(!createPoolSchema.safeParse({ ...valid, ...bad }).success, JSON.stringify(bad));
  }
  const registration = { registration_token: "gfrt_x", name: "box 1", ephemeral: false, signing_public_key_b64: Buffer.alloc(32).toString("base64"), labels: [] };
  assert.ok(registerSchema.safeParse(registration).success);
  for (const name of ["", " box", "bo\nx", "b\u202ex"]) assert.ok(!registerSchema.safeParse({ ...registration, name }).success);
  assert.ok(validCiphertext(sealSecret(boxKey(), "value")));
  assert.ok(!validCiphertext("plain text"));
  assert.ok(!validCiphertext(Buffer.alloc(48).toString("base64")));
});

test("the signature vector published with gfct-runner verifies", () => {
  const message = (timestamp: string) => canonicalRunnerRequest("POST", "/api/v1/runner/poll", timestamp, "000102030405060708090a0b0c0d0e0f", Buffer.from("{}"));
  const signature = Buffer.from("n8OHXWibeLXN8mJ7WPIBwGURHOo+RGH6nNDZ+FWaw7YI1cs9U1eM952bncqi9uW19v12OEbMvPPhAcaV60zmCQ==", "base64");
  assert.ok(verifyEd25519("A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=", message("1766440000"), signature));
  assert.ok(!verifyEd25519("A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg=", message("1766440001"), signature));
});

test("a runner request is valid for 60 seconds either way", () => {
  const headers = new Headers({
    "X-GitFacet-Runner-Id": randomUUID(), "X-GitFacet-Timestamp": "1766440000", "X-GitFacet-Nonce": "0".repeat(32),
    "X-GitFacet-Signature": `ed25519=${Buffer.alloc(64).toString("base64")}`,
  });
  for (const drift of [-60, 0, 60]) assert.ok(readRunnerSignature(headers, 1766440000 + drift), String(drift));
  for (const drift of [-61, 61]) assert.equal(readRunnerSignature(headers, 1766440000 + drift), null, String(drift));
});

test("a runner request is accepted once, inside its window, for its exact method, path and body", async () => {
  const { db, workspace, pool, runner } = await database();
  const ws = await workspace();
  const { id: poolId } = await pool(ws);
  const box = await runner(ws, poolId);
  const send = (change: { path?: string; signedPath?: string; body?: string; age?: number; key?: typeof box.privateKey; nonce?: string } = {}) => {
    const path = change.path ?? "/api/v1/runner/poll";
    const timestamp = String(Math.floor(Date.now() / 1000) - (change.age ?? 0));
    const nonce = change.nonce ?? randomBytes(16).toString("hex");
    const canonical = canonicalRunnerRequest("POST", change.signedPath ?? path, timestamp, nonce, Buffer.from("{}"));
    const req = new Request(`https://app.example.test${path}`, { method: "POST", headers: {
      "X-GitFacet-Runner-Id": box.id, "X-GitFacet-Timestamp": timestamp, "X-GitFacet-Nonce": nonce,
      "X-GitFacet-Signature": `ed25519=${sign(null, Buffer.from(canonical), change.key ?? box.privateKey).toString("base64")}`,
    } });
    return authenticateRunner(req, Buffer.from(change.body ?? "{}"), db, "secret");
  };
  assert.equal(canonicalRunnerRequest("post", "/p", "1", "n", Buffer.from("{}")),
    "POST\n/p\n1\nn\n44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a");
  const nonce = randomBytes(16).toString("hex");
  // A forged request must not burn the nonce of the real one.
  assert.equal(await send({ nonce, key: signingKey().privateKey }), null);
  assert.equal((await send({ nonce }))?.id, box.id);
  assert.equal(await send({ nonce }), null);
  assert.equal(await send({ body: '{"capabilities":{"docker":true}}' }), null);
  assert.equal(await send({ signedPath: "/api/v1/runner/claim" }), null);
  for (const age of [600, -600]) assert.equal(await send({ age }), null);
  assert.ok(await pools.revokeRunner(db, ws.id, poolId, box.id));
  assert.equal(await send(), null);
});

test("a registration token works once, before it expires, and only for the runners it allows", async () => {
  const { db, workspace, pool } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const register = (registration_token: string, ephemeral = false) => pools.registerRunner(db, { registration_token, name: "box", ephemeral, signing_public_key_b64: signingKey().public });
  const mint = async (ephemeralOnly = false) => (await pools.mintRegistrationToken(db, ws.id, id, ephemeralOnly, "user_alice"))!.registration_token;
  const once = await mint();
  assert.ok(!JSON.stringify((await pg.query("SELECT * FROM ci_runner_registration_tokens")).rows).includes(once));
  assert.equal((await register(once))?.pool_id, id);
  assert.equal(await register(once), null);
  assert.equal(await register("gfrt_unknown"), null);
  const ephemeral = await mint(true);
  assert.equal(await register(ephemeral), null);
  assert.ok(await register(ephemeral, true));
  const late = await mint();
  await pg.query("UPDATE ci_runner_registration_tokens SET expires_at=now() - interval '1 second' WHERE pool_id=$1 AND used_at IS NULL", [id]);
  assert.equal(await register(late), null);
  const other = await workspace();
  assert.equal(await pools.mintRegistrationToken(db, other.id, id, false, "user_eve"), null);
});

test("jobs reach the pool their labels name, one runner at a time, and never another pool or workspace", async () => {
  const { db, workspace, pool, runner, dispatch, read, consume } = await database();
  const ws = await workspace(), other = await workspace();
  const gpu = await pool(ws), arm = await pool(ws, "arm", ["arm64"]), foreign = await pool(other);
  const first = await runner(ws, gpu.id), second = await runner(ws, gpu.id);
  const queued = await dispatch(ws, job());
  assert.deepEqual([queued.status, queued.runner_provider, queued.runner_pool_id, queued.requested_labels], ["queued", "pool", gpu.id, ["gpu"]]);
  for (const outsider of [await runner(ws, arm.id), await runner(other, foreign.id)]) {
    assert.equal(await pools.leaseJob(db, outsider.active, true), null);
  }
  const lease = (await pools.leaseJob(db, first.active, false))!;
  assert.equal(lease.job_id, queued.job_id);
  assert.equal(await pools.leaseJob(db, second.active, false), null);
  const leased = await read(queued.job_id);
  assert.ok(pools.holdsLease(leased, first.active, lease.lease_id, new Date()));
  assert.ok(!pools.holdsLease(leased, second.active, lease.lease_id, new Date()));
  assert.ok(!pools.holdsLease(leased, first.active, randomUUID(), new Date()));
  assert.equal(await consume(second.active, lease), false);

  // An expired lease returns to the queue, and its holder can no longer claim.
  await pg.query("UPDATE ci_runs SET lease_expires_at=now() - interval '1 second' WHERE job_id=$1", [queued.job_id]);
  assert.equal(await consume(first.active, lease), false);
  const retry = (await pools.leaseJob(db, second.active, false))!;
  assert.notEqual(retry.lease_id, lease.lease_id);
  assert.equal(await consume(first.active, lease), false);
  assert.equal(await consume(second.active, retry), true);
  assert.equal(await consume(second.active, retry), false);
  assert.equal((await read(queued.job_id)).status, "running");

  // The database itself refuses a run bound to another workspace's pool.
  await assert.rejects(pg.query("UPDATE ci_runs SET runner_pool_id=$1, runner_repo=$2 WHERE job_id=$3", [foreign.id, `pool-${foreign.id}`, queued.job_id]), /foreign key/);
});

test("a job that no runner can execute is recorded as skipped, with its reason", async () => {
  const { workspace, pool, dispatch } = await database();
  const ws = await workspace();
  const managed = async (): Promise<RunnerTarget> => ({ provider: "fly", org: "ci", installationId: 0, repoName: `gfct-ci-${"0".repeat(24)}` });
  const outcome = async (...args: [CiJob, typeof managed?]) => {
    const { status, reason, ci_minutes_reserved } = await dispatch(ws, ...args);
    return [status, reason, ci_minutes_reserved];
  };
  assert.deepEqual(await outcome(job()), ["skipped", "ci_runner_not_configured", 0]);
  const { id } = await pool(ws);
  assert.deepEqual(await outcome(job({ runs_on: ["gpu", "arm64"] })), ["skipped", "ci_runner_not_configured", 0]);
  assert.deepEqual(await outcome(job({ runs_on: "managed:large", image: "node:22" }), managed), ["skipped", "image_requires_pool", 0]);
  assert.deepEqual(await outcome(job({ secrets_from: "prod", env: { DEPLOY_KEY: "x" } })), ["skipped", "env_shadows_secret", 0]);
  assert.equal((await dispatch(ws, job({ runs_on: "managed:large" }), managed)).runner_provider, "fly");
  assert.equal((await dispatch(ws, job({ image: "node:22" }))).runner_pool_id, id);
});

test("with managed runners off, a managed job is skipped and the other jobs of the push start", async () => {
  const { workspace, pool, dispatch } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const { jobs } = parseCiWorkflow(".gitfacet/ci.yaml", JSON.stringify({ version: 1, jobs: Object.fromEntries(
    Object.entries({ before: ["gpu"], small: "managed:small", unset: undefined, after: ["linux"] })
      .map(([name, runs_on]) => [name, { on: ["push:main"], as: "agent-ci", run: ["true"], runs_on }])) }), "");
  const managed = async () => resolveRunnerTarget("acme", "app", "", { org: null, installation_id: null }, { FLY_CI_MODE: "disabled" });
  const runs = [];
  for (const spec of Object.values(jobs)) runs.push(await dispatch(ws, spec, managed));
  assert.deepEqual(runs.map((run) => [run.status, run.reason, run.runner_pool_id]), [
    ["queued", null, id], ["skipped", "ci_runner_not_configured", null], ["skipped", "ci_runner_not_configured", null], ["queued", null, id],
  ]);
  // Only a missing configuration is a skip: an outage still fails the request, which can be retried.
  await assert.rejects(dispatch(ws, jobs.small, async () => { throw new Error("database down"); }), /database down/);
});

test("a label removed from the pool withholds its waiting jobs, leased or not", async () => {
  const { db, workspace, pool, runner, dispatch, read, consume } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const box = await runner(ws, id);
  const labels = (next: string[]) => pools.updatePool(db, ws.id, id, { labels: next });
  const queued = await dispatch(ws, job({ runs_on: ["gpu", "linux"] }));
  await labels(["linux"]);
  assert.equal(await pools.leaseJob(db, box.active, false), null);
  const other = await dispatch(ws, job({ runs_on: ["linux"] }));
  assert.equal((await pools.leaseJob(db, box.active, false))?.job_id, other.job_id, "a withheld job does not block the queue");

  await labels(["gpu", "linux"]);
  const lease = (await pools.leaseJob(db, box.active, false))!;
  assert.equal(lease.job_id, queued.job_id);
  await labels(["linux"]);
  assert.equal(await consume(box.active, lease), false);
  assert.equal((await read(queued.job_id)).status, "queued");
  await labels(["gpu", "linux", "arm64"]);
  assert.equal(await consume(box.active, lease), true);
});

test("the labels a runner reports narrow its jobs and never widen them", async () => {
  const { db, workspace, pool, runner, dispatch, consume } = await database();
  const ws = await workspace();
  const gpu = await pool(ws), arm = await pool(ws, "arm", ["arm64"]);
  const partial = await runner(ws, gpu.id, { labels: ["linux"] }), full = await runner(ws, gpu.id, { labels: ["gpu", "linux", "big"] });
  const greedy = await runner(ws, arm.id, { labels: ["gpu", "linux", "arm64"] });
  const queued = await dispatch(ws, job());
  assert.equal(await pools.leaseJob(db, greedy.active, false), null);
  assert.equal(await pools.leaseJob(db, partial.active, false), null);
  const lease = (await pools.leaseJob(db, full.active, false))!;
  assert.equal(lease.job_id, queued.job_id);
  await pg.query("UPDATE ci_runners SET labels='[\"linux\"]' WHERE id=$1", [full.id]);
  assert.equal(await consume(full.active, lease), false);
});

test("a job with secrets is skipped while its pool has no key, and queued once it has one", async () => {
  const { workspace, pool, runner, dispatch } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const outcome = async (fields = {}) => {
    const { status, reason, runner_pool_id } = await dispatch(ws, job(fields));
    return [status, reason, runner_pool_id];
  };
  const skipped = ["skipped", "ci_runner_not_configured", null];
  assert.deepEqual(await outcome({ secrets_from: "prod" }), skipped);
  assert.deepEqual(await outcome(), ["queued", null, id]);
  // A newer pool that has a key does not take over: secrets are deposited on the oldest match.
  await pool(ws, "keyed", ["gpu"], boxKey());
  assert.deepEqual(await outcome({ secrets_from: "prod" }), skipped);
  await runner(ws, id, { key: boxKey() });
  assert.deepEqual(await outcome({ secrets_from: "prod" }), ["queued", null, id]);
});

test("image jobs need Docker and secret jobs need the pool's own key", async () => {
  const { db, workspace, pool, runner, dispatch } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const key = boxKey();
  // An ephemeral runner never gives a pool its key. The first lasting one does.
  await runner(ws, id, { key: boxKey(), ephemeral: true });
  assert.equal((await pools.getPool(db, ws.id, id))?.encryption_key_id, null);
  const holder = await runner(ws, id, { key }), stranger = await runner(ws, id, { key: boxKey() });
  assert.equal((await pools.getPool(db, ws.id, id))?.encryption_key_id, encryptionKeyId(key));
  assert.deepEqual([holder.active.opens_secrets, stranger.active.opens_secrets], [true, false]);
  const secret = await dispatch(ws, job({ secrets_from: "prod" }));
  assert.equal(await pools.leaseJob(db, stranger.active, true), null);
  const image = await dispatch(ws, job({ image: "node:22" }));
  assert.equal((await pools.leaseJob(db, holder.active, false))?.job_id, secret.job_id);
  assert.equal(await pools.leaseJob(db, holder.active, false), null);
  assert.equal((await pools.leaseJob(db, stranger.active, true))?.job_id, image.job_id);
});

test("an ephemeral runner gets one job and is revoked when it completes", async () => {
  const { db, workspace, pool, runner, dispatch, read, consume } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const box = await runner(ws, id, { ephemeral: true }), lasting = await runner(ws, id);
  const queued = await dispatch(ws, job());
  await dispatch(ws, job());
  assert.ok(await consume(box.active, (await pools.leaseJob(db, box.active, false))!));
  assert.equal(await pools.leaseJob(db, box.active, false), null);
  assert.ok(await completeCiRun(db, await read(queued.job_id), "success", 1, new Date(), "done"));
  assert.equal(await box.load(), null);
  const lease = (await pools.leaseJob(db, lasting.active, false))!;
  assert.ok(await consume(lasting.active, lease));
  assert.ok(await completeCiRun(db, await read(lease.job_id), "success", 1, new Date(), "done"));
  assert.ok(await lasting.load());
});

test("an ephemeral runner that never reports is revoked when its job times out", async () => {
  const { db, workspace, pool, runner, dispatch, read, consume } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const dead = await runner(ws, id, { ephemeral: true }), lasting = await runner(ws, id), waiting = await runner(ws, id, { ephemeral: true });
  const started = [await dispatch(ws, job()), await dispatch(ws, job())];
  for (const box of [dead, lasting]) assert.ok(await consume(box.active, (await pools.leaseJob(db, box.active, false))!));
  assert.equal(await expireCiRuns(db, ws.repo), 0);
  assert.ok(await dead.load());

  // A job that was only leased has not used its runner.
  const unclaimed = await dispatch(ws, job());
  assert.ok(await pools.leaseJob(db, waiting.active, false));
  await pg.query("UPDATE ci_runs SET started_at=now() - interval '1 day' WHERE repo_id=$1 AND status='running'", [ws.repo]);
  await pg.query("UPDATE ci_runs SET claim_deadline=now() - interval '1 second' WHERE job_id=$1", [unclaimed.job_id]);
  assert.equal(await expireCiRuns(db, ws.repo), 3);
  for (const run of started) assert.equal((await read(run.job_id)).conclusion, "timed_out");
  assert.equal((await read(unclaimed.job_id)).reason, "claim_expired");
  assert.equal(await dead.load(), null);
  assert.ok(await lasting.load());
  assert.ok(await waiting.load());
});

test("a refused claim closes the job, only for the lease holder", async () => {
  const { db, workspace, pool, runner, dispatch, read } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  const box = await runner(ws, id), other = await runner(ws, id);
  await dispatch(ws, job());
  const lease = (await pools.leaseJob(db, box.active, false))!;
  const refuse = async (holder: typeof box, leaseId: string) => pools.refusePoolRun(db, holder.active, leaseId, await read(lease.job_id));
  await refuse(box, randomUUID());
  await refuse(other, lease.lease_id);
  assert.equal((await read(lease.job_id)).status, "queued");
  await refuse(box, lease.lease_id);
  const { status, reason } = await read(lease.job_id);
  assert.deepEqual([status, reason], ["refused", "claim_refused"]);
});

test("any refused claim revokes the ephemeral runner that made it, and nothing else", async () => {
  const { db, workspace, pool, runner, dispatch, read, consume } = await database();
  const ws = await workspace();
  const { id } = await pool(ws);
  type Box = Awaited<ReturnType<typeof runner>>;
  const claim = async (box: Box, lease: { job_id: string; lease_id: string }) =>
    pools.claimLeasedRun(db, box.active, await read(lease.job_id), lease.lease_id, new Date(), async () => {
      if (!await consume(box.active, lease)) throw new CiClaimRefused();
      return "claimed";
    });
  const holder = await runner(ws, id, { ephemeral: true }), thief = await runner(ws, id, { ephemeral: true }), lasting = await runner(ws, id);
  await dispatch(ws, job());
  const lease = (await pools.leaseJob(db, holder.active, false))!;

  // Not the lease holder: only the caller goes. The holder keeps its lease and its job.
  await assert.rejects(claim(thief, lease), CiClaimRefused);
  await assert.rejects(claim(lasting, lease), CiClaimRefused);
  assert.equal(await thief.load(), null);
  assert.ok(await lasting.load());
  // An outage is not a refusal: the runner can try again.
  await assert.rejects(pools.claimLeasedRun(db, holder.active, await read(lease.job_id), lease.lease_id, new Date(), async () => { throw new Error("outage"); }), /outage/);
  assert.equal(await claim(holder, lease), "claimed");
  // A repeated claim is refused, and the job it started can still report.
  await assert.rejects(claim(holder, lease), CiClaimRefused);
  assert.equal(await holder.load(), null);
  assert.ok(await completeCiRun(db, await read(lease.job_id), "success", 1, new Date(), "done"));

  // The lease is valid when read, and the label goes before the job is consumed.
  const late = await runner(ws, id, { ephemeral: true });
  const queued = await dispatch(ws, job());
  const next = (await pools.leaseJob(db, late.active, false))!;
  await pools.updatePool(db, ws.id, id, { labels: ["linux"] });
  await assert.rejects(claim(late, next), CiClaimRefused);
  assert.equal(await late.load(), null);
  assert.equal((await read(queued.job_id)).status, "queued", "the job waits for another runner");
});

test("a database error while reading secrets keeps the job queued and its ephemeral runner active", async () => {
  const { db, workspace, pool, runner, dispatch, read } = await database();
  const ws = await workspace();
  const key = boxKey();
  const { id } = await pool(ws, "gpu", ["gpu"], key);
  const at = { workspaceId: ws.id, poolId: id, repoId: ws.repo, folder: "prod" };
  const sealed = sealSecret(key, "x");
  await pools.putPoolSecret(db, at, "DEPLOY_KEY", sealed, encryptionKeyId(key));
  const box = await runner(ws, id, { ephemeral: true, key });
  const fields = { runs_on: ["gpu"], secrets_from: "prod" };
  const queued = await dispatch(ws, job(fields));
  const lease = (await pools.leaseJob(db, box.active, false))!;
  const workflowText = JSON.stringify({ version: 1, jobs: { build: { on: ["push:main"], as: "agent-ci", run: ["true"], ...fields } } });
  // The wiring of claimPoolJob, which needs a server to import.
  let delivered = {};
  const claim = async (secrets: Queryable) => pools.claimLeasedRun(db, box.active, await read(queued.job_id), lease.lease_id, new Date(), (run) => claimVerifiedRun({
    loadMain: async () => ({ model, workflowText, workflowPath: ".gitfacet/ci.yaml", cloneUrl: "", upstreamRepo: "", machineId: "mch_ci" }),
    beforeConsume: async (_, allowlist) => { delivered = await pools.sealedPoolSecrets(secrets, at, allowlist); },
    closeRefused: (current) => pools.refusePoolRun(db, box.active, lease.lease_id, current),
    consume: (current, _, hash, jti, now) => pools.consumePoolRun(db, box.active, lease.lease_id, current, hash, jti, now),
    mintJwt: async () => ({ token: "jwt" }), mintIdToken: () => "identity",
  }, run, null, new Date()));
  const down = { query: async () => { throw new Error("connection lost"); } } as unknown as Queryable;
  await assert.rejects(claim(down), /connection lost/);
  assert.equal((await read(queued.job_id)).status, "queued");
  assert.ok(await box.load());
  // The same lease works once the database is back.
  assert.equal((await claim(db)).token, "jwt");
  assert.deepEqual(delivered, { DEPLOY_KEY: { key_id: encryptionKeyId(key), ciphertext_b64: sealed } });
  assert.equal((await read(queued.job_id)).status, "running");
});

test("only ciphertext for the current key is stored and delivered", async () => {
  const { db, workspace, pool } = await database();
  const ws = await workspace(), other = await workspace();
  const key = boxKey(), next = boxKey();
  const { id } = await pool(ws, "gpu", ["gpu"], key);
  const at = { workspaceId: ws.id, poolId: id, repoId: ws.repo, folder: "prod" };
  const sealed = sealSecret(key, "hunter2-plaintext");
  assert.ok(await pools.putPoolSecret(db, at, "DEPLOY_KEY", sealed, encryptionKeyId(key)));
  assert.ok(await pools.putPoolSecret(db, at, "OLD", sealed, encryptionKeyId(key)));
  assert.equal(await pools.putPoolSecret(db, at, "DEPLOY_KEY", sealed, encryptionKeyId(next)), false);
  assert.ok(!JSON.stringify((await pg.query("SELECT * FROM ci_pool_secrets")).rows).includes("hunter2"));
  assert.deepEqual(await pools.sealedPoolSecrets(db, at, ["DEPLOY_KEY"]), { DEPLOY_KEY: { key_id: encryptionKeyId(key), ciphertext_b64: sealed } });
  assert.deepEqual(await pools.sealedPoolSecrets(db, { ...at, workspaceId: other.id }, ["DEPLOY_KEY"]), {});
  assert.deepEqual(await pools.sealedPoolSecrets(db, { ...at, folder: "" }, ["DEPLOY_KEY"]), {});
  // A deposit whose declaration is not on main yet is left alone.
  assert.equal(await pools.purgeUndeclaredPoolSecrets(db, ws.id, ws.repo, model), 0);
  await pg.query("UPDATE ci_pool_secrets SET updated_at = now() - interval '61 minutes'");
  // A malformed file reads as if it declared nothing.
  const broken = await buildModel([{ path: "prod/.permissions", type: "file" }], async () => files["prod/.permissions"] + "grants: [\n");
  assert.equal(await pools.purgeUndeclaredPoolSecrets(db, ws.id, ws.repo, broken), 0);
  assert.equal(await pools.purgeUndeclaredPoolSecrets(db, ws.id, ws.repo, model), 1);
  assert.deepEqual(await pools.listPoolSecrets(db, at), ["DEPLOY_KEY"]);
  assert.equal(await pools.updatePool(db, other.id, id, { labels: ["stolen"] }), null);
  await pools.updatePool(db, ws.id, id, { encryption_public_key_b64: next });
  assert.equal((await pg.query("SELECT 1 FROM ci_pool_secrets WHERE pool_id=$1", [id])).rows.length, 0);
});

test("a folder's secrets go to the one runner that reads them", async () => {
  const { db, workspace, pool } = await database();
  const ws = await workspace(), other = await workspace();
  const fly: RunnerTarget = { provider: "fly", org: "ci", installationId: 0, repoName: "app" };
  const managed = async () => fly;
  const none = async (): Promise<RunnerTarget> => { throw new CiRunnerNotConfiguredError(); };
  const gpu = await pool(ws, "gpu", ["gpu"], boxKey());
  const target = (jobs: CiJob[], fallback = managed, id?: string) => pools.secretTarget(db, ws.id, jobs, fallback, id);
  assert.deepEqual(await target([job()]), poolTarget(gpu.id));
  assert.equal(await target([job({ runs_on: "managed:small" })]), fly);
  assert.equal(await target([]), fly);
  assert.deepEqual(await target([], none), poolTarget(gpu.id));
  assert.deepEqual(await target([], managed, gpu.id), poolTarget(gpu.id));
  await assert.rejects(target([job(), job({ runs_on: "managed:small" })]), /own secrets folder/);
  await assert.rejects(target([job({ runs_on: "arm64" })]), CiRunnerNotConfiguredError);
  await assert.rejects(target([], managed, (await pool(other)).id), CiRunnerNotConfiguredError);
  await pool(ws, "keyless", ["arm64"]);
  await assert.rejects(target([job({ runs_on: "arm64" })]), /no encryption key/);
});

test("disabling a pool stops its runners, tokens, secrets and waiting jobs", async () => {
  const { db, workspace, pool, runner, dispatch, read } = await database();
  const ws = await workspace(), other = await workspace();
  const key = boxKey();
  const { id } = await pool(ws, "gpu", ["gpu"], key);
  const box = await runner(ws, id);
  const queued = await dispatch(ws, job());
  await pools.mintRegistrationToken(db, ws.id, id, false, "user_alice");
  await pools.putPoolSecret(db, { workspaceId: ws.id, poolId: id, repoId: ws.repo, folder: "prod" }, "DEPLOY_KEY", sealSecret(key, "x"), encryptionKeyId(key));
  assert.equal(await pools.disablePool(db, other.id, id), false);
  assert.ok(await pools.disablePool(db, ws.id, id));
  assert.equal(await box.load(), null);
  assert.equal((await read(queued.job_id)).status, "cancelled");
  assert.equal((await pg.query("SELECT 1 FROM ci_pool_secrets WHERE pool_id=$1 UNION ALL SELECT 1 FROM ci_runner_registration_tokens WHERE pool_id=$1 AND used_at IS NULL", [id])).rows.length, 0);
  assert.deepEqual(await pools.listPools(db, ws.id), []);
  assert.ok(await pool(ws), "the name is free again");
});

test("only a workspace admin, from the app's origin, manages the pools of their own workspace", async () => {
  const { db, workspace, pool, runner } = await database();
  const ws = await workspace(), other = await workspace();
  const foreign = await pool(other), foreignRunner = await runner(other, foreign.id);
  const origin = "https://app.example.test";
  // The content of each event is tested on the real routes, in runner-routes.test.ts.
  const audited: string[] = [];
  const deps = (role = "org:admin", change: Partial<PoolSettingsDeps> = {}): PoolSettingsDeps => ({
    session: { userId: "user_alice", orgId: "org_1", orgRole: role }, appUrl: origin, requireOidcKey() {},
    audit: async (event) => { audited.push(event.action); },
    store: async () => ({
      list: () => pools.listPools(db, ws.id), get: (p) => pools.getPool(db, ws.id, p), runners: (p) => pools.listRunners(db, ws.id, p),
      async create(input, user) {
        const created = await pools.createPool(db, ws.id, input, user);
        return created && { pool: created, token: (await pools.mintRegistrationToken(db, ws.id, created.id, false, user))! };
      },
      update: (p, patch) => pools.updatePool(db, ws.id, p, patch), disable: (p) => pools.disablePool(db, ws.id, p),
      mintToken: (p, only, user) => pools.mintRegistrationToken(db, ws.id, p, only, user), revoke: (p, r) => pools.revokeRunner(db, ws.id, p, r),
    }),
    ...change,
  });
  const call = (method: string, route = {}, body?: unknown, d = deps(), from: string | null = origin) =>
    runnerPoolSettings(new Request(`${origin}/api/org/workspace/runner-pools`, {
      method, headers: { ...(from ? { origin: from } : {}), "content-type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body),
    }), d, route);
  const input = { name: "gpu", labels: ["gpu"] };
  assert.equal((await call("GET", {}, undefined, deps("org:member"))).status, 403);
  assert.equal((await call("POST", {}, input, deps("org:member"))).status, 403);
  assert.equal((await call("POST", {}, input, deps(), "https://evil.example.test")).status, 403);
  assert.equal((await call("POST", {}, input, deps(), null)).status, 403);
  assert.deepEqual((await call("POST", {}, input, deps("org:admin", { requireOidcKey() { throw new Error("missing"); } }))).body, { error: "ci_job_oidc_not_configured" });
  const created = await call("POST", {}, input);
  assert.equal(created.status, 201);
  const { pool: made, registration_token } = created.body as { pool: { id: string }; registration_token: string };
  assert.match(registration_token, /^gfrt_/);
  assert.equal((await call("POST", {}, input)).status, 409);
  const listed = await call("GET");
  assert.deepEqual((listed.body as { pools: { id: string }[] }).pools.map((p) => p.id), [made.id]);
  assert.ok(!JSON.stringify(listed.body).includes(registration_token), "the token is shown once");
  assert.equal((await call("POST", { poolId: made.id, tokens: true }, { ephemeral_only: true })).status, 201);
  for (const [method, route, body] of [
    ["GET", { poolId: foreign.id }], ["PATCH", { poolId: foreign.id }, { labels: ["x"] }], ["DELETE", { poolId: foreign.id }],
    ["POST", { poolId: foreign.id, tokens: true }, {}], ["DELETE", { poolId: foreign.id, runnerId: foreignRunner.id }],
    ["DELETE", { poolId: made.id, runnerId: foreignRunner.id }], ["GET", { poolId: "../x" }],
  ] as const) assert.equal((await call(method, route, body)).status, 404, `${method} ${JSON.stringify(route)}`);
  assert.ok(await foreignRunner.load());
  assert.equal((await call("DELETE", { poolId: made.id })).status, 200);
  assert.deepEqual(audited, ["runner_pool.created", "runner_pool.registration_token_issued", "runner_pool.registration_token_issued", "runner_pool.disabled"]);
});
