import { test } from "node:test";
import assert from "node:assert/strict";
import { blockedReason, classifyPushFailure, commitMessage, droppedKeys, EditError, parseDesired, renderPermissions } from "./permissions-edit.ts";

const org = { admins: ["etienne"], groups: { dev: ["alice", "bob"] } };

test("renderPermissions keeps comments and order, changes roles, adds and removes grants", () => {
  const old = `version: 2\n# The dev team\ngrants:\n  "@dev": write # team\n  "alice": admin\n  "bob": read\n`;
  const text = renderPermissions(old, {
    inherit: true,
    grants: [
      { principal: "@dev", role: "write" },
      { principal: "alice", role: "write" },
      { principal: "carole", role: "read" },
    ],
  });
  // Below the root, inherit is always written out (the gateway refuses a file without it).
  assert.equal(text, `version: 2\ninherit: true\n# The dev team\ngrants:\n  "@dev": write # team\n  "alice": write\n  "carole": read\n`);
});

test("renderPermissions creates a file and writes inherit: false and an empty grants map", () => {
  assert.equal(renderPermissions(null, { inherit: false, grants: [] }), "version: 2\ninherit: false\ngrants: {}\n");
  assert.equal(renderPermissions(null, { inherit: true, grants: [{ principal: "@all", role: "read" }] }), 'version: 2\ninherit: true\ngrants:\n  "@all": read\n');
  // The root has nothing to inherit from: no key unless it was there.
  assert.equal(renderPermissions(null, { inherit: true, grants: [{ principal: "@all", role: "read" }] }, true), 'version: 2\ngrants:\n  "@all": read\n');
});

test("renderPermissions removes keys without effect and refuses files:", () => {
  const old = "version: 2\n# PR only\npush_mode: pr\ngrants:\n  \"@dev\": write\n";
  assert.deepEqual(droppedKeys(old), ["push_mode"]);
  const text = renderPermissions(old, { inherit: true, grants: [{ principal: "@dev", role: "write" }] });
  assert.doesNotMatch(text, /push_mode/);
  assert.match(blockedReason('version: 2\nfiles:\n  "a.md":\n    inherit: false\n') ?? "", /files:/);
  assert.throws(() => renderPermissions('version: 2\nfiles:\n  "a.md": {}\n', { inherit: true, grants: [] }), EditError);
});

test("renderPermissions reports no change", () => {
  const old = 'version: 2\ninherit: true\ngrants:\n  "@dev": write\n';
  assert.throws(() => renderPermissions(old, { inherit: true, grants: [{ principal: "@dev", role: "write" }] }), /Nothing changed/);
  const root = 'version: 2\ngrants:\n  "@dev": write\n';
  assert.throws(() => renderPermissions(root, { inherit: true, grants: [{ principal: "@dev", role: "write" }] }, true), /Nothing changed/);
  // A folder's file without the key gets it written: that is a change.
  assert.match(renderPermissions(root, { inherit: true, grants: [{ principal: "@dev", role: "write" }] }), /^version: 2\ninherit: true\n/);
});

test("parseDesired validates principals and roles", () => {
  assert.deepEqual(parseDesired({ inherit: true, grants: [{ principal: "@dev", role: "read" }] }, org).grants, [{ principal: "@dev", role: "read" }]);
  assert.throws(() => parseDesired({ inherit: true, grants: [{ principal: "@ghost", role: "read" }] }, org), /Unknown group/);
  assert.throws(() => parseDesired({ inherit: true, grants: [{ principal: "Bob", role: "read" }] }, org), /Invalid name/);
  assert.throws(() => parseDesired({ inherit: true, grants: [{ principal: "agent-ci", role: "read" }] }, org), /reserved/);
  // A service account of the directory can be given access like anyone else.
  const withAgent = { ...org, directory: [{ name: "agent-ci", type: "service" as const }] };
  assert.deepEqual(parseDesired({ inherit: true, grants: [{ principal: "agent-ci", role: "read" }] }, withAgent).grants, [{ principal: "agent-ci", role: "read" }]);
  // Never admin: the gateway refuses such a file.
  assert.throws(() => parseDesired({ inherit: true, grants: [{ principal: "agent-ci", role: "admin" }] }, withAgent), /can't have Full access/);
  assert.throws(() => parseDesired({ inherit: true, grants: [{ principal: "bob", role: "owner" }] }, org), /Malformed/);
  assert.throws(() => parseDesired({ inherit: "no", grants: [] }, org), /Malformed/);
});

test("commitMessage lists the changes in plain language", () => {
  const msg = commitMessage(
    "dev/.permissions",
    { inherit: true, grants: [{ principal: "alice", role: "admin" }, { principal: "bob", role: "read" }] },
    { inherit: false, grants: [{ principal: "alice", role: "write" }, { principal: "@dev", role: "read" }] },
    "etienne",
  );
  assert.match(msg, /^chore\(permissions\): update dev\/\.permissions\n/);
  assert.match(msg, /- alice: Full access → Can edit/);
  assert.match(msg, /- add @dev: Can view/);
  assert.match(msg, /- remove bob/);
  assert.match(msg, /stop inheriting/);
});

test("classifyPushFailure", () => {
  assert.equal(classifyPushFailure(409, "dev/.permissions does not match 1234"), "conflict");
  assert.equal(classifyPushFailure(409, "Repository rule violations found\n\nChanges must be made through a pull request."), "protected");
  assert.equal(classifyPushFailure(422, "Protected branch update failed for refs/heads/main."), "protected");
  assert.equal(classifyPushFailure(403, "Resource not accessible by integration"), "no_write");
  assert.equal(classifyPushFailure(403, "API rate limit exceeded"), "unavailable");
  assert.equal(classifyPushFailure(404, "Not Found"), "not_found");
  assert.equal(classifyPushFailure(502, "Bad gateway"), "unavailable");
});
