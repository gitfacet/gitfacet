// /api/v1/workspaces/<slug>/runner-pools: the real handlers, sign-in and database (testing/api-v1.ts).
import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID } from "node:crypto";
import test from "node:test";
import { addMember, addUser, addWorkspace, api, ORIGIN, pg, rows, sessionCookie, tokenFor, unique } from "./testing/api-v1.ts";

const ID = randomUUID();
const everyRoute = (slug: string, poolId = ID, runnerId = ID): [method: string, path: string, body?: unknown][] => [
  ["GET", `/workspaces/${slug}/runner-pools`],
  ["POST", `/workspaces/${slug}/runner-pools`, { name: "sneaky", labels: ["x"] }],
  ["GET", `/workspaces/${slug}/runner-pools/${poolId}`],
  ["PATCH", `/workspaces/${slug}/runner-pools/${poolId}`, { labels: ["x"] }],
  ["DELETE", `/workspaces/${slug}/runner-pools/${poolId}`],
  ["POST", `/workspaces/${slug}/runner-pools/${poolId}/tokens`, {}],
  ["DELETE", `/workspaces/${slug}/runner-pools/${poolId}/runners/${runnerId}`],
];
const rawKey = (type: "ed25519" | "x25519") => {
  const { publicKey } = type === "ed25519" ? generateKeyPairSync("ed25519") : generateKeyPairSync("x25519");
  return publicKey.export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
};

/** A workspace, the token of one of its admins, and calls made with it. */
async function administered(slug = unique("pools")) {
  const org = await addWorkspace(slug);
  const boss = await addUser(unique("boss"));
  await addMember(boss.id, org, "admin");
  const token = await tokenFor(boss.id);
  const call = (method: string, path = "", body?: unknown, headers?: Record<string, string>) =>
    api(method, `/workspaces/${slug}/runner-pools${path}`, { token, body, headers });
  return { slug, org, boss, token, call };
}
const register = (registration_token: string, fields: Record<string, unknown> = {}) =>
  api("POST", "/runner/register", { body: { registration_token, name: "box", ephemeral: false, signing_public_key_b64: rawKey("ed25519"), ...fields } });

type Line = { actor_id: string; action: string; resource_type: string; resource_id: string; metadata: Record<string, unknown>; ip_hash: string | null };
const audited = (org: string) => rows<Line>(
  `SELECT e.actor_id, e.action, e.resource_type, e.resource_id, e.metadata, e.ip_hash
   FROM workspace_audit_events e JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1 ORDER BY e.created_at, e.id`, [org]);

test("a session cookie alone is refused, even an admin's from the app's origin", async () => {
  const { slug, org, boss } = await administered();
  const cookie = await sessionCookie(boss.email);
  for (const [method, path, body] of everyRoute(slug)) {
    const res = await api(method, path, { headers: { cookie, origin: ORIGIN }, body });
    assert.deepEqual([res.status, res.body], [401, { error: "unauthorized" }], `${method} ${path}`);
    assert.equal(res.headers.get("cache-control"), "no-store");
    assert.equal(res.headers.get("vary"), "Authorization");
  }
  assert.deepEqual(await audited(org), []);
});

test("an onboarding token is refused, even an admin's", async () => {
  const { slug, boss } = await administered();
  const token = await tokenFor(boss.id, "onboarding");
  for (const [method, path, body] of everyRoute(slug)) {
    const res = await api(method, path, { token, body });
    assert.deepEqual([res.status, res.body.error], [403, "insufficient_scope"], `${method} ${path}`);
  }
});

test("someone outside the workspace gets 404, and a member who is no admin 403", async () => {
  const { slug, org, call } = await administered();
  const created = await call("POST", "", { name: "gpu", labels: ["gpu"] });
  const poolId = created.body.pool.id;
  const runnerId = (await register(created.body.registration_token)).body.runner_id;
  const before = await audited(org);

  // An admin elsewhere, to show that the role is read in the workspace of the address.
  const outsider = await administered();
  const member = await addUser(unique("member"));
  await addMember(member.id, org, "member");
  const memberToken = await tokenFor(member.id);
  for (const [i, [method, path, body]] of everyRoute(slug, poolId, runnerId).entries()) {
    const refused = await api(method, path, { token: outsider.token, body });
    const missing = await api(method, everyRoute("no-such-workspace", poolId, runnerId)[i][1], { token: outsider.token, body });
    assert.deepEqual([refused.status, refused.body], [404, { error: "not_found" }], `${method} ${path}`);
    assert.deepEqual([missing.status, missing.body], [refused.status, refused.body], "the same answer as for a workspace that does not exist");
    const denied = await api(method, path, { token: memberToken, body });
    assert.deepEqual([denied.status, denied.body], [403, { error: "not_admin" }], `${method} ${path}`);
  }

  // Through a workspace they do administer, a pool or a runner of another one does not exist either.
  const own = (await outsider.call("POST", "", { name: "gpu", labels: ["gpu"] })).body.pool.id;
  for (const [method, path, body] of [...everyRoute(outsider.slug, poolId, runnerId).slice(2), ...everyRoute(outsider.slug, own, runnerId).slice(-1), ...everyRoute(outsider.slug, "nope").slice(2)]) {
    assert.equal((await api(method, path, { token: outsider.token, body })).status, 404, `${method} ${path}`);
  }
  assert.deepEqual((await outsider.call("GET")).body.pools.map((p: { id: string }) => p.id), [own]);

  const { pool } = (await call("GET", `/${poolId}`)).body;
  assert.deepEqual([pool.labels, pool.runners.map((r: { id: string }) => r.id)], [["gpu"], [runnerId]], "nothing changed");
  assert.deepEqual(await audited(org), before, "refused calls are not in the audit log");
});

test("an admin creates, reads, changes and disables a pool, its tokens and its runners, and each change is logged without a secret", async (t) => {
  process.env.GITFACET_TRUST_RAILWAY_PROXY = "1";
  t.after(() => { delete process.env.GITFACET_TRUST_RAILWAY_PROXY; });
  const { org, boss, call: plain } = await administered();
  const call = async (method: string, path = "", body?: unknown) => {
    // A foreign Origin changes nothing: no browser sends this token by itself.
    const res = await plain(method, path, body, { "x-real-ip": "203.0.113.7", origin: "https://elsewhere.example.test" });
    assert.equal(res.headers.get("cache-control"), "no-store");
    assert.equal(res.headers.get("vary"), "Authorization");
    return res;
  };
  assert.deepEqual((await call("GET")).body, { pools: [] });

  const created = await call("POST", "", { name: "gpu", labels: ["gpu"] });
  assert.equal(created.status, 201, JSON.stringify(created.body));
  assert.deepEqual(Object.keys(created.body).sort(), ["ephemeral_only", "expires_at", "pool", "registration_token"]);
  const { pool, registration_token: first } = created.body;
  assert.match(first, /^gfrt_[A-Za-z0-9_-]{43}$/);
  assert.deepEqual([pool.name, pool.labels, pool.encryption_key_id, pool.runners, created.body.ephemeral_only], ["gpu", ["gpu"], null, [], false]);

  const [signing, sealing, nextSealing] = [rawKey("ed25519"), rawKey("x25519"), rawKey("x25519")];
  const registered = await register(first, { signing_public_key_b64: signing, encryption_public_key_b64: sealing });
  assert.equal(registered.status, 200);
  const runnerId = registered.body.runner_id;
  assert.equal((await register(first)).status, 403, "a token works once");

  const minted = await call("POST", `/${pool.id}/tokens`, { ephemeral_only: true });
  assert.deepEqual([minted.status, Object.keys(minted.body).sort(), minted.body.ephemeral_only], [201, ["ephemeral_only", "expires_at", "registration_token"], true]);
  assert.equal((await register(minted.body.registration_token)).status, 403, "it only registers single-use runners");
  assert.equal((await call("POST", `/${pool.id}/tokens`, {})).body.ephemeral_only, false);

  const got = await call("GET", `/${pool.id}`);
  assert.deepEqual([got.status, got.body.pool.runners.map((r: { id: string; name: string; opens_secrets: boolean }) => [r.id, r.name, r.opens_secrets])], [200, [[runnerId, "box", true]]]);
  assert.deepEqual((await call("GET")).body, { pools: [got.body.pool] });

  const relabelled = await call("PATCH", `/${pool.id}`, { labels: ["gpu", "linux"] });
  assert.deepEqual([relabelled.status, relabelled.body.pool.labels, relabelled.body.pool.runners.length], [200, ["gpu", "linux"], 1]);
  const rekeyed = await call("PATCH", `/${pool.id}`, { encryption_public_key_b64: nextSealing });
  assert.deepEqual([rekeyed.body.pool.encryption_public_key_b64, rekeyed.body.pool.runners[0].opens_secrets], [nextSealing, false]);

  const revoked = await call("DELETE", `/${pool.id}/runners/${runnerId}`);
  assert.deepEqual([revoked.status, revoked.body], [200, { ok: true }]);
  assert.equal((await call("DELETE", `/${pool.id}/runners/${runnerId}`)).status, 404);
  assert.deepEqual((await call("GET", `/${pool.id}`)).body.pool.runners, []);

  const disabled = await call("DELETE", `/${pool.id}`);
  assert.deepEqual([disabled.status, disabled.body], [200, { ok: true }]);
  for (const [method, path, body] of [["GET", ""], ["DELETE", ""], ["PATCH", "", { labels: ["x"] }], ["POST", "/tokens", {}]] as const) {
    assert.equal((await call(method, `/${pool.id}${path}`, body)).status, 404, `${method} ${path}`);
  }
  assert.deepEqual((await call("GET")).body, { pools: [] });

  const lines = await audited(org);
  const onPool = ["runner_pool", pool.id], onRunner = ["runner", runnerId];
  const token = (ephemeral_only: boolean, line: Line) => ({ ephemeral_only, expires_at: line.metadata.expires_at });
  assert.deepEqual(lines.map((l) => [l.action, l.actor_id, l.resource_type, l.resource_id, l.metadata]), [
    ["runner_pool.created", boss.id, ...onPool, { name: "gpu", labels: ["gpu"], encryption_configured: false }],
    ["runner_pool.registration_token_issued", boss.id, ...onPool, { ephemeral_only: false, expires_at: created.body.expires_at }],
    ["runner.registered", runnerId, ...onRunner, { pool_id: pool.id, name: "box", ephemeral: false, labels: [], set_pool_encryption: true }],
    ["runner_pool.registration_token_issued", boss.id, ...onPool, { ephemeral_only: true, expires_at: minted.body.expires_at }],
    ["runner_pool.registration_token_issued", boss.id, ...onPool, token(false, lines[4])],
    ["runner_pool.updated", boss.id, ...onPool, { name: "gpu", labels: ["gpu", "linux"] }],
    ["runner_pool.encryption_key_changed", boss.id, ...onPool, { name: "gpu" }],
    ["runner.revoked", boss.id, ...onRunner, { pool_id: pool.id }],
    ["runner_pool.disabled", boss.id, ...onPool, {}],
  ]);
  const addresses = new Set(lines.filter((l) => l.actor_id === boss.id).map((l) => l.ip_hash));
  assert.equal(addresses.size, 1);
  assert.match([...addresses][0] ?? "", /^[0-9a-f]{64}$/, "the caller's address, hashed");
  const stored = JSON.stringify(lines);
  for (const secret of ["gfrt_", first.slice(5), minted.body.registration_token.slice(5), signing, sealing, nextSealing, "203.0.113.7"]) {
    assert.ok(!stored.includes(secret), "no token, key or address in the log");
  }
});

test("a pool can start with its encryption key and a token for single-use runners", async () => {
  const { org, call } = await administered();
  const key = rawKey("x25519");
  const { status, body } = await call("POST", "", { name: "vms", labels: ["vm"], encryption_public_key_b64: key, ephemeral_only: true });
  assert.deepEqual([status, body.ephemeral_only, body.pool.encryption_public_key_b64], [201, true, key]);
  assert.equal((await register(body.registration_token)).status, 403);
  assert.equal((await register(body.registration_token, { ephemeral: true })).status, 200);
  const [created, issued] = await audited(org);
  assert.deepEqual([created.metadata.encryption_configured, issued.metadata.ephemeral_only], [true, true]);
  assert.ok(!JSON.stringify([created, issued]).includes(key));
});

test("bad input is refused with an explanation, and changes nothing", async (t) => {
  const { org, call } = await administered();
  const { pool } = (await call("POST", "", { name: "gpu", labels: ["gpu"] })).body;
  const before = await audited(org);
  for (const [method, path, body] of [
    ["POST", "", {}], ["POST", "", { name: "GPU", labels: ["gpu"] }], ["POST", "", { name: "a", labels: [] }], ["POST", "", { name: "a", labels: ["managed:small"] }],
    ["POST", "", { name: "a", labels: ["a"], encryption_public_key_b64: "short" }], ["POST", "", { name: "a", labels: ["a"], ephemeral_only: "yes" }], ["POST", "", { name: "a", labels: ["a"], other: 1 }],
    ["PATCH", `/${pool.id}`, {}], ["PATCH", `/${pool.id}`, { name: "renamed" }], ["POST", `/${pool.id}/tokens`, { ephemeral_only: 1 }],
    ["POST", "", []], ["POST", "", { name: "a", labels: ["a"], padding: "x".repeat(17 * 1024) }], ["POST", `/${pool.id}/tokens`],
  ] as const) {
    const res = await call(method, path, body);
    assert.deepEqual([res.status, res.body.error, typeof res.body.message], [400, "invalid_request", "string"], `${method} ${JSON.stringify(body)?.slice(0, 80)}`);
  }
  const taken = await call("POST", "", { name: "gpu", labels: ["other"] });
  assert.deepEqual([taken.status, taken.body.error], [409, "name_taken"]);

  process.env.CI_JOB_OIDC_PRIVATE_KEY = "not a key";
  t.after(() => { delete process.env.CI_JOB_OIDC_PRIVATE_KEY; });
  const unsigned = await call("POST", "", { name: "tpu", labels: ["tpu"] });
  assert.deepEqual([unsigned.status, unsigned.body.error], [409, "ci_job_oidc_not_configured"]);
  assert.deepEqual((await call("GET")).body.pools.map((p: { id: string }) => p.id), [pool.id]);
  assert.deepEqual(await audited(org), before);
});

test("the caller's role is read again on every call", async () => {
  const { boss, call } = await administered();
  assert.equal((await call("GET")).status, 200);
  await pg.query(`UPDATE "member" SET role = 'member' WHERE "userId" = $1`, [boss.id]);
  assert.equal((await call("GET")).status, 403);
  await pg.query(`DELETE FROM "member" WHERE "userId" = $1`, [boss.id]);
  assert.equal((await call("GET")).status, 404);
});
