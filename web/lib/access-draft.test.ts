import { test } from "node:test";
import assert from "node:assert/strict";
import { changeInherited, detach, hasNoEffect, setGrant, startingRole, type Draft, type Grant } from "./access-draft.ts";

const inherited: Grant[] = [
  { principal: "ada", role: "admin" },
  { principal: "@all", role: "read" },
];
const draft: Draft = { inherit: true, grants: [{ principal: "@editors", role: "write" }] };

test("raising an inherited role adds a grant on the folder, the parents' row staying", () => {
  const { restricts, next } = changeInherited(draft, inherited, "@all", "write");
  assert.equal(restricts, false);
  assert.deepEqual(next, { inherit: true, grants: [...draft.grants, { principal: "@all", role: "write" }] });
  assert.deepEqual(changeInherited(draft, inherited, "@all", "read"), { restricts: false, next: draft });
});

test("lowering or removing an inherited role detaches, copying everyone's access first", () => {
  const lower = changeInherited(draft, inherited, "ada", "write");
  assert.equal(lower.restricts, true);
  assert.deepEqual(lower.next, {
    inherit: false,
    grants: [
      { principal: "ada", role: "write" },
      { principal: "@all", role: "read" },
      { principal: "@editors", role: "write" },
    ],
  });
  const removed = changeInherited(draft, inherited, "@all", null);
  assert.deepEqual(removed.next.grants.map((g) => g.principal), ["ada", "@editors"]);
});

test("detaching keeps the highest of inherited and own roles", () => {
  const both: Draft = { inherit: true, grants: [{ principal: "@all", role: "write" }] };
  assert.deepEqual(detach(both, inherited), { inherit: false, grants: [{ principal: "ada", role: "admin" }, { principal: "@all", role: "write" }] });
  const already: Draft = { inherit: false, grants: [] };
  assert.equal(detach(already, inherited), already);
});

test("a new grant starts one step above what the parents give, within the cap", () => {
  assert.equal(startingRole(draft, inherited, "bob", false), "read");
  assert.equal(startingRole(draft, inherited, "@all", false), "write");
  assert.equal(startingRole(draft, inherited, "ada", false), "admin");
  assert.equal(startingRole(draft, [{ principal: "agent-ci", role: "write" }], "agent-ci", true), "write");
  assert.equal(startingRole({ ...draft, inherit: false }, inherited, "@all", false), "read");
});

test("an own grant the parents already cover has no effect, until the folder detaches", () => {
  assert.equal(hasNoEffect(draft, inherited, { principal: "@all", role: "read" }), true);
  assert.equal(hasNoEffect(draft, inherited, { principal: "@all", role: "write" }), false);
  assert.equal(hasNoEffect({ ...draft, inherit: false }, inherited, { principal: "@all", role: "read" }), false);
});

test("setGrant edits in place, appends, or removes", () => {
  assert.deepEqual(setGrant(draft, "@editors", "read").grants, [{ principal: "@editors", role: "read" }]);
  assert.deepEqual(setGrant(draft, "bob", "read").grants.map((g) => g.principal), ["@editors", "bob"]);
  assert.deepEqual(setGrant(draft, "@editors", null).grants, []);
});
