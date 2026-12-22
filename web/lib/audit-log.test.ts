import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import test, { after, before } from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { betterAuth } from "better-auth";
import { memoryAdapter } from "better-auth/adapters/memory";
import { organization } from "better-auth/plugins";
import { auditLog, type AuditLogDeps } from "./audit-log-access.ts";
import { AUDIT_METADATA_MAX_BYTES, auditCsv, csvCell, hashAuditIp, sanitizeAuditMetadata, type AuditEvent } from "./audit-log.ts";
import { membershipAudit, membershipAuditEvent } from "./audit-membership.ts";
import { listAuditEvents, recordAuditEvent } from "./server/audit-log.ts";
import type { Queryable } from "./server/db.ts";

const workspaceId = randomUUID();
const otherWorkspace = randomUUID();
const pg = new PGlite();
const db = { query: (sql: string, values: unknown[] = []) => pg.query(sql, values) } as unknown as Queryable;
const user = { actorId: "user_a", actorType: "user" as const };

before(async () => {
  await pg.exec("CREATE TABLE workspaces (id uuid PRIMARY KEY); CREATE TABLE workspace_repos (id uuid, workspace_id uuid, PRIMARY KEY (id, workspace_id))");
  await pg.exec(readFileSync(new URL("../db/migrations/0020_webhooks_and_audit_log.sql", import.meta.url), "utf8"));
  // Seven events a day apart, the last two in the same microsecond to exercise the cursor.
  for (const [i, action] of ["invitation.created", "member.joined", "member.role_changed", "webhook.created", "webhook.deleted", "member.removed", "member.removed"].entries()) {
    await pg.query(
      `INSERT INTO workspace_audit_events (workspace_id, actor_id, actor_type, action, resource_type, resource_id, created_at)
       VALUES ($1,$2,'user',$3,$4,$5,$6)`,
      [workspaceId, i % 2 ? "user_b" : "user_a", action, action.split(".")[0], `r${i}`, `2026-01-0${Math.min(i, 5) + 1}T23:30:00.123456Z`],
    );
  }
  await pg.query("INSERT INTO workspace_audit_events (workspace_id, actor_id, actor_type, action, resource_type) VALUES ($1,'user_x','user','member.removed','member')", [otherWorkspace]);
});
after(() => pg.close());

// ---------------------------------------------------------------------------
// What is stored.
// ---------------------------------------------------------------------------

test("secret-looking keys are dropped at every depth", () => {
  const kept = sanitizeAuditMetadata({
    role: "org:admin", events: ["push"], nested: { ok: 1, apiKey: "S", deep: [{ refresh_TOKEN: "S", name: "n" }] },
    secret: "S", clientSecret: "S", access_token: "S", Password: "S", private_note: "S", Authorization: "S", "Set-Cookie": "S", secret_ciphertext: "S",
  });
  assert.deepEqual(kept, { role: "org:admin", events: ["push"], nested: { ok: 1, deep: [{ name: "n" }] } });
});

test("metadata is bounded in depth and size", () => {
  assert.deepEqual(sanitizeAuditMetadata({ a: { b: { c: { d: { e: 1 } } } } }), { a: { b: { c: {} } } });
  assert.equal((sanitizeAuditMetadata({ s: "x".repeat(5_000) }).s as string).length, 513);
  const big = Object.fromEntries(Array.from({ length: 100 }, (_, i) => [`f${i}`, "é".repeat(500)]));
  assert.deepEqual(sanitizeAuditMetadata(big), { truncated: true });
  assert.ok(Buffer.byteLength(JSON.stringify(sanitizeAuditMetadata({ list: Array(1_000).fill("x".repeat(70)) }))) <= AUDIT_METADATA_MAX_BYTES);
  assert.deepEqual(sanitizeAuditMetadata({ f: () => 1, n: Number.NaN, u: undefined }), { n: null });
});

test("addresses are stored as a keyed hash only", () => {
  const hash = hashAuditIp("203.0.113.7", "server-secret");
  assert.match(hash ?? "", /^[0-9a-f]{64}$/);
  assert.equal(hash, hashAuditIp("203.0.113.7", "server-secret"));
  assert.notEqual(hash, hashAuditIp("203.0.113.8", "server-secret"));
  assert.notEqual(hash, hashAuditIp("203.0.113.7", "another-secret"), "not a plain hash anyone can recompute");
  assert.equal(hashAuditIp("unknown", "server-secret"), null);
  assert.equal(hashAuditIp("203.0.113.7", undefined), null);
});

test("recording sanitizes, and a database failure neither throws nor prints the event", async (t) => {
  const ws = randomUUID();
  assert.equal(await recordAuditEvent(db, { ...user, workspaceId: ws, action: "x.y", resourceType: "x", metadata: { token: "S3CRET", ok: true } }), true);
  assert.deepEqual((await listAuditEvents(db, ws, { limit: 5 })).events.map((e) => e.metadata), [{ ok: true }]);
  const printed = t.mock.method(console, "error", () => undefined);
  const down = { query: async () => { throw Object.assign(new Error("connect postgres://u:S3CRET@db"), { code: "ECONNREFUSED" }); } } as unknown as Queryable;
  assert.equal(await recordAuditEvent(down, { ...user, workspaceId: ws, action: "x.y", resourceType: "x", metadata: { note: "S3CRET" } }), false);
  assert.equal(printed.mock.callCount(), 1);
  assert.doesNotMatch(JSON.stringify(printed.mock.calls[0].arguments), /S3CRET/);
});

test("the table is append-only", async () => {
  for (const sql of [
    "UPDATE workspace_audit_events SET actor_id='user_innocent'", "DELETE FROM workspace_audit_events", "TRUNCATE workspace_audit_events",
    "INSERT INTO workspace_audit_events (id, workspace_id, actor_id, actor_type, action, resource_type) SELECT id, workspace_id, 'user_z', 'user', 'a', 'b' FROM workspace_audit_events LIMIT 1 ON CONFLICT (id) DO UPDATE SET actor_id='user_z'",
  ]) await assert.rejects(pg.exec(sql), /append-only/, sql);
  assert.equal((await listAuditEvents(db, workspaceId, { limit: 50 })).events.length, 7);
  await assert.rejects(recordStrict("robot"), /check constraint/);
});
const recordStrict = (type: string) => pg.query("INSERT INTO workspace_audit_events (workspace_id, actor_id, actor_type, action, resource_type) VALUES ($1,'a',$2,'b','c')", [workspaceId, type]);

// ---------------------------------------------------------------------------
// Reading.
// ---------------------------------------------------------------------------

const deps = (role: string | null): AuditLogDeps => ({
  session: role ? { userId: "user_a", orgId: "org_1", orgRole: role } : null,
  workspaceId: async (orgId) => (orgId === "org_1" ? workspaceId : null),
  list: (ws, query) => listAuditEvents(db, ws, query),
});
const get = (query = "", role: string | null = "org:admin") => auditLog(new Request(`https://gitfacet.test/api/org/workspace/audit-log${query}`), deps(role));
const ids = async (query: string) => ((await (await get(query)).json()) as { events: AuditEvent[] }).events.map((e) => e.resource_id);

test("admins only, never cached, own workspace only", async () => {
  for (const role of [null, "org:member"]) {
    for (const format of ["", "?format=csv"]) {
      const r = await get(format, role);
      assert.equal(r.status, 403);
      assert.doesNotMatch(await r.text(), /user_|member\.removed/);
    }
  }
  const r = await get();
  assert.equal(r.status, 200);
  assert.match(r.headers.get("cache-control") ?? "", /no-store/);
  assert.doesNotMatch(await r.text(), /user_x/);
});

test("filters", async () => {
  assert.deepEqual(await ids("?action=webhook.created"), ["r3"]);
  assert.deepEqual(await ids("?actor_id=user_b"), ["r5", "r3", "r1"]);
  assert.deepEqual(await ids("?resource_type=webhook"), ["r4", "r3"]);
  assert.deepEqual(await ids("?from=2026-01-02&to=2026-01-03"), ["r2", "r1"], "`to` includes the whole day");
  assert.deepEqual(await ids("?to=2026-01-01T23:00:00Z"), []);
  assert.deepEqual(await ids("?action=&actor_id=user_b&resource_type=webhook"), ["r3"], "an empty field is no filter");
  assert.deepEqual(await ids("?action=%27%20OR%201%3D1--"), []);
  for (const bad of ["?limit=0", "?limit=5001", "?from=yesterday", "?cursor=zzz", "?format=xml", "?workspace_id=x"]) assert.equal((await get(bad)).status, 400, bad);
});

test("pages neither repeat nor skip an event, even with equal timestamps", async () => {
  const seen: (string | null)[] = [];
  let cursor: string | null = "";
  for (let page = 0; cursor !== null; page++) {
    assert.ok(page < 7);
    const body: { events: AuditEvent[]; next_cursor: string | null } = await (await get(`?limit=1${cursor ? `&cursor=${cursor}` : ""}`)).json();
    seen.push(...body.events.map((e) => e.resource_id));
    cursor = body.next_cursor;
  }
  assert.equal(seen.length, 7);
  assert.equal(new Set(seen).size, 7);
  assert.deepEqual(seen, await ids(""));
});

test("CSV: formulas are neutralized, quotes and new lines stay inside their cell", async () => {
  for (const value of ["=1+1", "+1", "-1", "@SUM(A1)", "\t=1", "\r=1", "\n=1", "'x", "  =cmd|' /C calc'!A0"]) assert.equal(csvCell(value), `"'${value}"`);
  assert.equal(csvCell("user_1"), '"user_1"');
  assert.equal(csvCell('a"b\nc,d'), '"a""b\nc,d"');
  assert.equal(csvCell(null), '""');
  assert.equal(csvCell({ a: "=1" }), '"{""a"":""=1""}"');
  const event: AuditEvent = { id: "i", actor_id: "=HYPERLINK(1)", actor_type: "user", action: "a", resource_type: "r", resource_id: null, metadata: {}, ip_hash: null, created_at: "2026-01-01T00:00:00.000000Z" };
  assert.equal(auditCsv([event]).split("\r\n")[1], `"2026-01-01T00:00:00.000000Z","user","'=HYPERLINK(1)","a","r","","{}","","i"`);
  const r = await get("?format=csv&limit=2");
  assert.match(r.headers.get("content-type") ?? "", /^text\/csv/);
  assert.match(r.headers.get("content-disposition") ?? "", /^attachment/);
  assert.match(r.headers.get("cache-control") ?? "", /no-store/);
  assert.ok(r.headers.get("x-gitfacet-next-cursor"));
  assert.equal((await r.text()).trimEnd().split("\r\n").length, 3);
});

// ---------------------------------------------------------------------------
// Team changes, on the Better Auth endpoints themselves.
// ---------------------------------------------------------------------------

/** A real Better Auth instance with one organization (owner: ada), and the events it recorded. */
async function team() {
  const BASE = "http://localhost:3000";
  const store: Record<string, Record<string, unknown>[]> = Object.fromEntries(["user", "session", "account", "verification", "organization", "member", "invitation"].map((m) => [m, []]));
  const events: { orgId: string; userId: string; ip: string; action: string; resourceId: string; metadata: unknown }[] = [];
  const auth = betterAuth({
    baseURL: BASE, basePath: "/api/auth", secret: "test-secret-test-secret-test-secret", database: memoryAdapter(store),
    emailAndPassword: { enabled: true }, logger: { disabled: true },
    plugins: [organization({ creatorRole: "owner" }), membershipAudit(async (orgId, userId, ip, e) => void events.push({ orgId, userId, ip, action: e.action, resourceId: e.resourceId, metadata: e.metadata }))],
  });
  const person = async (email: string) => {
    const res = await auth.handler(new Request(`${BASE}/api/auth/sign-up/email`, { method: "POST", headers: { "content-type": "application/json", origin: BASE }, body: JSON.stringify({ email, password: "correct horse battery", name: "N" }) }));
    const headers = new Headers({ cookie: res.headers.getSetCookie().map((c) => c.split(";")[0]).join("; "), origin: BASE, "content-type": "application/json", "x-gitfacet-client-ip": "203.0.113.9" });
    return { id: ((await res.json()) as { user: { id: string } }).user.id, headers };
  };
  const [ada, bob, cy] = [await person("ada@example.com"), await person("bob@example.com"), await person("cy@example.com")];
  const org = await auth.api.createOrganization({ headers: ada.headers, body: { name: "Acme", slug: "acme" } });
  const organizationId = org!.id;
  const direct = (who: typeof ada, path: string, body: unknown) => auth.handler(new Request(`${BASE}/api/auth/organization/${path}`, { method: "POST", headers: who.headers, body: JSON.stringify(body) }));
  return { auth, store, events, ada, bob, cy, organizationId, direct };
}

test("team changes are recorded for app calls and direct calls alike, refused ones are not", async () => {
  const { auth, store, events, ada, bob, cy, organizationId, direct } = await team();
  const invite = await auth.api.createInvitation({ headers: ada.headers, body: { organizationId, email: "bob@example.com", role: "member" } });
  assert.equal((await direct(bob, "accept-invitation", { invitationId: invite.id })).status, 200);
  const memberId = store.member.find((m) => m.userId === bob.id)!.id as string;
  assert.equal((await direct(ada, "update-member-role", { organizationId, memberId, role: "admin" })).status, 200);
  const second = await auth.api.createInvitation({ headers: ada.headers, body: { organizationId, email: "cy@example.com", role: "member" } });
  assert.notEqual((await direct(cy, "remove-member", { organizationId, memberIdOrEmail: memberId })).status, 200);
  assert.equal((await direct(ada, "cancel-invitation", { invitationId: second.id })).status, 200);
  assert.equal((await direct(ada, "remove-member", { organizationId, memberIdOrEmail: memberId })).status, 200);

  assert.deepEqual(events.map((e) => [e.action, e.userId, e.resourceId]), [
    ["invitation.created", ada.id, invite.id], ["member.joined", bob.id, bob.id], ["member.role_changed", ada.id, bob.id],
    ["invitation.created", ada.id, second.id], ["invitation.revoked", ada.id, second.id], ["member.removed", ada.id, bob.id],
  ]);
  assert.ok(events.every((e) => e.orgId === organizationId && e.ip === "203.0.113.9"));
  assert.deepEqual(events[2].metadata, { role: "admin" });
  assert.doesNotMatch(JSON.stringify(events), /@example/, "no email in a log that cannot be edited");
});

test("a member who leaves is recorded, from Better Auth's own answer", async () => {
  const { auth, events, ada, bob, organizationId, direct } = await team();
  const invite = await auth.api.createInvitation({ headers: ada.headers, body: { organizationId, email: "bob@example.com", role: "member" } });
  // Accepting makes the organization active in bob's session, which leaving then clears.
  assert.equal((await direct(bob, "accept-invitation", { invitationId: invite.id })).status, 200);
  events.length = 0;

  assert.notEqual((await direct(ada, "leave", { organizationId })).status, 200, "the only owner cannot leave");
  assert.deepEqual(events, []);
  assert.equal((await direct(bob, "leave", { organizationId })).status, 200);
  assert.deepEqual(events, [{ orgId: organizationId, userId: bob.id, ip: "203.0.113.9", action: "member.left", resourceId: bob.id, metadata: { role: "member" } }]);
});

test("answers that are not a team change produce no event", () => {
  assert.equal(membershipAuditEvent("/organization/remove-member", new Error("refused")), null);
  assert.equal(membershipAuditEvent("/organization/remove-member", undefined), null);
  assert.equal(membershipAuditEvent("/organization/list-members", { id: "m", organizationId: "o" }), null);
  assert.equal(membershipAuditEvent("constructor", { id: "m", organizationId: "o" }), null);
});
