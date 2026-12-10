// DEMO_REPO=<copie locale du dépôt de démonstration> node --test lib/acl.test.ts
// Sans DEMO_REPO (CI de web/, aucun accès réseau), ces tests sont sautés.
import { test as nodeTest } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { directoryName, resolve, visibilityMap, knownUsers } from "./acl.ts";
import { buildModel } from "./model.ts";

const ROOT = process.env.DEMO_REPO ?? "";
const test = (name: string, fn: () => void | Promise<void>) => nodeTest(name, { skip: ROOT ? false : "DEMO_REPO absent" }, fn);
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

test("aucune erreur de parsing", () => {
  for (const p of Object.values(model.perms)) assert.deepEqual(p.errors, [], p.path);
});
test("héritage simple : @all lit dev/", () => {
  assert.equal(role("julien", "dev/stack.md"), "read");
  assert.equal(role("bob", "dev/stack.md"), "write");
  assert.equal(role("alice", "dev", "dir"), "admin");
});
test("files: inherit false restreint la grille", () => {
  assert.equal(role("claire", "rh/politique-rh.md"), "write");
  assert.equal(role("claire", "rh/grille-salaires.md"), "none");
  assert.equal(role("carole", "rh/grille-salaires.md"), "admin");
});
test("files: inherit true élargit (managers en write via PR)", () => {
  const r = resolve(model, "julien", "rh/politique-rh.md", "file");
  assert.equal(r.role, "write");
  assert.equal(r.pushMode, "pr");
});
test("sous-dossier caché et fichier partagé seul", () => {
  const v = visibilityMap(model, "claire");
  assert.equal(v.get("rh/confidentiel")!.vis, "hidden");
  const j = visibilityMap(model, "julien");
  assert.equal(j.get("direction")!.vis, "traverse");
  assert.equal(j.get("direction/annonce-reorg.md")!.vis, "full");
  assert.equal(j.get("direction/strategie-2027.md")!.vis, "hidden");
  assert.equal(j.get("direction/.permissions")!.vis, "hidden");
});
test("super-admin voit tout", () => {
  assert.equal(role("etienne", "users/alice/notes.md"), "admin");
  assert.equal(role("bob", "users/alice/notes.md"), "none");
});
test("trace explain avec numéros de ligne", () => {
  const r = resolve(model, "claire", "rh/grille-salaires.md", "file");
  const reset = r.steps.find((s) => s.kind === "reset")!;
  assert.equal(reset.source, "rh/.permissions");
  assert.equal(reset.line, 11);
});
test("utilisateurs connus", () => {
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
