import { test } from "node:test";
import assert from "node:assert/strict";
import { buildModel } from "./model.ts";
import { folderAccess } from "./folder-access.ts";

const FILES: Record<string, string> = {
  ".org/identities.yaml":
    "version: 3\nidentities:\n  root:\n    sub: user_r\n  alice:\n    sub: user_a\n  bob:\n    email: bob@acme.test\n  agent-ci:\n    type: service\n    sub: mch_ci\n",
  ".org/groups/eng.yaml": "members:\n  - alice\n",
  // root is the repository admin: admin on the root folder. It opens hr only because hr grants it too.
  ".permissions": 'version: 2\ngrants:\n  "@all": read\n  bob: write\n  root: admin\n',
  "dev/.permissions": "version: 2\ngrants:\n  alice: admin\n  bob: read\n",
  "dev/api/notes.md": "notes",
  "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  bob: read\n  root: admin\n",
  "hr/team/.permissions": "version: 2\ngrants:\n  alice: admin\n",
  "old/.permissions": "version: 2\nfiles:\n  a.md:\n    grants:\n      bob: read\n",
  "old/a.md": "a",
};
const dirs = new Set(Object.keys(FILES).flatMap((p) => p.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))));
const modelOf = (files: Record<string, string>) =>
  buildModel(
    [...[...dirs].map((path) => ({ path, type: "dir" as const })), ...Object.keys(files).map((path) => ({ path, type: "file" as const }))],
    async (p) => files[p],
  );
const model = await modelOf(FILES);

test("permissions menu: without Full access, only the person's own role is returned", () => {
  assert.deepEqual(folderAccess(model, "bob", "dev", "dir"), { kind: "view", dir: "dev", role: "write" });
  assert.deepEqual(folderAccess(model, "alice", "", "dir"), { kind: "view", dir: "", role: "read" });
  // A folder the person can't see, and someone who isn't in the directory at all.
  assert.deepEqual(folderAccess(model, "alice", "hr", "dir"), { kind: "view", dir: "hr", role: "none" });
  assert.deepEqual(folderAccess(model, "", "dev", "dir"), { kind: "view", dir: "dev", role: "none" });
});

test("permissions menu: Full access gives the folder's rules and who can be added", () => {
  const access = folderAccess(model, "alice", "dev", "dir");
  assert.ok(access.kind === "edit");
  assert.equal(access.baseText, FILES["dev/.permissions"]);
  assert.deepEqual(access.grants, [{ principal: "alice", role: "admin" }, { principal: "bob", role: "read" }]);
  assert.deepEqual(access.inherited, [{ principal: "root", role: "admin", from: "" }, { principal: "bob", role: "write", from: "" }, { principal: "@all", role: "read", from: "" }]);
  assert.equal(access.hiddenParents, false);
  assert.deepEqual([access.groups, access.people, access.services], [["@all", "@eng"], ["alice", "bob", "root"], ["agent-ci"]]);
  assert.ok(!JSON.stringify(access).includes("bob@acme.test"), "names only");
});

test("permissions menu: a file takes the access of its folder", () => {
  const access = folderAccess(model, "alice", "dev/api/notes.md", "file");
  assert.ok(access.kind === "edit");
  assert.equal(access.dir, "dev/api");
  assert.equal(access.baseText, null);
  assert.deepEqual(access.inherited.find((g) => g.principal === "bob"), { principal: "bob", role: "write", from: "" });
});

test("permissions menu: grants of a parent the person can't read are not listed", () => {
  const access = folderAccess(model, "alice", "hr/team", "dir");
  assert.ok(access.kind === "edit");
  assert.deepEqual(access.inherited, []);
  assert.equal(access.hiddenParents, true);
  // Someone who can read it sees them, and nothing from above `inherit: false`.
  const root = folderAccess(model, "root", "hr/team", "dir");
  assert.ok(root.kind === "edit");
  assert.deepEqual(root.inherited, [{ principal: "root", role: "admin", from: "hr" }, { principal: "bob", role: "read", from: "hr" }]);
});

test("permissions menu: a repository admin gets nothing inside an `inherit: false` folder that doesn't grant them", async () => {
  const closed = await modelOf({ ...FILES, "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  bob: read\n" });
  assert.deepEqual(closed.org.admins, ["root"]);
  assert.deepEqual(folderAccess(closed, "root", "hr", "dir"), { kind: "view", dir: "hr", role: "none" });
  assert.deepEqual(folderAccess(closed, "root", "hr/team", "dir"), { kind: "view", dir: "hr/team", role: "none" });
});

test("permissions menu: .org and files the web app can't rewrite are not editable", () => {
  assert.equal(folderAccess(model, "root", ".org/groups", "dir").kind, "view");
  assert.equal(folderAccess(model, "root", "old", "dir").kind, "blocked");
});
