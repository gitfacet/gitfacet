import test from "node:test";
import assert from "node:assert/strict";
import { memoryState, memoryStore } from "./testing/memory-store.ts";
import { deriveManagedSlugForByo, migrateByoRepos } from "./storage-migration.ts";

function fixture() {
  const state = memoryState();
  const workspace = { id: "ws-1", orgId: "org-1", slug: "acme", name: "Acme" };
  state.workspaces.push(workspace);
  state.installations.push({ installationId: 7, workspaceId: workspace.id, orgId: workspace.orgId, accountId: 1, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected", htmlUrl: "https://github.com/acme", status: "active", lastSyncedAt: null, lastSyncError: null });
  state.repos.push({ id: "repo-1", workspaceId: workspace.id, storageProvider: "byo_github", repoSlug: null, installationId: 7, githubRepo: "acme/docs", githubRepoId: 42, storageOrg: null, storageInstallationId: null, storageRepoName: null, storageRepoId: null, provisioningState: "ready", provisioningError: null, defaultBranch: "main", private: true, enabled: true });
  return { state, store: memoryStore(state) };
}

test("derives managed slugs and rejects reserved or colliding values", () => {
  assert.equal(deriveManagedSlugForByo("Acme/Docs", []), "docs");
  assert.throws(() => deriveManagedSlugForByo("acme/settings", []));
  assert.throws(() => deriveManagedSlugForByo("acme/docs", ["Docs"]));
  assert.equal(deriveManagedSlugForByo("acme/docs", ["docs"], "handbook"), "handbook");
});

test("dry run plans without writes", async () => {
  const { store, state } = fixture();
  let writes = 0;
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: { createPrivateRepo: async () => { writes++; throw new Error("must not write"); } },
    readInstallationToken: async () => { writes++; return "secret"; },
    readRef: async () => { writes++; return "sha"; },
    mirror: async () => { writes++; },
  });
  assert.equal(result.candidates[0].action, "plan");
  assert.equal(writes, 0);
  assert.equal(state.repos[0].storageProvider, "byo_github");
});

test("apply mirrors, verifies both SHAs and keeps repo id", async () => {
  const { store, state } = fixture();
  let sourceReads = 0;
  const purges: unknown[] = [];
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: { createPrivateRepo: async ({ org, repoName }) => ({ id: 123, full_name: `${org}/${repoName}`, name: repoName, private: true, default_branch: "main" }) },
    readInstallationToken: async () => "source-token",
    readRef: async ({ githubRepo }) => githubRepo === "acme/docs" && sourceReads++ === 0 ? "sha-1" : "sha-1",
    mirror: async () => undefined,
    storageToken: async () => "target-token",
    purgeGateway: async (operation) => { purges.push(operation); return true; },
    now: () => 1,
  }, { dryRun: false });
  assert.equal(result.migrated, 1);
  assert.equal(state.repos[0].id, "repo-1");
  assert.equal(state.repos[0].storageProvider, "managed_github");
  assert.deepEqual(purges, [{ operation: "repository", tenant_id: "ws-1", repo: "acme/gh/acme/docs" }]);
});

test("fails closed and rolls back an orphan", async () => {
  const { store } = fixture();
  let deleted = 0;
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: { createPrivateRepo: async ({ org, repoName }) => ({ id: 123, full_name: `${org}/${repoName}`, name: repoName, private: true, default_branch: "main" }), deletePrivateRepo: async () => { deleted++; return true; } },
    readInstallationToken: async () => "source-token",
    readRef: async () => "sha-1",
    mirror: async () => { throw new Error("mirror failed"); },
    storageToken: async () => "target-token",
  }, { dryRun: false });
  assert.equal(result.migrated, 0);
  assert.equal(deleted, 1);
  assert.equal((await store.getRepo("repo-1"))?.storageProvider, "byo_github");
});

