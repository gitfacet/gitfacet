import { test } from "node:test";
import assert from "node:assert/strict";
import { readableRepos } from "./member-home.ts";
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
