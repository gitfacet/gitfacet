import { test } from "node:test";
import assert from "node:assert/strict";
import { RequestCookies } from "next/dist/server/web/spec-extension/cookies.js";
import { buildModel } from "./model.ts";
import { resolve } from "./acl.ts";
import { canReadFile, findNode, pageNode, visibleTree } from "./reader.ts";
import { contextAs, folderRoles, viewAsChoice, viewAsCookie, viewAsState, VIEW_AS_COOKIE, type OkContext } from "./view-as.ts";

const FILES: Record<string, string> = {
  ".org/identities.yaml":
    "version: 3\nidentities:\n  root:\n    sub: user_r\n  alice:\n    sub: user_a\n  bob:\n    sub: user_b\n  nora:\n    sub: user_n\n  agent-ci:\n    type: service\n",
  ".org/groups/eng.yaml": "version: 1\nmembers:\n  - alice\n",
  ".permissions": 'version: 2\ngrants:\n  "@eng": read\n  bob: read\n  root: admin\n',
  "README.md": "# Acme",
  "dev/.permissions": 'version: 2\ninherit: false\ngrants:\n  root: admin\n  "@eng": write\n',
  "dev/stack.md": "stack",
  // Closed to root, the repository admin.
  "hr/.permissions": "version: 2\ninherit: false\ngrants:\n  bob: admin\n",
  "hr/salaries.md": "secret",
  // Reopened to root below: root can't read hr/.permissions, so bob's or alice's rights here are unknown.
  "hr/open/.permissions": "version: 2\ngrants:\n  root: read\n",
  "hr/open/faq.md": "faq",
  // Starts over: everything that decides it is readable by root.
  "hr/jobs/.permissions": 'version: 2\ninherit: false\ngrants:\n  root: read\n  "@eng": read\n',
  "hr/jobs/list.md": "jobs",
};

/** What the gateway sends `me`: their own entries, roles and readable rules, nothing else. */
async function facet(me: string, extra: Record<string, string> = {}, branch = "main"): Promise<OkContext> {
  const files = { ...FILES, ...extra };
  const dirs = new Set(Object.keys(files).flatMap((p) => p.split("/").slice(0, -1).map((_, i, a) => a.slice(0, i + 1).join("/"))));
  const all = await buildModel(
    [...[...dirs].map((path) => ({ path, type: "dir" as const })), ...Object.keys(files).map((path) => ({ path, type: "file" as const }))],
    async (p) => files[p],
  );
  const tree = visibleTree(all, me);
  const entries = all.entries.filter((e) => e.path !== "" && findNode(tree, e.path));
  const model = await buildModel(entries, async (p) => (branch === "main" ? files[p] : ""));
  const facetRoles = Object.fromEntries(
    [{ path: "", type: "dir" as const }, ...entries].map((e) => [e.path, resolve(all, me, e.path, e.type).role]).filter(([, role]) => role !== "none"),
  );
  return {
    kind: "ok",
    workspace: { slug: "acme", name: "Acme" },
    record: { id: "repo-1", workspaceId: "ws", installationId: 1, githubRepo: "acme/repo", githubRepoId: 1, defaultBranch: "main", private: true, enabled: true },
    source: { caller: me },
    branch,
    sha: "a".repeat(40),
    model,
    me,
    facetRoles,
    isRepoAdmin: all.org.admins.includes(me),
    tree,
  };
}
const reads = (ctx: OkContext, path: string) => pageNode(ctx.tree, ctx.model, ctx.me ?? "", path, ctx.facetRoles) !== null;
const chosen = (name: string) => `repo-1:${name}`;

test("view as is only for a workspace admin who administers the repository", async () => {
  const root = await facet("root");
  assert.deepEqual(viewAsState(root, true, undefined), { repoId: "repo-1", me: "root", people: ["alice", "bob", "nora"], services: ["agent-ci"], current: null });
  assert.equal(viewAsState(root, true, chosen("alice"))?.current, "alice");
  // A forged cookie gives a member, or an admin without the repository's rules, nothing.
  assert.equal(viewAsState(root, false, chosen("alice")), null);
  assert.equal(viewAsState(await facet("alice"), true, chosen("root")), null);
  assert.equal(viewAsState({ ...root, me: null }, true, chosen("alice")), null);
  // Names outside the directory, and choices made in another repository, are ignored.
  assert.equal(viewAsState(root, true, chosen("mallory"))?.current, null);
  assert.equal(viewAsState(root, true, "repo-2:alice")?.current, null);
});

test("view as shows what the person can read", async () => {
  const root = await facet("root");
  const alice = contextAs(root, root, "alice");
  assert.ok(reads(alice, "README.md"));
  assert.ok(reads(alice, "dev/stack.md"));
  assert.equal(alice.facetRoles!["dev"], "write");
  const bob = contextAs(root, root, "bob");
  assert.ok(reads(bob, "README.md"));
  assert.equal(reads(bob, "dev"), false);
  assert.equal(reads(bob, "dev/stack.md"), false);
  assert.equal(canReadFile(bob.model, "bob", "dev/stack.md", bob.facetRoles), false);
  assert.equal(bob.isRepoAdmin, false);
});

test("a person without rights sees nothing", async () => {
  const root = await facet("root");
  const nora = contextAs(root, root, "nora");
  assert.equal(nora.tree.children!.length, 0);
  for (const path of Object.keys(FILES)) assert.equal(reads(nora, path), false, path);
});

test("view as never widens what the admin reads", async () => {
  const root = await facet("root");
  const bob = contextAs(root, root, "bob");
  // bob reads hr/salaries.md, root doesn't: same answer as a missing page.
  assert.ok(reads(await facet("bob"), "hr/salaries.md"));
  assert.equal(reads(bob, "hr/salaries.md"), false);
  assert.equal(reads(bob, "hr/missing.md"), false);
  assert.deepEqual(bob.source, { caller: "root" }, "contents are still fetched with the admin's rights");
  for (const name of ["alice", "bob", "nora", "agent-ci"]) {
    const view = contextAs(root, root, name);
    for (const e of view.model.entries) if (e.path) assert.ok(findNode(root.tree, e.path), `${name}: ${e.path}`);
  }
});

test("paths under rules the admin can't read are left out rather than guessed", async () => {
  const root = await facet("root");
  assert.ok(reads(root, "hr/open/faq.md"));
  // The root rules alone would say alice reads it; hr/.permissions, hidden from root, says she doesn't.
  assert.equal(reads(await facet("alice"), "hr/open/faq.md"), false);
  assert.equal(reads(contextAs(root, root, "alice"), "hr/open/faq.md"), false);
  assert.ok(reads(contextAs(root, root, "alice"), "hr/jobs/list.md"));
  assert.ok(findNode(contextAs(root, root, "alice").tree, "hr"), "the way to it stays");
});

test("another branch follows the default branch's rules", async () => {
  const main = await facet("root");
  const branch = await facet("root", { "dev/new.md": "new", "draft.md": "draft" }, "feature");
  assert.ok(reads(contextAs(branch, main, "alice"), "dev/new.md"));
  assert.equal(reads(contextAs(branch, main, "bob"), "dev/new.md"), false);
  assert.ok(reads(contextAs(branch, main, "bob"), "draft.md"));
});

test("the cookie round-trips and clears", () => {
  // Read the way the server does: `cookies()` percent-decodes values.
  const sent = viewAsCookie("repo-1", "alice").split(";")[0];
  const read = new RequestCookies(new Headers({ cookie: sent })).get(VIEW_AS_COOKIE)?.value;
  assert.equal(viewAsChoice(read, "repo-1"), "alice");
  assert.equal(viewAsChoice(undefined, "repo-1"), null);
  assert.match(viewAsCookie("repo-1", null), new RegExp(`^${VIEW_AS_COOKIE}=;.*Max-Age=0$`));
});

test("each folder shows the rights of the person whose view it is", async () => {
  const root = await facet("root");
  assert.deepEqual(folderRoles(root), { ".org": "admin", ".org/groups": "admin", dev: "admin", "hr/jobs": "read", "hr/open": "read" });
  // hr itself is only passed through; alice's rights in hr/open can't be known by root.
  assert.deepEqual(folderRoles(contextAs(root, root, "alice")), { ".org": "read", ".org/groups": "read", dev: "write", "hr/jobs": "read" });
  assert.deepEqual(folderRoles(contextAs(root, root, "nora")), {});
  // Never guessed from the rules alone: alice can't read the one that closes hr.
  assert.deepEqual(folderRoles({ ...(await facet("alice")), facetRoles: undefined }), {});
});
