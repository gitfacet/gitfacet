import { test } from "node:test";
import assert from "node:assert/strict";
import { classifyMemberWorkspaceState, readableRepos } from "./member-home.ts";
import type { RepoRecord } from "./store.ts";

const repo = (githubRepo: string, enabled = true): RepoRecord => ({
  id: githubRepo,
  workspaceId: "ws",
  installationId: 1,
  githubRepo,
  githubRepoId: 1,
  defaultBranch: "main",
  private: true,
  enabled,
});

const managedRepo = (
  provisioningState: "provisioning" | "ready" | "failed",
  enabled = true,
): RepoRecord => ({
  ...repo(`acme/${provisioningState}`, enabled),
  storageProvider: "managed_github",
  provisioningState,
  repoSlug: provisioningState,
});

test("classifyMemberWorkspaceState redirects to the first readable repository", () => {
  const first = repo("acme/first");
  const second = repo("acme/second");
  assert.deepEqual(classifyMemberWorkspaceState([first, second], [first, second]), { kind: "redirect", repo: first });
});

test("classifyMemberWorkspaceState waits for a managed repository while provisioning", () => {
  assert.deepEqual(classifyMemberWorkspaceState([managedRepo("provisioning")], []), { kind: "setup_pending" });
});

test("classifyMemberWorkspaceState waits for a managed repository that failed provisioning", () => {
  assert.deepEqual(classifyMemberWorkspaceState([managedRepo("failed")], []), { kind: "setup_pending" });
});

test("classifyMemberWorkspaceState waits when the workspace has no repositories", () => {
  assert.deepEqual(classifyMemberWorkspaceState([], []), { kind: "setup_pending" });
});

test("classifyMemberWorkspaceState denies an enabled ready managed repository without readable content", () => {
  assert.deepEqual(classifyMemberWorkspaceState([managedRepo("ready")], []), { kind: "no_access" });
});

test("classifyMemberWorkspaceState denies an enabled BYO repository without readable content", () => {
  assert.deepEqual(classifyMemberWorkspaceState([repo("acme/byo")], []), { kind: "no_access" });
});

test("classifyMemberWorkspaceState denies when a ready repository and a provisioning repository are both present", () => {
  assert.deepEqual(classifyMemberWorkspaceState([managedRepo("ready"), managedRepo("provisioning")], []), { kind: "no_access" });
});

test("classifyMemberWorkspaceState denies a disabled ready repository", () => {
  assert.deepEqual(classifyMemberWorkspaceState([managedRepo("ready", false)], []), { kind: "no_access" });
});

test("readableRepos keeps only the enabled repositories the caller can read, sorted by name", async () => {
  const records = [repo("acme/zeta"), repo("acme/alpha"), repo("acme/off", false), repo("acme/secret")];
  const checked: string[] = [];
  const got = await readableRepos(records, async (r) => {
    checked.push(r.githubRepo);
    return r.githubRepo !== "acme/secret";
  });
  assert.deepEqual(got.map((r) => r.githubRepo), ["acme/alpha", "acme/zeta"]);
  assert.ok(!checked.includes("acme/off"), "a disabled repository is never read");
});

test("readableRepos gives a member without rights nothing", async () => {
  assert.deepEqual(await readableRepos([repo("acme/a"), repo("acme/b")], async () => false), []);
});

test("readableRepos leaves out a repository whose rights can't be resolved", async () => {
  const got = await readableRepos([repo("acme/a"), repo("acme/down")], async (r) => {
    if (r.githubRepo === "acme/down") throw new Error("github unavailable");
    return true;
  });
  assert.deepEqual(got.map((r) => r.githubRepo), ["acme/a"]);
});
