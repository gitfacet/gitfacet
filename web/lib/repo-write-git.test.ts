import { test } from "node:test";
import assert from "node:assert/strict";
import { commitRepoViaGateway } from "./gateway-facet.ts";
import { gatewayRepoPath } from "./workspace-paths.ts";
import { existsSync } from "node:fs";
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

test("managed and BYO writes use only the signed gateway repository path", async () => {
  process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.test";
  process.env.INTERNAL_API_SECRET = "x".repeat(32);
  for (const [repo, expected] of [[managed, "acme/workspace"], [byo, "acme/gh/owner/repo"]] as const) {
    const caller = { iss: "https://id.test", sub: "user_1", emails: ["me@test"] };
    await commitRepoViaGateway({
      repoPath: gatewayRepoPath("acme", repo), branch: repo.defaultBranch, caller,
      expectedUpstreamHead: "a".repeat(40), files: [{ path: "README.md", text: "hello" }], message: "test",
    }, async (url, init) => {
      assert.equal(String(url), "https://gateway.test/internal/repo/commit");
      const body = JSON.parse(String(init?.body));
      assert.equal(body.repo_path, expected);
      assert.deepEqual(body.caller, caller);
      assert.doesNotMatch(String(init?.body), /gitfacet-repos|token/);
      return Response.json({ sha: "b".repeat(40) });
    });
  }
  assert.equal(existsSync(new URL("./gateway-commit.ts", import.meta.url)), false);
});
