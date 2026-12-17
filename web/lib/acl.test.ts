// DEMO_REPO=<local checkout of demo repo> node --test lib/acl.test.ts
// Without DEMO_REPO (web/ CI, no network access), these tests are skipped.
import { test as nodeTest } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { directoryName, resolve, visibilityMap, knownUsers } from "./acl.ts";
import { buildModel } from "./model.ts";

const ROOT = process.env.DEMO_REPO ?? "";
const test = (name: string, fn: () => void | Promise<void>) => nodeTest(name, { skip: ROOT ? false : "DEMO_REPO not set" }, fn);
function walk(dir: string, rel = ""): { path: string; type: "file" | "dir" }[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    if (e.name === ".git") return [];
    const p = rel ? `${rel}/${e.name}` : e.name;
    return e.isDirectory() ? [{ path: p, type: "dir" as const }, ...walk(path.join(dir, e.name), p)] : [{ path: p, type: "file" as const }];
  });
}
const model = ROOT
  ? await buildModel(walk(ROOT), async (p) => fs.readFileSync(path.join(ROOT, p), "utf8"))
  : await buildModel([], async () => "");
const role = (u: string, p: string, t: "file" | "dir" = "file") => resolve(model, u, p, t).role;

test("no parse errors", () => {
  for (const p of Object.values(model.perms)) assert.deepEqual(p.errors, [], p.path);
});
test("simple inheritance: @all reads dev/", () => {
  assert.equal(role("julien", "dev/stack.md"), "read");
  assert.equal(role("bob", "dev/stack.md"), "write");
  assert.equal(role("alice", "dev", "dir"), "admin");
});
test("files: inherit false restricts salary grid", () => {
  assert.equal(role("claire", "rh/politique-rh.md"), "write");
  assert.equal(role("claire", "rh/grille-salaires.md"), "none");
  assert.equal(role("carole", "rh/grille-salaires.md"), "admin");
});
test("files: inherit true widens (managers write via PR)", () => {
  const r = resolve(model, "julien", "rh/politique-rh.md", "file");
  assert.equal(r.role, "write");
  assert.equal(r.pushMode, "pr");
});
test("hidden subfolder and single shared file", () => {
  const v = visibilityMap(model, "claire");
  assert.equal(v.get("rh/confidentiel")!.vis, "hidden");
  const j = visibilityMap(model, "julien");
  assert.equal(j.get("direction")!.vis, "traverse");
  assert.equal(j.get("direction/annonce-reorg.md")!.vis, "full");
  assert.equal(j.get("direction/strategie-2027.md")!.vis, "hidden");
  assert.equal(j.get("direction/.permissions")!.vis, "hidden");
});
test("a repository admin doesn't see inside an inherit: false folder that doesn't grant them", () => {
  assert.equal(role("etienne", "users/alice/notes.md"), "none");
  assert.equal(role("bob", "users/alice/notes.md"), "none");
});
test("explain trace with line numbers", () => {
  const r = resolve(model, "claire", "rh/grille-salaires.md", "file");
  const reset = r.steps.find((s) => s.kind === "reset")!;
  assert.equal(reset.source, "rh/.permissions");
  assert.equal(reset.line, 11);
});
test("known users", () => {
  assert.deepEqual(knownUsers(model), ["alice", "bob", "carole", "claire", "etienne", "julien"]);
});

nodeTest("directoryName: sub binding first, then a pending email binding", () => {
  const org = {
    admins: [],
    groups: {},
    directory: [
      { name: "etienne", sub: "user_1" },
      { name: "alice", email: "Alice@acme.test" },
      { name: "bob", sub: "user_2", email: "bob@acme.test" },
    ],
  };
  assert.equal(directoryName(org, "user_1", []), "etienne");
  assert.equal(directoryName(org, "user_9", ["alice@acme.test"]), "alice");
  // An entry already bound to a sub is never claimed by email.
  assert.equal(directoryName(org, "user_9", ["bob@acme.test"]), null);
});

nodeTest("directoryName refuses a reassigned email once the old subject is bound", () => {
  const org = {
    admins: [],
    groups: {},
    directory: [{ name: "alice", sub: "user_old", email: "alice@acme.test" }],
  };
  assert.equal(directoryName(org, "user_new", ["alice@acme.test"]), null);
});

nodeTest("directoryName isolates subjects and pending emails by issuer", () => {
  const org = {
    admins: [],
    groups: {},
    directory: [
      { name: "alice", iss: "https://issuer-a.example/", sub: "same-sub" },
      { name: "pending", iss: "https://issuer-a.example", email: "pending@acme.test" },
    ],
  };
  assert.equal(directoryName(org, "same-sub", [], "https://issuer-b.example"), null);
  assert.equal(directoryName(org, "same-sub", [], "https://issuer-a.example/"), "alice");
  assert.equal(directoryName(org, "other-sub", ["pending@acme.test"], "https://issuer-b.example"), null);
  assert.equal(directoryName(org, "other-sub", ["pending@acme.test"], "https://issuer-a.example/"), "pending");
});

nodeTest("directoryName fails closed without an issuer for bound entries and keeps legacy entries compatible", () => {
  const org = {
    admins: [],
    groups: {},
    directory: [
      { name: "bound", iss: "https://issuer-a.example", sub: "same-sub" },
      { name: "legacy", sub: "legacy-sub" },
    ],
  };
  assert.equal(directoryName(org, "same-sub", []), null);
  assert.equal(directoryName(org, "same-sub", [], ""), null);
  // Entries without `iss` preserve legacy behavior, matching the gateway's `issuer_matches` rule.
  assert.equal(directoryName(org, "legacy-sub", [], "https://issuer-b.example"), "legacy");
});

nodeTest("ACL parity fixture: built-in @all and absent users", async () => {
  const fixture = path.join(import.meta.dirname, "../../server/crates/acl/tests/fixtures/acl-parity");
  const entries = walk(fixture);
  const model = await buildModel(entries, async (p) => fs.readFileSync(path.join(fixture, p), "utf8"));
  assert.equal(resolve(model, "alice", "visible/readme.md", "file").role, "write");
  assert.equal(resolve(model, "alice", "visible/secret.md", "file").role, "admin");
  assert.equal(resolve(model, "bob", "visible/readme.md", "file").role, "none");
  // `admin` carries only the legacy `admin: true` directory flag: no repository admin, no right
  // beyond the rules (same as server/crates/acl/tests/compile.rs, shared_web_parity_fixture).
  assert.deepEqual(model.org.admins, []);
  assert.equal(resolve(model, "admin", "visible/secret.md", "file").role, "none");
  assert.equal(resolve(model, "mallory", "hidden.md", "file").role, "read");
  assert.equal(resolve(model, "mallory", "visible/readme.md", "file").role, "none");
  assert.equal(resolve(model, "", "visible", "dir").role, "none");
  assert.equal(resolve(model, "", "hidden.md", "file").role, "none");
});
