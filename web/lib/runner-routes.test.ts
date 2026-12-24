// The real route handlers of the runner protocol and of the pool settings, on a real database.
// Only the session, the GitHub token and the network are replaced.
import assert from "node:assert/strict";
import { generateKeyPairSync, randomBytes, randomUUID, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test, { after, before, beforeEach } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { authorizeDispatch, type CiRun } from "./ci-dispatch.ts";
import { poolTarget, resolveRunnerTarget } from "./ci-provider.ts";
import { canonicalRunnerRequest } from "./ci-runner-pools.ts";
import { parseCiWorkflow } from "./ci-workflow.ts";
import { ForbiddenError, UnavailableError } from "./errors.ts";
import { buildModel } from "./model.ts";
import { bindFlyMachine, insertCiRun } from "./server/ci-lifecycle.ts";
import * as pools from "./server/ci-runner-pools.ts";
import type { Queryable } from "./server/db.ts";

const ORIGIN = "https://app.example.test";
const WORKFLOW = "version: 1\njobs:\n  build:\n    on: [push:main]\n    as: agent-ci\n    runs_on: RUNS_ON\n    run: [make]\n";
const FILES = {
  ".permissions": "version: 2\ngrants:\n  alice: admin\n  agent-ci: read\n",
  ".org/identities.yaml": "version: 3\nidentities:\n  alice: { type: user, sub: user_alice }\n  agent-ci: { type: service, sub: MACHINE }\n",
};

const pg = new PGlite();
type World = {
  db: Queryable; ws: string; repo: string; machine: string; enabled: boolean; sha: string; files: Record<string, string>;
  /** Fails the queries that contain this text. */
  dbDown: string | null;
  token: () => string;
  /** Replaces GitHub's answer for the URLs that contain `on`. */
  github: { on: string; answer: () => Response } | null;
  session: { userId: string; orgId: string; orgRole: string } | null;
};
const world = {
  db: {
    async query(sql: string, values: unknown[] = []) {
      if (world.dbDown && sql.includes(world.dbDown)) throw Object.assign(new Error("timeout exceeded when trying to connect"), { code: "ETIMEDOUT" });
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
  },
} as unknown as World;
(globalThis as { runnerWorld?: World }).runnerWorld = world;

const stubs: Record<string, string> = {
  db: `const { db } = world; export const query = (...args) => db.query(...args); export const getPool = () => db;
    export const withTransaction = async (fn) => {
      await db.query("BEGIN");
      try { const out = await fn(db); await db.query("COMMIT"); return out; } catch (error) { await db.query("ROLLBACK"); throw error; }
    };
    export const pgPool = { query, withTransaction };`,
  store: `export const store = {
    getWorkspaceByOrg: async (org) => (await world.db.query("SELECT id FROM workspaces WHERE org_id=$1", [org])).rows[0] ?? null,
    getRepo: async (id) => {
      const { rows: [row] } = await world.db.query("SELECT id, workspace_id FROM workspace_repos WHERE id=$1 AND true", [id]);
      return row && { id, workspaceId: row.workspace_id, enabled: world.enabled, storageProvider: "byo_github", githubRepo: "Acme/Brain", defaultBranch: "main" };
    } };`,
  "github-token": "export const readTokenForRepo = async () => world.token();",
  session: `export const currentSession = async () => world.session; export const currentIdentity = async () => null; export const mintIdentityToken = async () => "";
    export const machineClient = () => ({ mintJwt: async () => ({ token: "git-token" }) });`,
  auth: `export const appUrl = () => "${ORIGIN}";`,
};
const moduleOf = (source: string) => ({ shortCircuit: true, url: `data:text/javascript,${encodeURIComponent(`const world = globalThis.runnerWorld; ${source}`)}` });
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "server-only") return moduleOf("");
    if (specifier === "next/server") return next("next/server.js", context);
    const url = specifier.startsWith("@/") ? new URL(`../${specifier.slice(2)}`, import.meta.url)
      : /^\.\.?\//.test(specifier) && context.parentURL?.startsWith("file:") ? new URL(specifier, context.parentURL) : null;
    if (!url || url.pathname.includes("/node_modules/")) return next(specifier, context);
    const stub = stubs[/\/lib\/server\/([a-z-]+)(?:\.ts)?$/.exec(url.pathname)?.[1] ?? ""];
    return stub ? moduleOf(stub) : next(url.pathname.endsWith(".ts") ? url.href : `${url.href}.ts`, context);
  },
});

const env = { NODE_ENV: "test", BETTER_AUTH_SECRET: "server-secret", APP_URL: ORIGIN, FLY_CI_MODE: "mock", GITFACET_TRUST_RAILWAY_PROXY: "1" };
const saved = { env: { ...process.env }, fetch: globalThis.fetch };
const fly = generateKeyPairSync("rsa", { modulusLength: 2048 });
type Handler = (req: Request, context: { params: Promise<never> }) => Promise<Response>;
const routes = {} as Record<"poolClaim" | "managedClaim" | "register", (req: Request) => Promise<Response>> & Record<"pools" | "pool" | "tokens" | "runner", Record<string, Handler>>;

before(async () => {
  Object.assign(process.env, env);
  await pg.exec(`CREATE TABLE workspaces(id uuid PRIMARY KEY, org_id text, slug text);
    CREATE TABLE workspace_repos(id uuid PRIMARY KEY, workspace_id uuid, storage_provider text, storage_org text, storage_repo_name text, repo_slug text, github_repo text, UNIQUE(id,workspace_id));
    CREATE TABLE workspace_service_accounts(machine_id text PRIMARY KEY, workspace_id uuid, repo_id uuid)`);
  for (const name of ["0010_web_rate_limits", "0011_pull_requests", "0012_ci_runner_settings", "0013_ci_runs", "0015_ci_fly_machines", "0018_ci_runner_pools", "0020_webhooks_and_audit_log"]) {
    await pg.exec(readFileSync(new URL(`../db/migrations/${name}.sql`, import.meta.url), "utf8"));
  }
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url === "https://oidc.fly.io/mock-ci/.well-known/jwks.json") return Response.json({ keys: [{ ...fly.publicKey.export({ format: "jwk" }), kid: "fly", alg: "RS256" }] });
    if (world.github && url.includes(world.github.on)) return world.github.answer();
    if (url.endsWith("/commits/main")) return new Response(world.sha);
    if (url.includes("/git/trees/")) return Response.json({ truncated: false, tree: Object.keys(world.files).map((path) => ({ path, type: "blob" })) });
    const text = world.files[decodeURIComponent(/\/contents\/([^?]+)/.exec(url)?.[1] ?? "")];
    return text === undefined ? new Response("", { status: 404 }) : new Response(text);
  };
  const orgPools = "../app/api/org/workspace/runner-pools";
  const load = async (path: string) => await import(new URL(`${path}/route.ts`, import.meta.url).href) as Record<string, never>;
  routes.poolClaim = (await load("../app/api/v1/runner/claim")).POST;
  routes.managedClaim = (await load("../app/api/internal/ci/claim")).POST;
  routes.register = (await load("../app/api/v1/runner/register")).POST;
  routes.pools = await load(orgPools);
  routes.pool = await load(`${orgPools}/[poolId]`);
  routes.tokens = await load(`${orgPools}/[poolId]/tokens`);
  routes.runner = await load(`${orgPools}/[poolId]/runners/[runnerId]`);
});
after(async () => {
  hooks.deregister();
  globalThis.fetch = saved.fetch;
  for (const key of Object.keys(env)) if (saved.env[key] === undefined) delete process.env[key]; else process.env[key] = saved.env[key];
  await pg.close();
});
/** Every test and every case gets its own workspace, repository and commit: models are cached by commit. */
async function reset(runsOn: string) {
  const ws = randomUUID(), repo = randomUUID(), machine = `mch_${randomBytes(6).toString("hex")}`;
  Object.assign(world, {
    ws, repo, machine, enabled: true, sha: randomBytes(20).toString("hex"), dbDown: null, token: () => "read-token", github: null,
    session: { userId: "user_alice", orgId: `org_${ws}`, orgRole: "org:admin" },
    files: { ...FILES, ".org/identities.yaml": FILES[".org/identities.yaml"].replace("MACHINE", machine), ".gitfacet/ci.yaml": WORKFLOW.replace("RUNS_ON", runsOn) },
  });
  await pg.query("INSERT INTO workspaces(id,org_id,slug) VALUES($1,$2,'acme')", [ws, `org_${ws}`]);
  await pg.query("INSERT INTO workspace_repos VALUES($1,$2,'byo_github',NULL,NULL,NULL,'Acme/Brain')", [repo, ws]);
  await pg.query("INSERT INTO workspace_service_accounts VALUES($1,$2,$3)", [machine, ws, repo]);
}
beforeEach(() => reset("gpu"));

const rawKey = (type: "ed25519" | "x25519") => {
  const { publicKey, privateKey } = type === "ed25519" ? generateKeyPairSync("ed25519") : generateKeyPairSync("x25519");
  return { privateKey, public: publicKey.export({ format: "der", type: "spki" }).subarray(-32).toString("base64") };
};
async function dispatch(runner: ReturnType<typeof poolTarget>): Promise<CiRun> {
  const spec = parseCiWorkflow(".gitfacet/ci.yaml", world.files[".gitfacet/ci.yaml"], "").jobs.build;
  const { run } = authorizeDispatch({
    model: await buildModel(Object.keys(world.files).map((path) => ({ path, type: "file" })), async (path) => world.files[path]),
    job: { ...spec, id: "build" }, workflowDir: "", workspaceId: world.ws, repoId: world.repo, ref: "main", headSha: "c".repeat(40),
    triggerEvent: "push:main", triggerIdentity: "alice", runner,
  });
  await insertCiRun(world.db, run);
  await pools.recordPoolRequest(world.db, run, runner, spec);
  return run;
}
const runState = async (id: string) => (await pg.query<CiRun>("SELECT status, reason FROM ci_runs WHERE job_id=$1", [id])).rows[0];

/** A queued job, and the runner that would execute it. */
type Claimant = { jobId: string; claim(): Promise<Response>; /** Undefined for a machine without a runner record. */ active?(): Promise<boolean> };
async function ephemeralRunner(): Promise<Claimant> {
  await reset("gpu");
  const pool = (await pools.createPool(world.db, world.ws, { name: "gpu", labels: ["gpu"] }, "user_alice"))!;
  const { registration_token } = (await pools.mintRegistrationToken(world.db, world.ws, pool.id, true, "user_alice"))!;
  const key = rawKey("ed25519");
  const { runner_id } = (await pools.registerRunner(world.db, { registration_token, name: "box", ephemeral: true, signing_public_key_b64: key.public }))!;
  await dispatch(poolTarget(pool.id));
  const active = async () => pools.loadActiveRunner(world.db, runner_id);
  const { job_id, lease_id } = (await pools.leaseJob(world.db, (await active())!, false))!;
  return {
    jobId: job_id, active: async () => await active() !== null,
    claim() {
      const path = "/api/v1/runner/claim", body = JSON.stringify({ job_id, lease_id });
      const timestamp = String(Math.floor(Date.now() / 1000)), nonce = randomBytes(16).toString("hex");
      const signature = sign(null, Buffer.from(canonicalRunnerRequest("POST", path, timestamp, nonce, Buffer.from(body))), key.privateKey).toString("base64");
      return routes.poolClaim(new Request(ORIGIN + path, { method: "POST", body, headers: {
        "X-GitFacet-Runner-Id": runner_id, "X-GitFacet-Timestamp": timestamp, "X-GitFacet-Nonce": nonce, "X-GitFacet-Signature": `ed25519=${signature}`,
      } }));
    },
  };
}
async function managedMachine(): Promise<Claimant> {
  await reset("managed:small");
  const target = resolveRunnerTarget(world.ws, world.repo, "", { org: null, installation_id: null });
  const run = await dispatch(target);
  await bindFlyMachine(world.db, run, "machine1");
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const signed = `${part({ alg: "RS256", kid: "fly" })}.${part({
    iss: "https://oidc.fly.io/mock-ci", aud: "gitfacet-ci", exp: Math.floor(Date.now() / 1000) + 300, app_name: target.repoName, machine_id: "machine1",
  })}`;
  const oidc_token = `${signed}.${sign("sha256", Buffer.from(signed), fly.privateKey).toString("base64url")}`;
  return { jobId: run.job_id, claim: () => routes.managedClaim(new Request(`${ORIGIN}/api/internal/ci/claim`, { method: "POST", body: JSON.stringify({ job_id: run.job_id, oidc_token }) })) };
}
const claimants = { "a pool's ephemeral runner": ephemeralRunner, "a managed machine": managedMachine };

const github = (on: string, answer: () => Response) => () => { world.github = { on, answer }; };
const status = (code: number) => () => new Response("", { status: code });
const throws = (error: Error) => () => { throw error; };

for (const [who, prepare] of Object.entries(claimants)) {
  test(`an outage keeps the job of ${who} queued, and the same claim works afterwards`, async (t) => {
    const logged = t.mock.method(console, "error", () => undefined);
    const outages: Record<string, () => void> = {
      "database, repository row": () => { world.dbDown = "SELECT w.org_id, w.slug"; },
      "database, repository access": () => { world.dbDown = "SELECT id, workspace_id FROM workspace_repos"; },
      "database, service account": () => { world.dbDown = "FROM workspace_service_accounts"; },
      "installation token": () => { world.token = throws(new UnavailableError("github")); },
      "GitHub unreachable": github("/commits/", throws(new TypeError("fetch failed"))),
      "GitHub 502 on the branch": github("/commits/", status(502)),
      "GitHub 500 on the tree": github("/git/trees/", status(500)),
      "GitHub 503 on .permissions": github("/contents/.permissions", status(503)),
      "GitHub 504 on the workflow": github("/contents/.gitfacet/ci.yaml", status(504)),
      "GitHub rate limits": github("/contents/", status(429)),
      "GitHub secondary rate limit": github("/commits/", status(403)),
      ...(who === "a managed machine" ? {} : { "database, authentication": () => { world.dbDown = "FROM ci_runners r JOIN ci_runner_pools"; } }),
    };
    for (const [name, fail] of Object.entries(outages)) {
      const { jobId, claim, active } = await prepare();
      const healthy = { dbDown: world.dbDown, token: world.token, github: world.github };
      fail();
      const refused = await claim();
      Object.assign(world, healthy);
      assert.deepEqual([refused.status, await refused.json(), refused.headers.get("cache-control")], [503, { error: "ci_claim_unavailable" }, "no-store"], name);
      assert.deepEqual(await runState(jobId), { status: "queued", reason: null }, name);
      if (active) assert.ok(await active(), `${name}: the runner is not revoked`);
      const claimed = await claim();
      assert.equal(claimed.status, 200, name);
      assert.equal((await claimed.json()).clone_url, "https://git.gitfacet.com/acme/gh/Acme/Brain.git");
      assert.equal((await runState(jobId)).status, "running", name);
    }
    assert.ok(logged.mock.callCount() >= Object.keys(outages).length, "every outage is logged");
  });

  test(`a claim that main no longer allows closes the job of ${who}`, async () => {
    const change = (path: string, edit: (text: string) => string) => () => { world.files[path] = edit(world.files[path]); };
    const refusals: Record<string, () => unknown> = {
      "repository disabled": () => { world.enabled = false; },
      "installation removed": () => { world.token = throws(new ForbiddenError()); },
      "branch or repository gone": github("/commits/", status(404)),
      "empty repository": github("/commits/", status(409)),
      "branch without a commit": github("/commits/", status(422)),
      "tree too large to read": github("/git/trees/", () => Response.json({ truncated: true, tree: [] })),
      "workflow deleted": () => { delete world.files[".gitfacet/ci.yaml"]; },
      "workflow changed": change(".gitfacet/ci.yaml", (text) => text.replace("make", "curl evil.test")),
      // Its grants still parse, and allow the job.
      "invalid .permissions": change(".permissions", (text) => `${text}symlinks: sometimes\n`),
      "unreadable identities": change(".org/identities.yaml", (text) => `${text}  bob: *missing\n`),
      "service account left the directory": change(".org/identities.yaml", (text) => text.replace("agent-ci", "agent-other")),
      "service account deleted": () => pg.query("DELETE FROM workspace_service_accounts WHERE machine_id=$1", [world.machine]),
      ...(who === "a managed machine" ? {
        "runners now on GitHub, not configured": () => pg.query("UPDATE workspaces SET ci_runner_org='acme-ci', ci_runner_installation_id=1 WHERE id=$1", [world.ws]),
      } : {}),
    };
    for (const [name, apply] of Object.entries(refusals)) {
      const { jobId, claim, active } = await prepare();
      await apply();
      const refused = await claim();
      assert.deepEqual([refused.status, await refused.json(), refused.headers.get("cache-control")], [403, { error: "claim_refused" }, "no-store"], name);
      assert.deepEqual(await runState(jobId), { status: "refused", reason: "claim_refused" }, name);
      if (active) assert.equal(await active(), false, `${name}: the ephemeral runner is revoked`);
    }
  });
}

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

type Line = { actor_id: string; actor_type: string; action: string; resource_type: string; resource_id: string; metadata: Record<string, unknown>; ip_hash: string | null };
const lines = async () => (await pg.query<Line>(
  "SELECT actor_id, actor_type, action, resource_type, resource_id, metadata, ip_hash FROM workspace_audit_events WHERE workspace_id=$1 ORDER BY created_at, id", [world.ws])).rows;
const send = async (handler: Handler, method: string, params: Record<string, string> = {}, body?: unknown) => {
  const res = await handler(new Request(`${ORIGIN}/x`, {
    method, headers: { origin: ORIGIN, "content-type": "application/json", "x-real-ip": "203.0.113.7" }, body: body === undefined ? undefined : JSON.stringify(body),
  }), { params: Promise.resolve(params) as Promise<never> });
  return { status: res.status, body: await res.json() };
};

test("every change to a pool, a token or a runner is audited, without any token or key", async () => {
  const signing = rawKey("ed25519").public, first = rawKey("x25519").public, second = rawKey("x25519").public;
  const created = await send(routes.pools.POST, "POST", {}, { name: "gpu", labels: ["gpu"] });
  assert.equal(created.status, 201);
  const poolId = created.body.pool.id as string, tokens = [created.body.registration_token as string];
  const issued = await send(routes.tokens.POST, "POST", { poolId }, { ephemeral_only: true });
  tokens.push(issued.body.registration_token);
  const registered = await send(routes.register as Handler, "POST", {}, {
    registration_token: tokens[0], name: "box 1", ephemeral: false, labels: ["gpu"], signing_public_key_b64: signing, encryption_public_key_b64: first,
  });
  const runnerId = registered.body.runner_id as string;
  assert.deepEqual([registered.status, Object.keys(registered.body).sort()], [200, ["poll_interval_ms", "pool_id", "runner_id", "workspace_id"]]);
  assert.equal((await send(routes.pool.PATCH, "PATCH", { poolId }, { labels: ["gpu", "linux"] })).status, 200);
  assert.equal((await send(routes.pool.PATCH, "PATCH", { poolId }, { encryption_public_key_b64: second })).status, 200);
  assert.equal((await send(routes.runner.DELETE, "DELETE", { poolId, runnerId })).status, 200);
  assert.equal((await send(routes.pool.DELETE, "DELETE", { poolId })).status, 200);

  const recorded = await lines();
  const user = ["user_alice", "user"], onPool = ["runner_pool", poolId], onRunner = ["runner", runnerId];
  assert.deepEqual(recorded.map((e) => [e.action, e.actor_id, e.actor_type, e.resource_type, e.resource_id, e.metadata]), [
    ["runner_pool.created", ...user, ...onPool, { name: "gpu", labels: ["gpu"], encryption_configured: false }],
    ["runner_pool.registration_token_issued", ...user, ...onPool, { ephemeral_only: false, expires_at: created.body.expires_at }],
    ["runner_pool.registration_token_issued", ...user, ...onPool, { ephemeral_only: true, expires_at: issued.body.expires_at }],
    ["runner.registered", runnerId, "service", ...onRunner, { pool_id: poolId, name: "box 1", ephemeral: false, labels: ["gpu"], set_pool_encryption: true }],
    ["runner_pool.updated", ...user, ...onPool, { name: "gpu", labels: ["gpu", "linux"] }],
    ["runner_pool.encryption_key_changed", ...user, ...onPool, { name: "gpu" }],
    ["runner.revoked", ...user, ...onRunner, { pool_id: poolId }],
    ["runner_pool.disabled", ...user, ...onPool, {}],
  ]);
  assert.equal(new Set(recorded.map((e) => e.ip_hash)).size, 1);
  assert.match(recorded[0].ip_hash ?? "", /^[0-9a-f]{64}$/);
  const stored = JSON.stringify(recorded);
  const hashes = (await pg.query<{ token_hash: string }>("SELECT token_hash FROM ci_runner_registration_tokens WHERE pool_id=$1", [poolId])).rows.map((row) => row.token_hash);
  assert.ok(hashes.length > 0);
  for (const secret of [...tokens, ...hashes, signing, first, second, "gfrt_", "203.0.113.7"]) assert.ok(!stored.includes(secret), "no token, key or address in the log");
});

test("nothing is audited for a refused change, and a lost audit line does not fail the change", async (t) => {
  const { id: poolId } = (await pools.createPool(world.db, world.ws, { name: "gpu", labels: ["gpu"] }, "user_alice"))!;
  const missing = randomUUID();
  const registration = { registration_token: "gfrt_unknown", name: "box", ephemeral: false, signing_public_key_b64: rawKey("ed25519").public };
  assert.equal((await send(routes.pools.POST, "POST", {}, { name: "gpu", labels: ["gpu"] })).status, 409);
  assert.equal((await send(routes.pool.PATCH, "PATCH", { poolId: missing }, { labels: ["x"] })).status, 404);
  assert.equal((await send(routes.pool.DELETE, "DELETE", { poolId: missing })).status, 404);
  assert.equal((await send(routes.tokens.POST, "POST", { poolId: missing }, {})).status, 404);
  assert.equal((await send(routes.runner.DELETE, "DELETE", { poolId, runnerId: missing })).status, 404);
  assert.equal((await send(routes.register as Handler, "POST", {}, registration)).status, 403);
  world.session!.orgRole = "org:member";
  assert.equal((await send(routes.pool.DELETE, "DELETE", { poolId })).status, 403);
  assert.deepEqual(await lines(), []);

  world.session!.orgRole = "org:admin";
  const logged = t.mock.method(console, "error", () => undefined);
  world.dbDown = "INSERT INTO workspace_audit_events";
  const issued = await send(routes.tokens.POST, "POST", { poolId }, {});
  assert.equal(issued.status, 201);
  assert.equal((await send(routes.register as Handler, "POST", {}, { ...registration, registration_token: issued.body.registration_token })).status, 200);
  assert.equal((await pools.listRunners(world.db, world.ws, poolId)).length, 1, "the registration is committed");
  assert.equal(logged.mock.callCount(), 2);
  assert.ok(!JSON.stringify(logged.mock.calls.map((call) => call.arguments)).includes(issued.body.registration_token));
});
