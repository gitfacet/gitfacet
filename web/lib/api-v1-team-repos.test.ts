// Members, invitations, repositories and merge protection of the /api/v1 control plane
// (lib/testing/api-v1.ts). Managed storage is the in-memory backend: nothing reaches GitHub.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import test, { after, before } from "node:test";
import { DEFAULT_MERGE_PROTECTION_POLICY } from "./pulls.ts";
import { ORIGIN, addMember, addUser, addWorkspace, api, count, emails, pg, rows, server, sessionCookie, sign, tokenFor, unique, type Answer } from "./testing/api-v1.ts";

const STORAGE = { GITHUB_STORAGE_MODE: "mock", GITHUB_STORAGE_ORG: "gitfacet-storage", GITHUB_STORAGE_INSTALLATION_ID: "7" };

before(() => {
  Object.assign(process.env, STORAGE);
});
after(() => {
  for (const key of Object.keys(STORAGE)) delete process.env[key];
});

/** A workspace with its owner, a second admin and a plain member, each with a token. */
async function team(name = "team") {
  const slug = unique(name);
  const orgId = await addWorkspace(slug);
  const people = {} as Record<"owner" | "boss" | "guest", { id: string; email: string; token: string }>;
  for (const [key, role] of [["owner", "owner"], ["boss", "admin"], ["guest", "member"]] as const) {
    const user = await addUser(unique(key));
    await addMember(user.id, orgId, role);
    people[key] = { ...user, token: await tokenFor(user.id) };
  }
  return { slug, orgId, base: `/workspaces/${slug}`, ...people };
}

let installation = 0;
/** A repository of the workspace, on a GitHub installation of its own. */
async function addRepo(orgId: string): Promise<string> {
  const n = ++installation;
  await pg.query(
    `INSERT INTO github_installations (installation_id, workspace_id, org_id, account_id, account_login, account_type, repository_selection, html_url, installed_by_user_id, installed_by_github_id, installed_by_github_login)
     SELECT $1, id, org_id, $1, slug, 'Organization', 'all', 'https://github.example.test', 'user_admin', 1, 'admin' FROM workspaces WHERE org_id = $2`,
    [n, orgId],
  );
  const [{ id }] = await rows<{ id: string }>(
    `INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id)
     SELECT id, slug || '/handbook', $1, $1 FROM workspaces WHERE org_id = $2 RETURNING id`,
    [n, orgId],
  );
  return id;
}

const roleOf = async (orgId: string, userId: string) =>
  (await rows<{ role: string }>(`SELECT role FROM "member" WHERE "organizationId" = $1 AND "userId" = $2`, [orgId, userId]))[0]?.role;

/** The audit log of a workspace, oldest first. */
const audit = (orgId: string) =>
  rows<{ actor_id: string; actor_type: string; action: string; resource_type: string; resource_id: string; metadata: Record<string, unknown> }>(
    `SELECT e.actor_id, e.actor_type, e.action, e.resource_type, e.resource_id, e.metadata FROM workspace_audit_events e
     JOIN workspaces w ON w.id = e.workspace_id WHERE w.org_id = $1 ORDER BY e.created_at, e.id`,
    [orgId],
  );
const refused = (res: Answer, status: number, error: string, label?: string) => assert.deepEqual([res.status, res.body.error], [status, error], label);

const POLICY_CHANGE = { enabled: true };
const ADMIN_ROUTES: [method: string, path: string, body?: unknown][] = [
  ["PATCH", "/members/someone", { role: "org:admin" }],
  ["DELETE", "/members/someone"],
  ["POST", "/invitations", { emails: ["x@example.com"] }],
  ["DELETE", "/invitations/some"],
  ["POST", "/repos", { repoSlug: "brain" }],
  ["PATCH", `/repos/${randomUUID()}`, { enabled: false }],
  ["GET", `/repos/${randomUUID()}/pull-protection`],
  ["PUT", `/repos/${randomUUID()}/pull-protection`, POLICY_CHANGE],
  ["DELETE", `/repos/${randomUUID()}/pull-protection`],
];
const EVERY_ROUTE: typeof ADMIN_ROUTES = [["GET", "/members"], ["GET", "/repos"], ...ADMIN_ROUTES];

// ---------------------------------------------------------------------------
// Who gets in.
// ---------------------------------------------------------------------------

test("a session cookie alone opens none of these routes, and a Git token neither", async () => {
  const { base, boss, orgId } = await team();
  const cookie = await sessionCookie(boss.email);
  const gitToken = await sign({ sub: boss.id, aud: "gfct", email: boss.email, email_verified: true });
  for (const [method, path, body] of EVERY_ROUTE) {
    for (const options of [{ headers: { cookie, origin: ORIGIN } }, { token: gitToken }]) {
      const res = await api(method, `${base}${path}`, { ...options, body });
      refused(res, 401, "unauthorized", `${method} ${path}`);
      assert.equal(res.headers.get("www-authenticate"), "Bearer");
    }
  }
  assert.deepEqual(await audit(orgId), []);
});

test("an onboarding token is refused, even for the owner", async () => {
  const { base, owner } = await team();
  const token = await tokenFor(owner.id, "onboarding");
  for (const [method, path, body] of EVERY_ROUTE) refused(await api(method, `${base}${path}`, { token, body }), 403, "insufficient_scope", `${method} ${path}`);
});

test("someone outside the workspace gets the answer of a workspace that does not exist", async () => {
  const { base } = await team();
  const { owner: stranger } = await team();
  for (const [method, path, body] of EVERY_ROUTE) {
    const outside = await api(method, `${base}${path}`, { token: stranger.token, body });
    const missing = await api(method, `/workspaces/nowhere${path}`, { token: stranger.token, body });
    refused(outside, 404, "not_found", `${method} ${path}`);
    assert.deepEqual(outside.body, missing.body);
  }
});

test("a plain member reads the team and the repositories, and changes nothing", async () => {
  const { base, guest, orgId } = await team();
  for (const [method, path, body] of ADMIN_ROUTES) refused(await api(method, `${base}${path}`, { token: guest.token, body }), 403, "not_admin", `${method} ${path}`);
  for (const path of ["/members", "/repos"]) {
    const res = await api("GET", `${base}${path}`, { token: guest.token });
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("cache-control"), "no-store");
    assert.equal(res.headers.get("vary"), "Authorization");
  }
  assert.deepEqual(await audit(orgId), []);
});

test("the bearer token decides, whatever cookie comes with it", async () => {
  const { base, boss, guest, owner, orgId } = await team();
  const bossCookie = await sessionCookie(boss.email);
  const guestCookie = await sessionCookie(guest.email);
  refused(await api("DELETE", `${base}/members/${boss.id}`, { token: guest.token, headers: { cookie: bossCookie, origin: ORIGIN } }), 403, "not_admin");
  // The other way round: the change is made, and recorded, as the token's owner.
  const invited = await api("POST", `${base}/invitations`, { token: owner.token, headers: { cookie: guestCookie, origin: ORIGIN }, body: { emails: ["cookie@example.com"], notify: false } });
  assert.equal(invited.status, 200);
  assert.deepEqual((await audit(orgId)).map((e) => [e.action, e.actor_id]), [["invitation.created", owner.id]]);
  assert.equal((await rows<{ inviterId: string }>(`SELECT "inviterId" FROM "invitation" WHERE "organizationId" = $1`, [orgId]))[0].inviterId, owner.id);
});

test("acting as someone stays inside the call: Better Auth keeps refusing requests without a session", async () => {
  const { orgId, boss, guest } = await team();
  const remove = () => server.auth().api.removeMember({ headers: new Headers(), body: { organizationId: orgId, memberIdOrEmail: guest.email } });
  await assert.rejects(remove(), { status: "UNAUTHORIZED" });
  // Better Auth applies its own permissions to the person named.
  await assert.rejects(server.actingAs(guest.id, () => server.auth().api.updateMemberRole({ headers: new Headers(), body: { organizationId: orgId, memberId: "x", role: "admin" } })));
  await server.actingAs(boss.id, remove);
  assert.equal(await roleOf(orgId, guest.id), undefined);
  await assert.rejects(server.auth().api.removeMember({ headers: new Headers(), body: { organizationId: orgId, memberIdOrEmail: boss.email } }), { status: "UNAUTHORIZED" });
});

// ---------------------------------------------------------------------------
// Members and invitations.
// ---------------------------------------------------------------------------

test("lists the members and the pending invitations", async () => {
  const { base, owner, boss, guest } = await team();
  await api("POST", `${base}/invitations`, { token: boss.token, body: { emails: "pending@example.com", role: "org:admin", notify: false } });
  const { body } = await api("GET", `${base}/members`, { token: guest.token });
  assert.deepEqual(
    body.members.map((m: { userId: string; email: string; role: string; owner?: boolean }) => [m.userId, m.email, m.role, m.owner ?? false]).sort(),
    [[owner.id, owner.email, "org:admin", true], [boss.id, boss.email, "org:admin", false], [guest.id, guest.email, "org:member", false]].sort(),
  );
  assert.deepEqual(body.invitations.map((i: { email: string; role: string }) => [i.email, i.role]), [["pending@example.com", "org:admin"]]);
});

test("invites by email, skips people already there, and records each invitation once", async () => {
  const { base, boss, guest, orgId } = await team();
  const [ada, tim] = [`${unique("ada")}@example.com`, `${unique("tim")}@example.com`];
  const res = await api("POST", `${base}/invitations`, { token: boss.token, body: { emails: [ada, tim, guest.email], role: "org:admin" } });
  assert.deepEqual([res.status, res.body], [200, { sent: [ada, tim], skipped: [{ email: guest.email, reason: "member" }] }]);
  const invitations = await rows<{ id: string; email: string; role: string; inviterId: string }>(`SELECT id, email, role, "inviterId" FROM "invitation" WHERE "organizationId" = $1 ORDER BY email`, [orgId]);
  assert.deepEqual(invitations.map((i) => [i.email, i.role, i.inviterId]), [[ada, "admin", boss.id], [tim, "admin", boss.id]]);
  for (const { id, email } of invitations) assert.match(emails.get(email) ?? "", new RegExp(id), `${email} received a link`);
  const events = await audit(orgId);
  assert.deepEqual(events.map((e) => [e.action, e.actor_id, e.resource_type, e.metadata]), invitations.map(() => ["invitation.created", boss.id, "invitation", { role: "admin" }]));
  assert.deepEqual(events.map((e) => e.resource_id).sort(), invitations.map((i) => i.id).sort());

  const again = await api("POST", `${base}/invitations`, { token: boss.token, body: { emails: [ada] } });
  assert.deepEqual(again.body, { sent: [], skipped: [{ email: ada, reason: "pending" }] });
});

test("notify: false invites without sending an email", async () => {
  const { base, boss, orgId } = await team();
  const email = `${unique("quiet")}@example.com`;
  assert.deepEqual((await api("POST", `${base}/invitations`, { token: boss.token, body: { emails: [email], notify: false } })).body, { sent: [email], skipped: [] });
  assert.equal(emails.has(email), false);
  assert.equal(await count(`"invitation" WHERE "organizationId" = $1 AND email = $2 AND status = 'pending'`, [orgId, email]), 1);
});

test("refuses an invitation it cannot make sense of", async () => {
  const { base, boss, orgId } = await team();
  const cases: [body: unknown, error: string][] = [
    [{ emails: [] }, "no_email"],
    [{ emails: ["nope"] }, "invalid_email"],
    [{ emails: ["x@example.com"], role: "owner" }, "invalid_role"],
    [{ emails: ["x@example.com"], notify: "no" }, "invalid_request"],
    [{ emails: Array.from({ length: 21 }, (_, i) => `p${i}@example.com`) }, "too_many"],
    [["x@example.com"], "invalid_request"],
  ];
  for (const [body, error] of cases) refused(await api("POST", `${base}/invitations`, { token: boss.token, body }), 400, error, JSON.stringify(body));
  assert.equal(await count(`"invitation" WHERE "organizationId" = $1`, [orgId]), 0);
});

test("revokes a pending invitation of this workspace only", async () => {
  const { base, boss, orgId } = await team();
  const other = await team();
  const email = `${unique("late")}@example.com`;
  await api("POST", `${base}/invitations`, { token: boss.token, body: { emails: [email], notify: false } });
  const [{ id }] = await rows<{ id: string }>(`SELECT id FROM "invitation" WHERE "organizationId" = $1`, [orgId]);
  refused(await api("DELETE", `${other.base}/invitations/${id}`, { token: other.owner.token }), 404, "not_found");
  assert.deepEqual((await api("DELETE", `${base}/invitations/${id}`, { token: boss.token })).body, { ok: true });
  assert.equal(await count(`"invitation" WHERE id = $1 AND status = 'pending'`, [id]), 0);
  const events = await audit(orgId);
  assert.deepEqual(events.map((e) => [e.action, e.actor_id, e.resource_id]), [["invitation.created", boss.id, id], ["invitation.revoked", boss.id, id]]);
  refused(await api("DELETE", `${base}/invitations/${id}`, { token: boss.token }), 404, "not_found");
});

test("changes a member's role, never the owner's or one's own", async () => {
  const { base, boss, guest, owner, orgId } = await team();
  const stranger = (await team()).guest;
  const change = (userId: string, role: string) => api("PATCH", `${base}/members/${userId}`, { token: boss.token, body: { role } });
  assert.deepEqual((await change(guest.id, "org:admin")).body, { ok: true, role: "org:admin" });
  assert.equal(await roleOf(orgId, guest.id), "admin");
  const events = [{ actor_id: boss.id, actor_type: "user", action: "member.role_changed", resource_type: "member", resource_id: guest.id, metadata: { role: "admin" } }];
  assert.deepEqual(await audit(orgId), events);

  assert.equal((await change(guest.id, "org:admin")).status, 200, "the same role again changes nothing");
  refused(await change(owner.id, "org:member"), 403, "owner");
  refused(await change(boss.id, "org:member"), 400, "own_role");
  refused(await change(stranger.id, "org:admin"), 404, "not_found");
  refused(await change(guest.id, "owner"), 400, "invalid_role");
  assert.deepEqual([await roleOf(orgId, owner.id), await roleOf(orgId, boss.id), await roleOf(orgId, guest.id)], ["owner", "admin", "admin"]);
  assert.deepEqual(await audit(orgId), events, "a refusal records nothing");
});

test("removes a member, never the owner or oneself", async () => {
  const { base, boss, guest, owner, orgId } = await team();
  const elsewhere = await team();
  await addMember(guest.id, elsewhere.orgId, "member");
  const remove = (userId: string, token = boss.token) => api("DELETE", `${base}/members/${userId}`, { token });

  refused(await remove(boss.id), 400, "own_membership");
  refused(await remove(owner.id, owner.token), 400, "own_membership");
  refused(await remove(owner.id), 403, "owner");
  refused(await remove(elsewhere.guest.id), 404, "not_found");
  refused(await remove("nobody"), 404, "not_found");
  assert.deepEqual(await audit(orgId), []);

  const removed = await remove(guest.id);
  assert.deepEqual([removed.status, removed.body], [200, { ok: true }]);
  assert.equal(await roleOf(orgId, guest.id), undefined);
  assert.equal(await roleOf(elsewhere.orgId, guest.id), "member", "their other workspaces stay");
  assert.equal(await count(`"user" WHERE id = $1`, [guest.id]), 1, "so does their account");
  assert.deepEqual(await audit(orgId), [{ actor_id: boss.id, actor_type: "user", action: "member.removed", resource_type: "member", resource_id: guest.id, metadata: { role: "member" } }]);
  refused(await api("GET", `${base}/members`, { token: guest.token }), 404, "not_found", "their token no longer opens the workspace");
  refused(await remove(guest.id), 404, "not_found");
});

// ---------------------------------------------------------------------------
// Repositories.
// ---------------------------------------------------------------------------

test("creates a managed repository, lists it, and answers the same one when asked again", async () => {
  const { base, boss, guest, slug, orgId } = await team();
  const created = await api("POST", `${base}/repos`, { token: boss.token, body: { repoSlug: "handbook", defaultBranch: "main" } });
  assert.equal(created.status, 201);
  const { repo } = created.body;
  assert.deepEqual([created.body.created, repo.repoSlug, repo.publicName, repo.defaultBranch, repo.provisioningState, repo.enabled], [true, "handbook", `${slug}/handbook`, "main", "ready", true]);
  const events = [{ actor_id: boss.id, actor_type: "user", action: "repository.created", resource_type: "repository", resource_id: repo.id, metadata: { repo_slug: "handbook" } }];
  assert.deepEqual(await audit(orgId), events);

  const listed = await api("GET", `${base}/repos`, { token: guest.token });
  assert.equal(listed.body.workspace.slug, slug);
  assert.deepEqual(listed.body.managedRepos.map((r: { id: string; repoSlug: string }) => [r.id, r.repoSlug]), [[repo.id, "handbook"]]);

  const again = await api("POST", `${base}/repos`, { token: boss.token, body: { repoSlug: "handbook" } });
  assert.deepEqual([again.status, again.body.created, again.body.repo.id], [200, false, repo.id]);
  assert.deepEqual(await audit(orgId), events, "nothing new to record");
});

test("refuses a repository it cannot create", async () => {
  const { base, boss, orgId } = await team();
  const create = (body: unknown) => api("POST", `${base}/repos`, { token: boss.token, body });
  for (const body of [{}, { repoSlug: "Not A Slug" }, { repoSlug: 7 }, { repoSlug: "brain", defaultBranch: "-x" }, { repoSlug: "brain", defaultBranch: 1 }, []]) {
    refused(await create(body), 400, "invalid_request", JSON.stringify(body));
  }
  process.env.GITHUB_STORAGE_MODE = "disabled";
  try {
    refused(await create({ repoSlug: "brain" }), 503, "unavailable");
  } finally {
    process.env.GITHUB_STORAGE_MODE = STORAGE.GITHUB_STORAGE_MODE;
  }
  assert.equal(await count("workspace_repos r JOIN workspaces w ON w.id = r.workspace_id WHERE w.org_id = $1", [orgId]), 0);
  assert.deepEqual(await audit(orgId), []);
});

test("closes and opens a repository of this workspace only", async () => {
  const { base, boss, orgId } = await team();
  const other = await team();
  const [mine, theirs] = [await addRepo(orgId), await addRepo(other.orgId)];
  const patch = (id: string, body: unknown) => api("PATCH", `${base}/repos/${id}`, { token: boss.token, body });
  const enabled = async (id: string) => (await rows<{ enabled: boolean }>("SELECT enabled FROM workspace_repos WHERE id = $1", [id]))[0].enabled;
  const closed = await patch(mine, { enabled: false });
  assert.deepEqual([closed.status, closed.body], [200, { id: mine, enabled: false }]);
  assert.equal(await enabled(mine), false);
  assert.equal((await patch(mine, { enabled: true })).body.enabled, true);
  refused(await patch(theirs, { enabled: false }), 404, "not_found");
  refused(await patch("not-an-id", { enabled: false }), 404, "not_found");
  refused(await patch(mine, { enabled: "no" }), 400, "invalid_request");
  assert.equal(await enabled(theirs), true);
  assert.deepEqual(
    (await audit(orgId)).map((e) => [e.action, e.actor_id, e.resource_type, e.resource_id, e.metadata]),
    [false, true].map((value) => ["repository.updated", boss.id, "repository", mine, { enabled: value }]),
  );
  assert.deepEqual(await audit(other.orgId), []);
});

// ---------------------------------------------------------------------------
// Merge protection.
// ---------------------------------------------------------------------------

test("reads, changes setting by setting, and resets the merge protection of a repository", async () => {
  const { base, boss, orgId } = await team();
  const id = await addRepo(orgId);
  const call = (method: string, body?: unknown) => api(method, `${base}/repos/${id}/pull-protection`, { token: boss.token, body });
  assert.deepEqual((await call("GET")).body, { policy: null });

  const first = { ...DEFAULT_MERGE_PROTECTION_POLICY, enabled: true, requiredApprovals: 2, protectedPaths: ["infra/**"] };
  const saved = await call("PUT", { enabled: true, requiredApprovals: 2, protectedPaths: ["infra/**"] });
  assert.deepEqual([saved.status, saved.body], [200, { policy: first }], "the defaults fill in the rest");

  const second = { ...first, requireResolvedThreads: true, requiredChecks: ["test"], requireGreenCi: false };
  assert.deepEqual((await call("PUT", { requireResolvedThreads: true, requiredChecks: ["test"], requireGreenCi: false })).body, { policy: second }, "earlier settings are kept");
  assert.deepEqual((await call("GET")).body, { policy: second });

  assert.deepEqual((await call("DELETE")).body, { policy: null });
  assert.deepEqual((await call("GET")).body, { policy: null });
  assert.deepEqual((await audit(orgId)).map((e) => [e.action, e.actor_id, e.resource_id]), [
    ["pull_protection.updated", boss.id, id], ["pull_protection.updated", boss.id, id], ["pull_protection.reset", boss.id, id],
  ]);
});

test("refuses a merge protection that makes no sense, or for a repository of another workspace", async () => {
  const { base, boss, orgId } = await team();
  const other = await team();
  const [mine, theirs] = [await addRepo(orgId), await addRepo(other.orgId)];
  const call = (method: string, id: string, body?: unknown) => api(method, `${base}/repos/${id}/pull-protection`, { token: boss.token, body });
  for (const body of [{ requiredApprovals: -1 }, { unknownRule: true }, { enabled: "yes" }, { enabled: true, protectedPaths: [] }, []]) {
    refused(await call("PUT", mine, body), 400, "invalid_request", JSON.stringify(body));
  }
  for (const id of [theirs, randomUUID(), "not-an-id"]) {
    for (const [method, body] of [["GET"], ["PUT", { enabled: true, repoId: mine }], ["DELETE"]] as const) refused(await call(method, id, body), 404, "not_found", `${method} ${id}`);
  }
  // The repository is the one of the path, whatever the body names.
  assert.equal((await call("PUT", mine, { enabled: true, repoId: theirs })).status, 200);
  assert.deepEqual(await rows("SELECT repo_id FROM pull_merge_protections WHERE repo_id = ANY($1)", [[mine, theirs]]), [{ repo_id: mine }]);
  assert.deepEqual(await audit(other.orgId), []);
});
