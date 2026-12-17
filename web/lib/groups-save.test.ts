import { test } from "node:test";
import assert from "node:assert/strict";
import type { IdentityDeps } from "./identities-save.ts";
import { groupRows, readsRules, withGroupsFolder } from "./groups.ts";
import { findNode, visibleTree } from "./reader.ts";
import { parseGroupRequest, planGroupChange, previewGroupChange, saveGroupChange } from "./groups-save.ts";
import { buildModel } from "./model.ts";

const FILES: Record<string, string> = {
  ".org/identities.yaml":
    "version: 3\nidentities:\n  etienne:\n    sub: user_e\n  alice:\n    sub: user_a\n  bob:\n    sub: user_b\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n",
  ".org/groups/dev.yaml": "version: 1\n# The developers\nowners:\n  - alice\nmembers:\n  - alice\n  - bob\n",
  ".org/groups/ops.yaml": "version: 1\nmembers: [etienne]\n",
  ".org/groups/idle.yml": "version: 1\nmembers: []\n",
  ".permissions": 'version: 2\ngrants:\n  "@all": read\n  "@ops": admin\n',
  "src/.permissions": 'version: 2\ninherit: true\ngrants:\n  "@dev": write\n',
  "src/a.md": "",
  "vault/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@dev": admin\n',
  "vault/b.md": "",
};
const modelOf = (files: Record<string, string>) => buildModel(Object.keys(files).map((path) => ({ path, type: "file" as const })), async (p) => files[p]);
const plan = async (files: Record<string, string>, body: unknown) => planGroupChange(async (p) => files[p], await modelOf(files), parseGroupRequest(body));
const code = (c: string) => (e: unknown) => (e as { code?: string }).code === c;

const etienne = { sub: "user_e", emails: [] };
function repo(files: Record<string, string>) {
  const commits: { path: string; text: string | null }[][] = [];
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

test("an update keeps comments, writes the members and drops owners", async () => {
  const p = await plan(FILES, { action: "update", name: "dev", members: ["bob", "etienne"] });
  assert.deepEqual(p.files, [{ path: ".org/groups/dev.yaml", text: "version: 1\n# The developers\nmembers:\n  - bob\n  - etienne\n" }]);
  assert.equal(p.message, "Update group @dev\n\n- add: etienne\n- remove: alice\n- drop owners: it has no effect, only repository admins change .org/");
});

test("a new group is a new file; an existing .yml file is edited in place", async () => {
  const p = await plan(FILES, { action: "create", name: "design", members: ["alice"] });
  assert.deepEqual(p.files, [{ path: ".org/groups/design.yaml", text: "version: 1\nmembers:\n  - alice\n" }]);
  assert.deepEqual(p.changes[0].before, null);
  const yml = await plan(FILES, { action: "update", name: "idle", members: ["bob"] });
  assert.equal(yml.files[0].path, ".org/groups/idle.yml");
  await assert.rejects(plan(FILES, { action: "create", name: "dev", members: [] }), code("exists"));
  await assert.rejects(plan(FILES, { action: "update", name: "nope", members: [] }), code("not_found"));
});

test("names and members follow the gateway's rules", async () => {
  assert.throws(() => parseGroupRequest({ action: "create", name: "all", members: [] }), code("invalid"));
  assert.throws(() => parseGroupRequest({ action: "create", name: "Dev_Team", members: [] }), code("invalid"));
  assert.throws(() => parseGroupRequest({ action: "create", name: "x", members: ["@ops"] }), code("invalid"));
  await assert.rejects(plan(FILES, { action: "update", name: "dev", members: ["zoe"] }), (e: unknown) => code("invalid")(e) && /zoe isn't in the directory/.test((e as Error).message));
  await assert.rejects(plan(FILES, { action: "update", name: "ops", members: ["etienne"] }), (e: unknown) => /Nothing to commit/.test((e as Error).message));
});

test("a group with Full access can't hold a service account", async () => {
  await assert.rejects(plan(FILES, { action: "update", name: "dev", members: ["alice", "agent-ci"] }), (e: unknown) => /agent-ci/.test((e as Error).message));
  await plan(FILES, { action: "update", name: "idle", members: ["agent-ci"] });
});

test("nobody is left without a way in", async () => {
  // @ops holds the only root admin grant.
  await assert.rejects(plan(FILES, { action: "update", name: "ops", members: [] }), code("last_admin"));
  // @dev is the only Full access of vault/, which doesn't inherit.
  await assert.rejects(plan(FILES, { action: "update", name: "dev", members: [] }), code("last_admin"));
  await plan({ ...FILES, "vault/.permissions": 'version: 2\ninherit: false\ngrants:\n  "@dev": admin\n  etienne: admin\n' }, { action: "update", name: "dev", members: [] });
});

test("a group still used by rules can't be deleted, and the error names no folder", async () => {
  await assert.rejects(plan(FILES, { action: "delete", name: "dev" }), (e: unknown) => code("invalid")(e) && !/src|vault/.test((e as Error).message));
  const p = await plan(FILES, { action: "delete", name: "idle" });
  assert.deepEqual(p.files, [{ path: ".org/groups/idle.yml", text: null }]);
});

test("a member who isn't a repository admin gets no diff and commits nothing", async () => {
  const { deps, commits } = repo(FILES);
  for (const caller of [{ sub: "user_a", emails: [] }, { sub: "user_z", emails: [] }]) {
    const out = await previewGroupChange(deps, { change: parseGroupRequest({ action: "update", name: "dev", members: ["bob"] }), caller });
    assert.equal(!out.ok && out.status, 403);
    assert.doesNotMatch(JSON.stringify(out), /bob|alice|dev\.yaml|src|vault/);
    const save = await saveGroupChange(deps, { change: parseGroupRequest({ action: "update", name: "dev", members: ["bob"] }), caller, digest: "0".repeat(64) });
    assert.equal(!save.ok && save.status, 403);
  }
  assert.equal(commits.length, 0);
});

test("commits exactly what was reviewed, and nothing once the result would differ", async () => {
  const files = { ...FILES };
  const { deps, commits } = repo(files);
  const change = parseGroupRequest({ action: "update", name: "dev", members: ["alice", "bob", "etienne"] });
  const preview = await previewGroupChange(deps, { change, caller: etienne });
  assert.ok(preview.ok);
  files[".org/groups/dev.yaml"] = "version: 1\nmembers:\n  - alice\n"; // someone pushed meanwhile
  const stale = await saveGroupChange(deps, { change, caller: etienne, digest: preview.preview.digest });
  assert.deepEqual([!stale.ok && stale.error, commits.length], ["changed", 0]);
  const fresh = await previewGroupChange(deps, { change, caller: etienne });
  assert.ok(fresh.ok);
  const saved = await saveGroupChange(deps, { change, caller: etienne, digest: fresh.preview.digest });
  assert.ok(saved.ok);
  assert.deepEqual(commits, [[{ path: ".org/groups/dev.yaml", text: "version: 1\nmembers:\n  - alice\n  - bob\n  - etienne\n" }]]);
});

test("rows list @all first and only grants on folders the reader can open", async () => {
  const rows = groupRows(await modelOf(FILES), (dir) => dir !== "vault");
  assert.deepEqual(rows.map((r) => r.name), ["all", "dev", "idle", "ops"]);
  assert.deepEqual(rows[0].members, ["etienne", "alice", "bob", "agent-ci"]);
  const dev = rows.find((r) => r.name === "dev")!;
  assert.deepEqual([dev.grants, dev.hiddenGrants], [[{ dir: "src", role: "write" }], true]);
});

test("the reader offers .org/groups to whoever sees .org, even before the first group", async () => {
  const files = { ".org/identities.yaml": FILES[".org/identities.yaml"], ".permissions": 'version: 2\ngrants:\n  etienne: admin\n', "a.md": "" };
  // As GitHub lists them: folders are entries too.
  const treeOf = (f: Record<string, string>) =>
    buildModel([{ path: ".org", type: "dir" as const }, ...Object.keys(f).map((path) => ({ path, type: "file" as const }))], async (p) => f[p]);
  const model = await treeOf(files);
  const org = (name: string) => withGroupsFolder(visibleTree(model, name)).children!.find((c) => c.path === ".org");
  assert.deepEqual(org("etienne")!.children!.map((c) => [c.path, c.type]), [[".org/groups", "dir"], [".org/identities.yaml", "file"]]);
  // Nothing added for someone who can't see .org, and nothing doubled where groups exist.
  assert.equal(org("alice"), undefined);
  const withGroups = withGroupsFolder(visibleTree(await treeOf(FILES), "etienne"));
  assert.equal(withGroups.children!.find((c) => c.path === ".org")!.children!.filter((c) => c.path === ".org/groups").length, 1);
});

test("a folder seen only on the way to a shared one doesn't show its grants", async () => {
  // vault/ only opens to @dev, not to etienne (a repository admin), but vault/shared/ is shared with him:
  // vault/ appears in his tree to reach it.
  const files: Record<string, string> = {
    ...FILES,
    "vault/shared/.permissions": "version: 2\ninherit: false\ngrants:\n  etienne: admin\n",
    "vault/shared/c.md": "",
  };
  const model = await buildModel(
    [{ path: "vault", type: "dir" as const }, { path: "vault/shared", type: "dir" as const }, ...Object.keys(files).map((path) => ({ path, type: "file" as const }))],
    async (p) => files[p],
  );
  assert.equal(findNode(visibleTree(model, "etienne"), "vault")?.type, "dir"); // traverse only
  const dev = groupRows(model, readsRules(model, "etienne")).find((r) => r.name === "dev")!;
  assert.deepEqual([dev.grants, dev.hiddenGrants], [[{ dir: "src", role: "write" }], true]);
});
