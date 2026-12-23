import assert from "node:assert/strict";
import { test } from "node:test";
import { repositoryLink } from "./listed-repos.ts";
import type { RepoRecord } from "./store.ts";

const github = (githubRepo: string, enabled = true) => ({ storageProvider: "byo_github", githubRepo, enabled }) as RepoRecord;
const managed = (provisioningState = "ready") =>
  ({ storageProvider: "managed_github", githubRepo: "store/r-1", repoSlug: "workspace", enabled: true, provisioningState }) as RepoRecord;

test("a single served repository is linked directly, whatever else is connected", () => {
  assert.deepEqual(repositoryLink("acme", [managed(), github("acme/off", false)], true), { label: "Repository", href: "/acme/workspace/read" });
  assert.deepEqual(repositoryLink("acme", [github("acme/docs")], true), { label: "Repository", href: "/acme/gh/acme/docs/read" });
});

test("none or several lead to the workspace", () => {
  const list = { label: "Repositories", href: "/" };
  assert.deepEqual(repositoryLink("acme", [], true), list);
  assert.deepEqual(repositoryLink("acme", [github("acme/off", false)], true), list);
  assert.deepEqual(repositoryLink("acme", [managed(), github("acme/docs")], true), list);
});

test("a member's link is the same whatever the workspace serves", () => {
  for (const repos of [[], [github("acme/secret-project")], [managed(), github("acme/docs")], [managed("provisioning")]]) {
    assert.deepEqual(repositoryLink("acme", repos, false), { label: "Repository", href: "/" });
  }
});

test("a repository still being set up opens the workspace page, which shows the progress", () => {
  assert.deepEqual(repositoryLink("acme", [managed("provisioning")], true), { label: "Repository", href: "/" });
});
