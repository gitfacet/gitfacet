import test from "node:test";
import assert from "node:assert/strict";
import { fakeFetch, memoryState, memoryStore } from "./testing/memory-store.ts";
import { createGitHubClient } from "./github-app.ts";
import { syncInstallation } from "./github-sync.ts";
import {
  createCliMigrationDeps,
  deriveManagedSlugForByo,
  gitMirrorEnv,
  migrateByoRepos,
  safeMigrationMessage,
} from "./storage-migration.ts";

function fixture(extraRepos: { githubRepo: string; id?: string; installationId?: number }[] = []) {
  const state = memoryState();
  const workspace = { id: "ws-1", orgId: "org-1", slug: "acme", name: "Acme" };
  state.workspaces.push(workspace);
  state.installations.push({
    installationId: 7,
    workspaceId: workspace.id,
    orgId: workspace.orgId,
    accountId: 1,
    accountLogin: "acme",
    accountType: "Organization",
    repositorySelection: "selected",
    htmlUrl: "https://github.com/acme",
    status: "active",
    lastSyncedAt: null,
    lastSyncError: null,
  });
  const candidates = extraRepos.length ? extraRepos : [{ githubRepo: "acme/docs", id: "repo-1", installationId: 7 }];
  for (const [idx, entry] of candidates.entries()) {
    state.repos.push({
      id: entry.id ?? `repo-${idx + 1}`,
      workspaceId: workspace.id,
      storageProvider: "byo_github",
      repoSlug: null,
      installationId: entry.installationId ?? 7,
      githubRepo: entry.githubRepo,
      githubRepoId: 42 + idx,
      storageOrg: null,
      storageInstallationId: null,
      storageRepoName: null,
      storageRepoId: null,
      provisioningState: "ready",
      provisioningError: null,
      defaultBranch: "main",
      private: true,
      enabled: true,
    });
  }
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
    storage: {
      createPrivateRepo: async ({ org, repoName }) => ({
        id: 123,
        full_name: `${org}/${repoName}`,
        name: repoName,
        private: true,
        default_branch: "main",
      }),
    },
    readInstallationToken: async () => "source-token",
    readRef: async ({ githubRepo }) => (githubRepo === "acme/docs" && sourceReads++ === 0 ? "sha-1" : "sha-1"),
    mirror: async () => undefined,
    storageToken: async () => "target-token",
    purgeGateway: async (operation) => {
      purges.push(operation);
      return true;
    },
    now: () => 1,
  }, { dryRun: false });
  assert.equal(result.migrated, 1);
  assert.equal(state.repos[0].id, "repo-1");
  assert.equal(state.repos[0].storageProvider, "managed_github");
  assert.deepEqual(purges, [{ operation: "repository", tenant_id: "ws-1", repo: "acme/gh/acme/docs" }]);
});

test("does not delete promoted storage repository when purgeGateway throws post-commit", async () => {
  const { store, state } = fixture();
  let deleted = 0;
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: {
      createPrivateRepo: async ({ org, repoName }) => ({
        id: 123,
        full_name: `${org}/${repoName}`,
        name: repoName,
        private: true,
        default_branch: "main",
      }),
      deletePrivateRepo: async () => {
        deleted++;
        return true;
      },
    },
    readInstallationToken: async () => "source-token",
    readRef: async () => "sha-1",
    mirror: async () => undefined,
    storageToken: async () => "target-token",
    purgeGateway: async () => {
      throw new Error("gateway unreachable");
    },
    now: () => 1,
  }, { dryRun: false });
  assert.equal(deleted, 0);
  assert.equal(result.migrated, 1);
  assert.equal(result.conflicts, 0);
  assert.equal(result.candidates[0].gatewayPurged, false);
  assert.equal(state.repos[0].storageProvider, "managed_github");
});

test("detects intra-batch managed slug collision in one workspace", async () => {
  const { store } = fixture([
    { id: "repo-1", githubRepo: "org-a/docs" },
    { id: "repo-2", githubRepo: "org-b/docs" },
  ]);
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: { createPrivateRepo: async () => { throw new Error("unused in dry-run"); } },
    readInstallationToken: async () => "unused",
    readRef: async () => "unused",
    mirror: async () => undefined,
  });
  assert.equal(result.candidates.length, 2);
  assert.equal(result.candidates[0].action, "plan");
  assert.equal(result.candidates[0].repoSlug, "docs");
  assert.equal(result.candidates[1].action, "conflict");
  assert.equal(result.conflicts, 1);
});

test("fails closed and rolls back an orphan", async () => {
  const { store } = fixture();
  let deleted = 0;
  const result = await migrateByoRepos({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: {
      createPrivateRepo: async ({ org, repoName }) => ({
        id: 123,
        full_name: `${org}/${repoName}`,
        name: repoName,
        private: true,
        default_branch: "main",
      }),
      deletePrivateRepo: async () => {
        deleted++;
        return true;
      },
    },
    readInstallationToken: async () => "source-token",
    readRef: async () => "sha-1",
    mirror: async () => {
      throw new Error("mirror failed");
    },
    storageToken: async () => "target-token",
  }, { dryRun: false });
  assert.equal(result.migrated, 0);
  assert.equal(deleted, 1);
  assert.equal((await store.getRepo("repo-1"))?.storageProvider, "byo_github");
});

test("gitMirrorEnv uses x-access-token Basic auth and hardens git redirects", () => {
  const env = gitMirrorEnv("ghs_secret_123");
  const expectedBasic = Buffer.from("x-access-token:ghs_secret_123", "utf8").toString("base64");
  assert.equal(env.GIT_CONFIG_KEY_0, "http.extraHeader");
  assert.equal(env.GIT_CONFIG_VALUE_0, `Authorization: Basic ${expectedBasic}`);
  assert.equal(env.GIT_CONFIG_KEY_1, "http.followRedirects");
  assert.equal(env.GIT_CONFIG_VALUE_1, "false");
  assert.equal(env.GIT_ALLOW_PROTOCOL, "http:https");
  const cleaned = safeMigrationMessage(
    new Error(`failed postgres://u:pw@db/app with Basic ${expectedBasic} and ghs_secret_123`),
    ["ghs_secret_123"],
  );
  assert.ok(!cleaned.includes("ghs_secret_123"));
  assert.ok(!cleaned.includes(expectedBasic));
  assert.ok(!cleaned.includes("u:pw"));
});

test("createCliMigrationDeps returns bare readToken strings and forwards webUrl to mirror", async () => {
  const { store, state } = fixture();
  const mirrorCalls: { githubUrl?: string; sourceToken: string; targetToken: string }[] = [];
  const deps = createCliMigrationDeps({
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: {
      createPrivateRepo: async ({ org, repoName }) => ({
        id: 123,
        full_name: `${org}/${repoName}`,
        name: repoName,
        private: true,
        default_branch: "main",
      }),
    },
    byot: { readToken: async () => "bare-source-token" },
    storageTokens: { repoWriteToken: async () => ({ token: "wrapped-target-token" }) },
    webUrl: "http://127.0.0.1:4100/",
    mirrorFn: async (arg) => {
      mirrorCalls.push({ githubUrl: arg.githubUrl, sourceToken: arg.sourceToken, targetToken: arg.targetToken });
    },
  });
  const token = await deps.readInstallationToken(7, state.repos[0]);
  assert.equal(token, "bare-source-token");
  await deps.mirror({
    sourceRepo: "acme/docs",
    targetRepo: "gitfacet-repos/r-1",
    branch: "main",
    sourceToken: token,
    targetToken: await deps.storageToken!({ installationId: 99, repoName: "r-1" }),
  });
  assert.deepEqual(mirrorCalls, [
    { githubUrl: "http://127.0.0.1:4100", sourceToken: "bare-source-token", targetToken: "wrapped-target-token" },
  ]);
});

test("post-migration installation sync does not resurrect BYO candidate or fail --dry-run verify", async () => {
  const { store, state } = fixture();
  const migrationDeps = {
    store,
    config: { shards: [{ org: "gitfacet-repos", installationId: 99, weight: 1, acceptNew: true }] },
    storage: {
      createPrivateRepo: async ({ org, repoName }: { org: string; repoName: string }) => ({
        id: 123,
        full_name: `${org}/${repoName}`,
        name: repoName,
        private: true,
        default_branch: "main",
      }),
    },
    readInstallationToken: async () => "source-token",
    readRef: async () => "sha-1",
    mirror: async () => undefined,
    storageToken: async () => "target-token",
    purgeGateway: async () => true,
    now: () => 1,
  };
  const applied = await migrateByoRepos(migrationDeps, { dryRun: false });
  assert.equal(applied.migrated, 1);
  assert.equal(state.repos[0].migratedFromGithubRepoId, 42);

  const f = fakeFetch({
    "GET /app/installations/7": () => ({
      status: 200,
      body: { id: 7, account: { id: 1, login: "acme", type: "Organization" }, repository_selection: "selected", html_url: "https://github.com/acme", suspended_at: null },
    }),
    "GET /installation/repositories?per_page=100": () => ({
      status: 200,
      body: { total_count: 1, repositories: [{ id: 42, full_name: "acme/docs", name: "docs", private: true, default_branch: "main" }] },
    }),
  });
  await syncInstallation(7, {
    store,
    client: createGitHubClient({ apiUrl: "https://api.test", webUrl: "https://web.test", fetch: f }),
    appJwt: () => "jwt",
    metadataToken: async () => "meta",
    forgetTokens: () => {},
    log: () => {},
  });

  assert.equal(state.repos.length, 1);
  assert.equal(state.repos[0].storageProvider, "managed_github");
  assert.equal(state.repos[0].migratedFromGithubRepoId, 42);

  const verify = await migrateByoRepos(migrationDeps, { dryRun: true });
  assert.equal(verify.candidates.length, 0);
});
