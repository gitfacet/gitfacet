// Team: invitations are reserved to admins of the active organization, Origin is checked.
import { test } from "node:test";
import assert from "node:assert/strict";
import { changeMemberRole, getTeam, inviteMembers, isEmail, removeMember, revokeInvitation, splitEmails, type Invitation, type Member, type TeamClient } from "./team.ts";

const APP = "https://gitfacet.com";
const admin = { userId: "user_ad", orgId: "org_a", orgRole: "org:admin" };
const member = { userId: "user_m", orgId: "org_a", orgRole: "org:member" };

function fakeClient() {
  const members: Record<string, Member[]> = {
    org_a: [
      { userId: "user_ad", name: "Ada", email: "ada@acme.io", role: "org:admin", imageUrl: null },
      { userId: "user_m", name: "Max", email: "max@acme.io", role: "org:member", imageUrl: null },
      { userId: "user_own", name: "Olga", email: "olga@acme.io", role: "org:admin", owner: true, imageUrl: null },
    ],
    org_b: [{ userId: "user_b", name: "Bea", email: "bea@b.io", role: "org:member", imageUrl: null }],
  };
  const invitations: Record<string, Invitation[]> = { org_a: [{ id: "Ab3dE5fG7hJ9kL1mN3pQ5rS7", email: "bob@acme.io", role: "org:member", createdAt: 1 }], org_b: [{ id: "Zx9wV7uT5sR3qP1oN9mL7kJ5", email: "x@b.io", role: "org:member", createdAt: 1 }] };
  const sent: { org: string; email: string; role: string }[] = [];
  const silent: string[] = [];
  const reserved: string[] = [];
  const revoked: string[] = [];
  const roles: { org: string; userId: string; role: string }[] = [];
  const client: TeamClient = {
    listMembers: async (o) => members[o] ?? [],
    listInvitations: async (o) => invitations[o] ?? [],
    invite: async (org, _u, email, role, notify) => {
      if (email === "taken@acme.io") return "duplicate";
      sent.push({ org, email, role });
      if (!notify) silent.push(email);
      return "ok";
    },
    reserveAccount: async (email) => void reserved.push(email),
    revoke: async (_o, id) => void revoked.push(id),
    setRole: async (org, userId, role) => {
      roles.push({ org, userId, role });
      const m = members[org]?.find((x) => x.userId === userId);
      if (m) m.role = role;
    },
    remove: async (org, userId) => {
      members[org] = members[org].filter((m) => m.userId !== userId);
    },
  };
  return { client, sent, silent, reserved, revoked, roles, members };
}

test("splitting and validating addresses", () => {
  assert.deepEqual(splitEmails(" A@x.io, b@y.io;\n<c@z.io>  "), ["a@x.io", "b@y.io", "c@z.io"]);
  for (const ok of ["a@x.io", "first.last+tag@sub.example.com"]) assert.ok(isEmail(ok), ok);
  for (const bad of ["", "a", "a@", "@x.io", "a@x", "a b@x.io", "a@-x.io", "a@x..io"]) assert.equal(isEmail(bad), false, bad);
});

test("a member reads the team but can neither invite nor revoke", async () => {
  const { client, sent, revoked } = fakeClient();
  const team = await getTeam(member, client);
  assert.equal(team.status, 200);
  const ctx = { session: member, origin: APP, appUrl: APP };
  assert.equal((await inviteMembers(ctx, { emails: ["new@acme.io"] }, client)).status, 403);
  assert.equal((await revokeInvitation(ctx, "Ab3dE5fG7hJ9kL1mN3pQ5rS7", client)).status, 403);
  assert.deepEqual(sent, []);
  assert.deepEqual(revoked, []);
});

test("no active organization or a bad origin: refused", async () => {
  const { client, sent } = fakeClient();
  assert.equal((await getTeam({ userId: "u", orgId: null, orgRole: null }, client)).status, 403);
  assert.equal((await inviteMembers({ session: admin, origin: "https://evil.com", appUrl: APP }, { emails: ["a@b.io"] }, client)).status, 403);
  assert.deepEqual(sent, []);
});

test("an admin invites, skipping duplicates and existing members", async () => {
  const { client, sent } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  const r = await inviteMembers(ctx, { emails: ["new@acme.io, ADA@acme.io", "bob@acme.io", "new@acme.io", "taken@acme.io"], role: "org:admin" }, client);
  assert.equal(r.status, 200);
  assert.deepEqual(r.body, {
    sent: ["new@acme.io"],
    skipped: [
      { email: "ada@acme.io", reason: "member" },
      { email: "bob@acme.io", reason: "pending" },
      { email: "taken@acme.io", reason: "duplicate" },
    ],
  });
  assert.deepEqual(sent, [{ org: "org_a", email: "new@acme.io", role: "org:admin" }]);
});

test("rejected input: unknown role, invalid address, empty or oversized list", async () => {
  const { client, sent } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  assert.equal((await inviteMembers(ctx, { emails: ["a@b.io"], role: "org:owner" }, client)).status, 400);
  const bad = await inviteMembers(ctx, { emails: ["a@b.io", "nope"] }, client);
  assert.deepEqual([bad.status, (bad.body as { invalid: string[] }).invalid], [400, ["nope"]]);
  assert.equal((await inviteMembers(ctx, { emails: [" , "] }, client)).status, 400);
  assert.equal((await inviteMembers(ctx, { emails: [42] }, client)).status, 400);
  const many = Array.from({ length: 21 }, (_, i) => `u${i}@acme.io`);
  assert.equal((await inviteMembers(ctx, { emails: many }, client)).status, 400);
  assert.deepEqual(sent, []);
});

test("revocation limited to the active organization's invitations", async () => {
  const { client, revoked } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  assert.equal((await revokeInvitation(ctx, "Zx9wV7uT5sR3qP1oN9mL7kJ5", client)).status, 404);
  assert.equal((await revokeInvitation(ctx, "../x", client)).status, 404);
  assert.equal((await revokeInvitation(ctx, "Ab3dE5fG7hJ9kL1mN3pQ5rS7", client)).status, 200);
  assert.deepEqual(revoked, ["Ab3dE5fG7hJ9kL1mN3pQ5rS7"]);
});

test("an admin promotes a member and demotes them back", async () => {
  const { client, roles } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  assert.equal((await changeMemberRole(ctx, "user_m", { role: "org:admin" }, client)).status, 200);
  assert.deepEqual(roles, [{ org: "org_a", userId: "user_m", role: "org:admin" }]);
  assert.equal((await changeMemberRole(ctx, "user_m", { role: "org:member" }, client)).status, 200);
  assert.deepEqual(roles, [
    { org: "org_a", userId: "user_m", role: "org:admin" },
    { org: "org_a", userId: "user_m", role: "org:member" },
  ]);
  // Already a member: nothing to change.
  assert.equal((await changeMemberRole(ctx, "user_m", { role: "org:member" }, client)).status, 200);
  assert.equal(roles.length, 2);
});

test("role changes: refused to members, on yourself, on the owner, across workspaces, for unknown roles", async () => {
  const { client, roles } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  assert.equal((await changeMemberRole({ ...ctx, session: member }, "user_ad", { role: "org:member" }, client)).status, 403);
  assert.equal((await changeMemberRole({ ...ctx, origin: "https://evil.com" }, "user_m", { role: "org:admin" }, client)).status, 403);
  assert.equal((await changeMemberRole(ctx, "user_ad", { role: "org:member" }, client)).status, 400);
  assert.equal((await changeMemberRole(ctx, "user_own", { role: "org:member" }, client)).status, 403);
  assert.equal((await changeMemberRole(ctx, "user_b", { role: "org:admin" }, client)).status, 404);
  assert.equal((await changeMemberRole(ctx, "user_m", { role: "owner" }, client)).status, 400);
  assert.equal((await changeMemberRole(ctx, "user_m", null, client)).status, 400);
  assert.deepEqual(roles, []);
});

test("each invitation sent reserves an account for its email, and only those", async () => {
  const { client, sent, reserved } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  const out = await inviteMembers(ctx, { emails: ["new@acme.io, bob@acme.io, max@acme.io, taken@acme.io"] }, client);
  assert.equal(out.status, 200);
  assert.deepEqual(sent.map((s) => s.email), ["new@acme.io"]);
  // Already a member, already invited, or refused by Better Auth: no account made.
  assert.deepEqual(reserved, ["new@acme.io"]);
  const member = { session: { userId: "user_m", orgId: "org_a", orgRole: "org:member" }, origin: APP, appUrl: APP };
  await inviteMembers(member, { emails: ["other@acme.io"] }, client);
  assert.deepEqual(reserved, ["new@acme.io"], "a member can't make accounts");
});

test("notify: false makes the invitation and its account without an email; the default emails", async () => {
  const { client, sent, silent, reserved } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  assert.equal((await inviteMembers(ctx, { emails: ["loud@acme.io"] }, client)).status, 200);
  const r = await inviteMembers(ctx, { emails: ["quiet@acme.io"], notify: false }, client);
  assert.deepEqual(r, { status: 200, body: { sent: ["quiet@acme.io"], skipped: [] } });
  assert.deepEqual(sent.map((s) => s.email), ["loud@acme.io", "quiet@acme.io"]);
  assert.deepEqual(silent, ["quiet@acme.io"]);
  assert.deepEqual(reserved, ["loud@acme.io", "quiet@acme.io"]);
  assert.equal((await inviteMembers(ctx, { emails: ["x@acme.io"], notify: "false" }, client)).status, 400);
  const asMember = { session: member, origin: APP, appUrl: APP };
  assert.equal((await inviteMembers(asMember, { emails: ["x@acme.io"], notify: false }, client)).status, 403);
  assert.equal(sent.length, 2);
});

test("an admin removes a member of their own workspace, never themselves nor the owner", async () => {
  const { client, members } = fakeClient();
  const ctx = { session: admin, origin: APP, appUrl: APP };
  const refused = async (c: Parameters<typeof removeMember>[0], userId: string) => {
    const { status, body } = await removeMember(c, userId, client);
    return [status, (body as { error: string }).error];
  };
  assert.deepEqual(await refused({ ...ctx, session: member }, "user_ad"), [403, "not_admin"]);
  assert.deepEqual(await refused({ ...ctx, session: null }, "user_m"), [403, "forbidden"]);
  assert.deepEqual(await refused({ ...ctx, origin: "https://evil.com" }, "user_m"), [403, "bad_origin"]);
  assert.deepEqual(await refused(ctx, "user_ad"), [400, "own_membership"]);
  assert.deepEqual(await refused(ctx, "user_own"), [403, "owner"]);
  assert.deepEqual(await refused(ctx, "user_b"), [404, "not_found"]);
  assert.deepEqual(members.org_a.map((m) => m.userId), ["user_ad", "user_m", "user_own"]);
  assert.deepEqual(await removeMember(ctx, "user_m", client), { status: 200, body: { ok: true } });
  assert.deepEqual(members.org_a.map((m) => m.userId), ["user_ad", "user_own"]);
  assert.equal(members.org_b.length, 1);
});
