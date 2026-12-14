import { test } from "node:test";
import assert from "node:assert/strict";
import { parseIdentities } from "./identities.ts";
import { identityOf, memberChange, mergePeople, suggestName } from "./people.ts";
import type { Member } from "./team.ts";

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

test("one row per person: members, invitations, then the rest of the directory", () => {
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
    ["account:https://old.test|user_old", { r1: "etienne/other_issuer" }],
    ["account:|user_gone", { r1: "gone/outside" }],
    ["identity:r1:nobody", { r1: "nobody/incomplete" }],
  ]);
});

test("across repositories a person is one row, whatever their name in each", () => {
  const second = parseIdentities(
    `version: 3\nidentities:\n  eti:\n    iss: ${ISS}\n    sub: user_e\n  old-etienne:\n    iss: https://old.test/\n    sub: user_old\n  zoe:\n    email: alice@acme.test\n  nobody:\n`,
  );
  const rows = mergePeople({ members: [member("user_e", null)], invitations: [] }, [{ id: "r1", identities: DIR }, { id: "r2", identities: second }], ISS);
  const got = Object.fromEntries(shape(rows) as [string, Record<string, string>][]);
  assert.deepEqual(got["user_e"], { r1: "etienne-local/linked", r2: "eti/linked" });
  assert.deepEqual(got["account:https://old.test|user_old"], { r1: "etienne/other_issuer", r2: "old-etienne/other_issuer" });
  assert.deepEqual(got["email:|alice@acme.test"], { r1: "alice/waiting", r2: "zoe/waiting" });
  // The same name alone never merges two people.
  assert.deepEqual(got["identity:r1:nobody"], { r1: "nobody/incomplete" });
  assert.deepEqual(got["identity:r2:nobody"], { r2: "nobody/incomplete" });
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

test("suggested names are valid and free", () => {
  assert.equal(suggestName({ name: "x", email: "Élodie.Martin+git@acme.test" }, []), "elodie.martin-git");
  assert.equal(suggestName({ name: "x", email: "bob@acme.test" }, ["bob", "bob-2"]), "bob-3");
  assert.equal(suggestName({ name: "x", email: "agent-ci@acme.test" }, []), "member");
});

test("only a member of the workspace can be added, with their own account and verified email", () => {
  const req = { action: "add_member" as const, name: "marie", userId: "user_m", admin: false };
  assert.equal(memberChange(req, [member("user_e", null)], ISS), null);
  assert.deepEqual(memberChange(req, [member("user_m", "Marie@acme.test")], ISS), { action: "add_member", name: "marie", admin: false, sub: "user_m", iss: ISS, email: "marie@acme.test" });
  assert.equal("email" in memberChange(req, [member("user_m", "marie@acme.test", false)], ISS)!, false);
});
