import { test } from "node:test";
import assert from "node:assert/strict";
import { existingRepoCommands, repoCloneUrl, repoCommandsFor } from "./commands.ts";

const gateway = "https://git.gitfacet.com/";

test("managed clone commands never expose the upstream GitHub path", () => {
  const summary = {
    storageProvider: "managed_github" as const,
    repoSlug: "workspace",
    defaultBranch: "main",
  };
  const record = {
    ...summary,
    id: "repo-1",
    workspaceId: "ws-1",
    installationId: null,
    githubRepo: "gitfacet-repos/r-01ar3a4b5c6d7e8f9g0h1j2k3m",
    githubRepoId: 1,
    private: true,
    enabled: true,
  };
  const byo = {
    storageProvider: "byo_github" as const,
    githubRepo: "owner/repo",
    defaultBranch: "main",
  };

  assert.equal(repoCloneUrl(gateway, "acme", summary), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", record), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", byo), "https://git.gitfacet.com/acme/gh/owner/repo.git");
  assert.equal(repoCloneUrl(gateway, "acme", { repoSlug: "workspace" }), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(repoCloneUrl(gateway, "acme", record).includes("/gh/"), false);

  assert.deepEqual(repoCommandsFor(gateway, "acme", summary), [
    "gfct auth login --url https://git.gitfacet.com/acme/workspace.git",
    "git clone https://git.gitfacet.com/acme/workspace.git",
  ]);
  assert.deepEqual(existingRepoCommands(gateway, "acme", summary), [
    "gfct auth login --url https://git.gitfacet.com/acme/workspace.git",
    "git remote set-url origin https://git.gitfacet.com/acme/workspace.git",
    "git pull origin main --allow-unrelated-histories",
    "git push -u origin main",
  ]);
});
