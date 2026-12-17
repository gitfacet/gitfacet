// Organization routes: read by members, write by admins, Origin verified.
import { test } from "node:test";
import assert from "node:assert/strict";
import { checkOrigin, detachOrgInstallation, getOrgInstallationImpact, listOrgRepos, loadOrgView, patchRepo, syncOrgInstallation, type OrgView } from "./org.ts";
import { memoryStore } from "./testing/memory-store.ts";
import { repoCommands } from "./commands.ts";

const APP = "https://gitfacet.com";

async function setup() {
  const store = memoryStore();
  for (const [org, inst, acct, name] of [["org_a", 7, 1, "acme/docs"], ["org_b", 8, 2, "beta/code"]] as const) {
    const ws = await store.upsertWorkspace(org, org.replace("_", ""), org);
    await store.linkInstallation(ws, {
      installationId: inst, accountId: acct, accountLogin: name.split("/")[0], accountType: "Organization", repositorySelection: "selected",
      htmlUrl: "x", installedByUserId: "user_x", installedByGithubId: 1, installedByGithubLogin: "x",
    });
    await store.upsertRepo((await store.getInstallation(inst))!, { githubRepoId: inst * 10, githubRepo: name, defaultBranch: "main", private: true }, true);
  }
  const repoA = store.state.repos.find((r) => r.githubRepo === "acme/docs")!;
  return { store, repoA };
}

const member = { userId: "user_m", orgId: "org_a", orgRole: "org:member" };
const admin = { userId: "user_ad", orgId: "org_a", orgRole: "org:admin" };
const adminB = { userId: "user_bd", orgId: "org_b", orgRole: "org:admin" };

test("Origin: only exact origin of APP_URL is accepted", () => {
  assert.ok(checkOrigin("https://gitfacet.com", APP));
  assert.ok(checkOrigin("https://gitfacet.com", "https://gitfacet.com/"));
  for (const o of [null, "https://evil.com", "http://gitfacet.com", "https://gitfacet.com.evil.com", "null"]) assert.equal(checkOrigin(o, APP), false, String(o));
  assert.equal(checkOrigin("https://gitfacet.com", undefined), false);
});

test("a member reads but cannot mutate", async () => {
  const { store, repoA } = await setup();
  const r = await listOrgRepos(member, store);
  assert.equal(r.status, 200);
  const view = r.body as OrgView;
  assert.deepEqual(view.installations.flatMap((i) => i.repos.map((x) => x.githubRepo)), ["acme/docs"]);
  const ctx = { session: member, origin: APP, appUrl: APP, store };
  assert.equal((await patchRepo(ctx, repoA.id, { enabled: false })).status, 403);
  assert.equal((await syncOrgInstallation(ctx, "7", async () => {})).status, 403);
  assert.equal((await detachOrgInstallation(ctx, "7", () => {})).status, 403);
  assert.equal(repoA.enabled, true);
});

test("managed repositories are public summaries and never leak storage coordinates", async () => {
  const { store } = await setup();
  const workspace = (await store.getWorkspaceByOrg("org_a"))!;
  const managed = await store.createManagedRepoPlaceholder({
    workspaceId: workspace.id,
    repoSlug: "workspace",
    storageOrg: "gitfacet-repos",
    storageInstallationId: 99,
    storageRepoName: "r-01ar3a4b5c6d7e8f9g0h1j2k3m",
  });
  await store.markManagedRepoReady(managed.id, { storageRepoId: 42, defaultBranch: "main" });
  const view = await loadOrgView("org_a", store);
  assert.deepEqual(view.managedRepos, [
    {
      id: managed.id,
      storageProvider: "managed_github",
      repoSlug: "workspace",
      defaultBranch: "main",
      private: true,
      enabled: true,
      provisioningState: "ready",
      provisioningError: null,
    },
  ]);
  assert.deepEqual(view.installations.flatMap((installation) => installation.repos.map((repo) => repo.githubRepo)), ["acme/docs"]);
  const serialized = JSON.stringify(view);
  for (const internal of ["gitfacet-repos", "r-01ar3a4b5c6d7e8f9g0h1j2k3m", "storageOrg", "storageRepoName", "storageInstallationId", "storageRepoId"]) {
    assert.equal(serialized.includes(internal), false, internal);
  }
  assert.equal(serialized.includes(managed.githubRepo), false);
});

test("managed repositories cannot be enabled before provisioning is ready", async () => {
  const { store } = await setup();
  const workspace = (await store.getWorkspaceByOrg("org_a"))!;
  const managed = await store.createManagedRepoPlaceholder({
    workspaceId: workspace.id,
    repoSlug: "workspace",
    storageOrg: "gitfacet-repos",
    storageInstallationId: 99,
    storageRepoName: "r-01ar3a4b5c6d7e8f9g0h1j2k3m",
  });
  const ctx = { session: admin, origin: APP, appUrl: APP, store };
  assert.equal((await patchRepo(ctx, managed.id, { enabled: true })).status, 409);
  await store.markManagedRepoFailed(managed.id, "storage operation unavailable");
  assert.equal((await patchRepo(ctx, managed.id, { enabled: true })).status, 409);
  await store.markManagedRepoReady(managed.id, { storageRepoId: 42, defaultBranch: "main" });
  assert.equal((await patchRepo(ctx, managed.id, { enabled: false })).status, 200);
  assert.equal((await patchRepo(ctx, managed.id, { enabled: true })).status, 200);
});

test("an admin of another organization sees and mutates nothing", async () => {
  const { store, repoA } = await setup();
  const view = (await listOrgRepos(adminB, store)).body as OrgView;
  assert.ok(!JSON.stringify(view).includes("acme/docs"));
  const ctx = { session: adminB, origin: APP, appUrl: APP, store };
  assert.equal((await patchRepo(ctx, repoA.id, { enabled: false })).status, 404);
  let synced = 0;
  assert.equal((await syncOrgInstallation(ctx, "7", async () => void synced++)).status, 404);
  assert.equal((await detachOrgInstallation(ctx, "7", () => {})).status, 404);
  assert.equal(synced, 0);
  assert.equal(repoA.enabled, true);
  assert.equal(store.state.installations.length, 2);
});

test("foreign Origin header refused, even for an admin", async () => {
  const { store, repoA } = await setup();
  for (const origin of [null, "https://evil.com"]) {
    const ctx = { session: admin, origin, appUrl: APP, store };
    assert.equal((await patchRepo(ctx, repoA.id, { enabled: false })).status, 403);
    assert.equal((await detachOrgInstallation(ctx, "7", () => {})).status, 403);
  }
  assert.equal(repoA.enabled, true);
});

test("admin: toggle, sync, detach", async () => {
  const { store, repoA } = await setup();
  const ctx = { session: admin, origin: APP, appUrl: APP, store };
  assert.equal((await patchRepo(ctx, repoA.id, { enabled: "no" })).status, 400);
  assert.equal((await patchRepo(ctx, repoA.id, { enabled: false })).status, 200);
  assert.equal(repoA.enabled, false);
  const synced: number[] = [];
  assert.equal((await syncOrgInstallation(ctx, "7", async (id) => void synced.push(id))).status, 200);
  assert.deepEqual(synced, [7]);
  const forgotten: number[] = [];
  assert.equal((await detachOrgInstallation(ctx, "7", (id) => void forgotten.push(id))).status, 200);
  assert.deepEqual(forgotten, [7]);
  assert.equal(store.state.repos.some((r) => r.installationId === 7), false);
});

test("detach impact requires an organization and an admin", async () => {
  const { store } = await setup();
  assert.deepEqual(await getOrgInstallationImpact(null, "7", store), { status: 403, body: { error: "forbidden" } });
  assert.deepEqual(await getOrgInstallationImpact({ userId: "user_x", orgId: null, orgRole: null }, "7", store), { status: 403, body: { error: "forbidden" } });
  assert.deepEqual(await getOrgInstallationImpact(member, "7", store), { status: 403, body: { error: "not_admin" } });
});

test("detach impact is scoped to the owning organization and a live valid installation", async () => {
  const { store } = await setup();
  assert.deepEqual((await getOrgInstallationImpact(adminB, "7", store)).status, 404);
  assert.deepEqual((await getOrgInstallationImpact(admin, "not-an-id", store)).status, 404);
  assert.deepEqual((await getOrgInstallationImpact(admin, "999", store)).status, 404);
  await store.updateInstallation(7, { status: "deleted" });
  assert.deepEqual((await getOrgInstallationImpact(admin, "7", store)).status, 404);
});

test("detach impact reports an installation with no service accounts", async () => {
  const { store } = await setup();
  const result = await getOrgInstallationImpact(admin, "7", store);
  assert.equal(result.status, 200);
  assert.deepEqual(result.body, {
    installationId: 7,
    accountLogin: "acme",
    repos: [{ id: store.state.repos.find((repo) => repo.githubRepo === "acme/docs")!.id, githubRepo: "acme/docs", enabled: true }],
    serviceAccounts: [],
    repoCount: 1,
    serviceAccountCount: 0,
    secretCount: 0,
  });
});

test("detach impact groups service accounts and secrets deterministically without secret hashes", async () => {
  const { store } = await setup();
  const installation = (await store.getInstallation(7))!;
  await store.upsertRepo(installation, { githubRepoId: 72, githubRepo: "acme/api", defaultBranch: "main", private: false }, false);
  const docs = store.state.repos.find((repo) => repo.githubRepo === "acme/docs")!;
  const api = store.state.repos.find((repo) => repo.githubRepo === "acme/api")!;
  await store.registerServiceAccount({ machineId: "mch_docs", workspaceId: docs.workspaceId, repoId: docs.id });
  await store.registerServiceAccount({ machineId: "mch_api_z", workspaceId: api.workspaceId, repoId: api.id });
  await store.registerServiceAccount({ machineId: "mch_api_a", workspaceId: api.workspaceId, repoId: api.id });
  await store.addClientSecret({ machineId: "mch_api_z", workspaceId: api.workspaceId, repoId: api.id, name: "newest", secretHash: "hash-z-new", createdBy: "user_x", max: 10 });
  await store.addClientSecret({ machineId: "mch_api_z", workspaceId: api.workspaceId, repoId: api.id, name: "oldest", secretHash: "hash-z-old", createdBy: "user_x", max: 10 });
  await store.addClientSecret({ machineId: "mch_api_a", workspaceId: api.workspaceId, repoId: api.id, name: "only", secretHash: "hash-a", createdBy: "user_x", max: 10 });
  store.state.clientSecrets.find((secret) => secret.name === "newest")!.createdAt = "2026-01-02T00:00:00.000Z";
  store.state.clientSecrets.find((secret) => secret.name === "oldest")!.createdAt = "2026-01-01T00:00:00.000Z";
  const result = await getOrgInstallationImpact(admin, "7", store);
  assert.equal(result.status, 200);
  const body = result.body as Record<string, unknown>;
  assert.equal(body.repoCount, 2);
  assert.equal(body.serviceAccountCount, 3);
  assert.equal(body.secretCount, 3);
  assert.deepEqual(body.repos, [
    { id: api.id, githubRepo: "acme/api", enabled: false },
    { id: docs.id, githubRepo: "acme/docs", enabled: true },
  ]);
  assert.deepEqual(body.serviceAccounts, [
    { machineId: "mch_api_a", clientId: store.state.serviceAccounts.find((account) => account.machineId === "mch_api_a")!.clientId, repoId: api.id, githubRepo: "acme/api", secrets: [{ id: store.state.clientSecrets.find((secret) => secret.name === "only")!.id, name: "only", createdAt: store.state.clientSecrets.find((secret) => secret.name === "only")!.createdAt, lastUsedAt: null }] },
    { machineId: "mch_api_z", clientId: store.state.serviceAccounts.find((account) => account.machineId === "mch_api_z")!.clientId, repoId: api.id, githubRepo: "acme/api", secrets: [
      { id: store.state.clientSecrets.find((secret) => secret.name === "oldest")!.id, name: "oldest", createdAt: "2026-01-01T00:00:00.000Z", lastUsedAt: null },
      { id: store.state.clientSecrets.find((secret) => secret.name === "newest")!.id, name: "newest", createdAt: "2026-01-02T00:00:00.000Z", lastUsedAt: null },
    ] },
    { machineId: "mch_docs", clientId: store.state.serviceAccounts.find((account) => account.machineId === "mch_docs")!.clientId, repoId: docs.id, githubRepo: "acme/docs", secrets: [] },
  ]);
  assert.equal(JSON.stringify(body).includes("secretHash"), false);
  assert.equal(JSON.stringify(body).includes("hash-z"), false);
});

test("detaching an installation cascades service accounts and client secrets", async () => {
  const { store } = await setup();
  const repo = store.state.repos.find((item) => item.installationId === 7)!;
  const otherRepo = store.state.repos.find((item) => item.installationId === 8)!;
  await store.registerServiceAccount({ machineId: "mch_remove", workspaceId: repo.workspaceId, repoId: repo.id });
  await store.registerServiceAccount({ machineId: "mch_keep", workspaceId: otherRepo.workspaceId, repoId: otherRepo.id });
  await store.addClientSecret({ machineId: "mch_remove", workspaceId: repo.workspaceId, repoId: repo.id, name: "remove", secretHash: "remove-hash", createdBy: "user_x", max: 10 });
  await store.addClientSecret({ machineId: "mch_keep", workspaceId: otherRepo.workspaceId, repoId: otherRepo.id, name: "keep", secretHash: "keep-hash", createdBy: "user_x", max: 10 });
  const result = await detachOrgInstallation({ session: admin, origin: APP, appUrl: APP, store }, "7", () => {});
  assert.equal(result.status, 200);
  assert.deepEqual(store.state.serviceAccounts.map((account) => account.machineId), ["mch_keep"]);
  assert.deepEqual(store.state.clientSecrets.map((secret) => secret.name), ["keep"]);
});

test("without active organization -> 403", async () => {
  const { store } = await setup();
  assert.equal((await listOrgRepos({ userId: "user_x", orgId: null, orgRole: null }, store)).status, 403);
  assert.equal((await listOrgRepos(null, store)).status, 403);
});

test("commands to copy", () => {
  assert.deepEqual(repoCommands("https://git.gitfacet.com/", "acme", "acme-inc/company-brain"), [
    "gfct auth login --url https://git.gitfacet.com/acme/gh/acme-inc/company-brain.git",
    "git clone https://git.gitfacet.com/acme/gh/acme-inc/company-brain.git",
  ]);
});
