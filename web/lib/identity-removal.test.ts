import { test } from "node:test";
import assert from "node:assert/strict";
import { resolve } from "./acl.ts";
import { previewRemoval, saveIdentityChange, type IdentityDeps } from "./identities-save.ts";
import { planRemoval } from "./identity-removal.ts";
import { lineDiff } from "./line-diff.ts";
import { buildModel } from "./model.ts";

const FILES: Record<string, string> = {
  ".org/identities.yaml":
    "version: 3\nidentities:\n  # People\n  etienne:\n    sub: user_e\n  alice:\n    email: alice@acme.test\n  bob:\n    sub: user_b\n  # CI\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n",
  ".org/groups/hr.yaml": "version: 1\nowners:\n  - alice\nmembers:\n  # lead\n  - bob\n  - alice\n",
  ".org/groups/solo.yaml": "version: 1\nmembers: [alice]\n",
  ".org/groups/dev.yaml": "version: 1\nmembers:\n  - bob\n",
  ".permissions": 'version: 2\ngrants:\n  "@all": read\n  etienne: admin\n', // etienne is the repository admin
  "dev/.permissions": 'version: 2\n# Developers\ngrants:\n  "@dev": write\n  "alice": admin\n  "alice.b": read\n',
  "users/alice/.permissions": 'version: 2\ninherit: false\ngrants:\n  "alice": admin\n  bob: admin\n',
  "users/alice/notes.md": "alice was here",
};
const modelOf = (files: Record<string, string>) => buildModel(Object.keys(files).map((path) => ({ path, type: "file" as const })), async (p) => files[p]);
const plan = async (files: Record<string, string>, name: string) =>
  planRemoval(async (p) => files[p], { path: ".org/identities.yaml", text: files[".org/identities.yaml"] }, await modelOf(files), name);

function applied(files: Record<string, string>, edit: { files: { path: string; text: string | null }[] }) {
  const out = { ...files };
  for (const f of edit.files) {
    if (f.text === null) delete out[f.path];
    else out[f.path] = f.text;
  }
  return out;
}

test("one commit clears the directory, groups, grants and ownership, and nothing else", async () => {
  const p = await plan(FILES, "alice");
  assert.deepEqual(p.summary, { name: "alice", service: false, groups: ["hr", "solo"], emptied: ["solo"], folders: ["dev", "users/alice"], services: ["agent-ci"] });
  const after = applied(FILES, p.edit);
  assert.equal(after[".org/identities.yaml"], FILES[".org/identities.yaml"].replace("  alice:\n    email: alice@acme.test\n", "").replace("    owner: alice\n", ""));
  assert.equal(after[".org/groups/hr.yaml"], "version: 1\nmembers:\n  # lead\n  - bob\n");
  assert.equal(after[".org/groups/solo.yaml"], "version: 1\nmembers: []\n");
  assert.equal(after["dev/.permissions"], FILES["dev/.permissions"].replace('  "alice": admin\n', "")); // alice.b is someone else
  assert.equal(after["users/alice/.permissions"], "version: 2\ninherit: false\ngrants:\n  bob: admin\n");
  assert.equal(after["users/alice/notes.md"], FILES["users/alice/notes.md"]);
  assert.equal(p.edit.files.some((f) => f.path === ".permissions" || f.path === ".org/groups/dev.yaml"), false);

  const m = await modelOf(after);
  assert.deepEqual(Object.values(m.perms).flatMap((x) => x.errors), []);
  for (const dir of ["dev", "users/alice"]) assert.equal(resolve(m, "bob", dir, "dir").role, dir === "dev" ? "write" : "admin");
});

test("the last Full access of a folder that doesn't inherit can't be removed", async () => {
  const files = { ...FILES, "users/alice/.permissions": 'version: 2\ninherit: false\ngrants:\n  "alice": admin\n  bob: read\n' };
  await assert.rejects(plan(files, "alice"), (e: unknown) => (e as { code?: string; message?: string }).code === "last_admin" && /users\/alice/.test((e as Error).message));
  const { deps, commits } = repo(files);
  const out = await previewRemoval(deps, { name: "alice", caller: etienne });
  assert.deepEqual([!out.ok && out.status, !out.ok && out.error], [409, "last_admin"]);
  assert.equal(commits.length, 0);
});

test("a group file only naming them as owner loses the owners key, which the gateway refuses", async () => {
  const files = { ...FILES, ".org/groups/ops.yaml": "version: 1\n# Who runs prod\nowners:\n  - alice\n  - bob\nmembers:\n  - bob\n" };
  const p = await plan(files, "alice");
  assert.ok(p.summary.groups.includes("ops"));
  assert.equal(applied(files, p.edit)[".org/groups/ops.yaml"], "version: 1\n# Who runs prod\nmembers:\n  - bob\n");
  // Files that don't name them are left alone, owners included.
  const dev = { ...FILES, ".org/groups/dev.yaml": "version: 1\nowners: [bob]\nmembers:\n  - bob\n" };
  assert.equal((await plan(dev, "alice")).edit.files.some((f) => f.path === ".org/groups/dev.yaml"), false);
});

test("emptying the only admin group of a folder that doesn't inherit is refused", async () => {
  const files = { ...FILES, ".org/groups/lead.yaml": "version: 1\nmembers: [alice]\n", "vault/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@lead": admin\n', "vault/a.md": "" };
  await assert.rejects(plan(files, "alice"), (e: unknown) => (e as { code?: string }).code === "last_admin" && /vault/.test((e as Error).message));
  // Another admin there, or a group that keeps members, lets the removal through.
  await plan({ ...files, "vault/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@lead": admin\n  bob: admin\n' }, "alice");
  await plan({ ...files, ".org/groups/lead.yaml": "version: 1\nmembers: [alice, bob]\n" }, "alice");
  // A person who shares the emptied group's name still holds their own grant.
  await plan({ ...files, "vault/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@lead": admin\n  lead: admin\n' }, "alice");
});

test("per-file grants are cleared too, the rest of files: is kept", async () => {
  const text = 'version: 2\ngrants:\n  "@dev": write\nfiles:\n  # secret\n  "a.md":\n    inherit: false\n    grants:\n      alice: read\n      bob: read\n';
  const p = await plan({ ...FILES, "x/.permissions": text, "x/a.md": "" }, "alice");
  assert.equal(p.edit.files.find((f) => f.path === "x/.permissions")!.text, text.replace("      alice: read\n", ""));
});

test("removing a service account clears its grants", async () => {
  const p = await plan({ ...FILES, "ci/.permissions": "version: 2\ngrants:\n  agent-ci: write\n" }, "agent-ci");
  assert.deepEqual([p.summary.service, p.summary.folders], [true, ["ci"]]);
});

const etienne = { sub: "user_e", emails: [] };
function repo(files: Record<string, string>) {
  const commits: { path: string }[][] = [];
  const deps: IdentityDeps = {
    loadHead: async () => ({ sha: "h1", model: await modelOf(files) }),
    readText: async (_sha, p) => files[p],
    headSha: async () => "h1",
    createCommit: async (_parent, change) => (commits.push(change.files), { sha: "c1" }),
    compareAndSwap: async () => {},
    statusOf: (e) => ((e as { status?: number }).status ?? null),
  };
  return { deps, commits };
}

test("only a repository admin gets the diff, with the same answer whether the name exists", async () => {
  const { deps } = repo(FILES);
  for (const caller of [{ sub: "user_b", emails: [] }, { sub: "user_a", emails: ["alice@acme.test"] }, { sub: "user_z", emails: [] }]) {
    const known = await previewRemoval(deps, { name: "alice", caller });
    assert.equal(!known.ok && known.status, 403);
    assert.doesNotMatch(JSON.stringify(known), /alice|dev|solo/);
    assert.deepEqual(await previewRemoval(deps, { name: "nobody", caller }), known);
  }
});

test("commits exactly what was reviewed, and nothing once the result would differ", async () => {
  const files = { ...FILES };
  const { deps, commits } = repo(files);
  const out = await previewRemoval(deps, { name: "alice", caller: etienne });
  assert.ok(out.ok);
  const change = { action: "remove" as const, name: "alice", digest: out.preview.digest };

  files["new/.permissions"] = "version: 2\ngrants:\n  alice: read\n"; // a grant added since
  const stale = await saveIdentityChange(deps, { change, caller: etienne });
  assert.deepEqual([!stale.ok && stale.error, commits.length], ["changed", 0]);

  delete files["new/.permissions"];
  files["unrelated.md"] = "hello"; // doesn't change the result
  assert.equal((await saveIdentityChange(deps, { change, caller: etienne })).ok, true);
  assert.deepEqual(commits[0].map((f) => f.path).sort(), out.preview.files.map((f) => f.path).sort());
});

test("the diff shows changed lines with their context", () => {
  const before = "a\nb\nc\nd\ne\nf\ng\nh\n";
  assert.deepEqual(
    lineDiff(before, "a\nb\nc\nd\ne\nF\ng\nh\n", 1).map((l) => l.kind[0] + l.text),
    ["g", "se", "df", "aF", "sg", "g"],
  );
  assert.deepEqual(lineDiff(before, before), []);
});

test("the last repository admin can't be removed; another one can, with their root grant", async () => {
  const { deps, commits } = repo(FILES);
  const last = await previewRemoval(deps, { name: "etienne", caller: etienne });
  assert.deepEqual([!last.ok && last.status, !last.ok && last.error], [409, "last_admin"]);
  assert.equal(commits.length, 0);
  await assert.rejects(plan(FILES, "etienne"), (e: unknown) => (e as { code?: string }).code === "last_admin");
  // With a second admin, etienne can go, and their root grant goes with them.
  const two = { ...FILES, ".permissions": FILES[".permissions"] + "  bob: admin\n" };
  const p = await plan(two, "etienne");
  const after = applied(two, p.edit);
  assert.doesNotMatch(after[".permissions"], /etienne/);
  assert.deepEqual((await modelOf(after)).org.admins, ["bob"]);
});
