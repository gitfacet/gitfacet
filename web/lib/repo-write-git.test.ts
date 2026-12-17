import { test } from "node:test";
import assert from "node:assert/strict";
import { gatewayCommit } from "./gateway-commit.ts";
import type { RepoRecord } from "./store.ts";

const managed: RepoRecord = {
  id: "repo-managed",
  workspaceId: "ws-1",
  storageProvider: "managed_github",
  repoSlug: "workspace",
  installationId: null,
  githubRepo: "gitfacet-repos/r-01ar3a4b5c6d7e8f9g0h1j2k3m",
  githubRepoId: 42,
  storageOrg: "gitfacet-repos",
  storageRepoName: "r-01ar3a4b5c6d7e8f9g0h1j2k3m",
  storageInstallationId: 7,
  storageRepoId: 42,
  defaultBranch: "main",
  private: true,
  enabled: true,
  provisioningState: "ready",
  provisioningError: null,
};

const byo: RepoRecord = {
  id: "repo-byo",
  workspaceId: "ws-1",
  storageProvider: "byo_github",
  installationId: 7,
  githubRepo: "owner/repo",
  githubRepoId: 43,
  defaultBranch: "main",
  private: true,
  enabled: true,
};

async function cloneUrl(repo: RepoRecord): Promise<string> {
  const calls: string[][] = [];
  await gatewayCommit(
    {
      gateway: "https://git.gitfacet.com",
      workspaceSlug: "acme",
      repo,
      branch: "main",
      parent: "a".repeat(40),
      token: "token",
      changes: [],
      message: "test",
      upstreamHead: async () => "a".repeat(40),
    },
    {
      runGit: async (args) => {
        calls.push(args);
        return { stdout: "", stderr: "" };
      },
    },
  );
  return calls[0][5];
}

test("gateway commits clone and push through the public managed or BYO URL", async () => {
  assert.equal(await cloneUrl(managed), "https://git.gitfacet.com/acme/workspace.git");
  assert.equal(await cloneUrl(byo), "https://git.gitfacet.com/acme/gh/owner/repo.git");
});
