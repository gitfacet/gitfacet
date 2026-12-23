import { test } from "node:test";
import assert from "node:assert/strict";
import { parseIdentities } from "./identities.ts";
import { bindAccounts, directoryPeople, identityOf, matchEmail, memberChange, mergePeople, suggestName } from "./people.ts";
import type { Invitation, Member } from "./team.ts";

const ISS = "https://app.test/api/auth";
const member = (userId: string, email: string | null, emailVerified = true): Member => ({ userId, name: userId, email, emailVerified, role: "org:member", imageUrl: null });
const DIR = parseIdentities(`version: 3
identities:
  etienne:
    admin: true
    iss: https://old.test
    sub: user_old
  etienne-local:
    admin: true
    iss: ${ISS}/
    sub: user_e
  bob:
    email: bob@acme.test
  alice:
    email: alice@acme.test
  gone:
    sub: user_gone
  nobody:
  agent-ci:
    type: service
    sub: mch_ci
`);

const shape = (rows: ReturnType<typeof mergePeople>) => rows.map((r) => [r.key, Object.fromEntries(Object.entries(r.identities).map(([id, i]) => [id, `${i.name}/${i.state}`]))]);

test("one row per person of the workspace; names it doesn't manage are left out", () => {
  const rows = mergePeople(
    {
      members: [member("user_e", "e@acme.test"), member("user_b", "Bob@acme.test"), member("user_m", "marie@acme.test")],
      invitations: [{ id: "orginv_1", email: "Alice@acme.test", role: "org:member", createdAt: 0 }],
    },
    [{ id: "r1", identities: DIR }],
    ISS,
  );
  assert.deepEqual(shape(rows), [
    ["user_e", { r1: "etienne-local/linked" }],
    ["user_b", { r1: "bob/email" }],
    ["user_m", {}],
    ["orginv_1", { r1: "alice/waiting" }],
  ]);
});

test("across repositories a person is one row, whatever their name in each", () => {
  const second = parseIdentities(`version: 3\nidentities:\n  eti:\n    iss: ${ISS}\n    sub: user_e\n  zoe:\n    email: alice@acme.test\n`);
  const invitations = [{ id: "orginv_1", email: "alice@acme.test", role: "org:member", createdAt: 0 }];
  const rows = mergePeople({ members: [member("user_e", null)], invitations }, [{ id: "r1", identities: DIR }, { id: "r2", identities: second }], ISS);
  assert.deepEqual(shape(rows), [
    ["user_e", { r1: "etienne-local/linked", r2: "eti/linked" }],
    ["orginv_1", { r1: "alice/waiting", r2: "zoe/waiting" }],
  ]);
});

test("without a directory the reader can see, only the workspace's people remain", () => {
  assert.deepEqual(shape(mergePeople({ members: [member("user_e", null)], invitations: [] }, [], ISS)), [["user_e", {}]]);
});

test("same rule as the gateway: another issuer or an unverified email doesn't match", () => {
  assert.equal(identityOf(member("user_old", null), DIR, ISS), null);
  assert.equal(identityOf(member("user_x", "bob@acme.test", false), DIR, ISS), null);
  assert.equal(identityOf(member("user_x", "bob@acme.test"), DIR, ISS)?.name, "bob");
  assert.equal(identityOf(member("mch_ci", null), DIR, ISS), null);
});

test("email reassignment never inherits an identity already bound to another subject", () => {
  const bound = parseIdentities(`version: 3\nidentities:\n  alice:\n    iss: ${ISS}\n    sub: user_old\n    email: alice@acme.test\n`);
  assert.equal(identityOf(member("user_new", "alice@acme.test"), bound, ISS), null);
  assert.equal(identityOf(member("user_old", "alice@acme.test"), bound, ISS)?.name, "alice");
});

test("suggested names are valid and free", () => {
  assert.equal(suggestName({ name: "x", email: "Élodie.Martin+git@acme.test" }, []), "elodie.martin-git");
  assert.equal(suggestName({ name: "x", email: "bob@acme.test" }, ["bob", "bob-2"]), "bob-3");
  assert.equal(suggestName({ name: "x", email: "agent-ci@acme.test" }, []), "member");
});

test("only a member of the workspace can be added, with their own account and verified email", () => {
  const req = { action: "add_member" as const, name: "marie", userId: "user_m", access: "none" };
  assert.equal(memberChange(req, [member("user_e", null)], ISS), null);
  assert.deepEqual(memberChange(req, [member("user_m", "Marie@acme.test")], ISS), { action: "add_member", name: "marie", access: "none", sub: "user_m", iss: ISS, email: "marie@acme.test" });
  assert.equal("email" in memberChange(req, [member("user_m", "marie@acme.test", false)], ISS)!, false);
});

test("people added by email get the account the workspace knows, never one from the request", () => {
  const members = [member("user_al", "alice@acme.io"), member("user_un", "unverified@acme.io", false)];
  const invitations: Invitation[] = [{ id: "inv1", email: "Dana@acme.io", role: "org:member", createdAt: 1, userId: "user_da" }, { id: "inv2", email: "old@acme.io", role: "org:member", createdAt: 1 }];
  const change = bindAccounts(
    {
      action: "add_users",
      admin: false,
      people: [
        { name: "alice", email: "alice@acme.io" },
        { name: "dana", email: "dana@acme.io" },
        { name: "un", email: "unverified@acme.io" },
        { name: "old", email: "old@acme.io" },
        // Not of this workspace: an account claimed in the request is dropped.
        { name: "zed", email: "zed@else.io", account: { sub: "user_forged" } },
      ],
    },
    { members, invitations },
    ISS,
  );
  assert.deepEqual(
    change.people.map((p) => [p.name, p.account?.sub ?? null]),
    [["alice", "user_al"], ["dana", "user_da"], ["un", null], ["old", null], ["zed", null]],
  );
  assert.equal(change.people[1].account?.iss, ISS);
});

test("an invited person's entry, written with their account id, shows as waiting", () => {
  const dir = parseIdentities(`version: 3\nidentities:\n  dana:\n    iss: ${ISS}\n    sub: user_da\n`);
  const invitation: Invitation = { id: "inv1", email: "dana@acme.io", role: "org:member", createdAt: 1, userId: "user_da" };
  const rows = mergePeople({ members: [], invitations: [invitation] }, [{ id: "r1", identities: dir } as never], ISS);
  assert.deepEqual(shape(rows), [["inv1", { r1: "dana/waiting" }]]);
  // Once they accept, the same account is a member: the entry is linked.
  const joined = mergePeople({ members: [member("user_da", "dana@acme.io")], invitations: [] }, [{ id: "r1", identities: dir } as never], ISS);
  assert.deepEqual(shape(joined), [["user_da", { r1: "dana/linked" }]]);
});

test("a repository's people show their account, and who else can be added", () => {
  const id = (name: string, over: object) => ({ name, type: "user" as const, admin: false, ...over });
  const { people, candidates } = directoryPeople(
    { members: [member("user_a", "alice@acme.test"), member("user_b", "bob@acme.test"), member("user_c", "carol@acme.test")], invitations: [] },
    [id("alice", { sub: "user_a" }), id("bob", { email: "bob@acme.test" }), id("old", { email: "old@acme.test" }), id("other", { sub: "user_z" }), { ...id("agent-ci", { sub: "mch_ci" }), type: "service" as const }],
    ISS,
  );
  assert.deepEqual(people.map((p) => [p.name, p.state]), [["alice", "linked"], ["bob", "email"], ["old", "unlinked"], ["other", "outside"]]);
  assert.deepEqual(candidates.map((c) => c.userId), ["user_c"]);
});

test("an email typed to add someone finds their entry, their workspace account, or nobody", () => {
  const id = (name: string, over: object) => ({ name, type: "user" as const, admin: false, ...over });
  const invitation: Invitation = { id: "inv1", email: "dana@acme.test", role: "org:member", createdAt: 1, userId: "user_d" };
  const { people, candidates } = directoryPeople(
    { members: [member("user_a", "alice@acme.test"), member("user_c", "Carol@acme.test"), member("user_u", "uma@acme.test", false)], invitations: [invitation] },
    [id("alice", { sub: "user_a" }), id("flora", { email: "flora@acme.test" })],
    ISS,
  );
  const find = (email: string) => matchEmail(email, people, candidates);
  const listed = (email: string) => {
    const m = find(email);
    return m.kind === "listed" ? [m.person.name, m.person.state] : m.kind;
  };
  // Linked by account: the entry holds no email, the member does.
  assert.deepEqual(listed(" ALICE@acme.test "), ["alice", "linked"]);
  assert.deepEqual(listed("flora@acme.test"), ["flora", "unlinked"]);
  const candidate = (email: string) => {
    const m = find(email);
    return m.kind === "candidate" ? m.candidate : m.kind;
  };
  assert.deepEqual(candidate("carol@acme.test"), { key: "user_c", name: "user_c", email: "Carol@acme.test", invited: false, userId: "user_c" });
  assert.deepEqual(candidate("dana@acme.test"), { key: "inv1", name: "dana@acme.test", email: "dana@acme.test", invited: true });
  // An unconfirmed address is flagged, so nobody is added on the strength of it unknowingly.
  assert.equal((candidate("uma@acme.test") as { unverified?: boolean }).unverified, true);
  assert.equal(find("new@acme.test").kind, "unknown");
  assert.equal(find("").kind, "unknown");
});
