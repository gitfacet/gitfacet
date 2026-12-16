// Organization routes: read by members, write by admins, Origin verified.
import { test } from "node:test";
import assert from "node:assert/strict";
import { checkOrigin, detachOrgInstallation, listOrgRepos, patchRepo, syncOrgInstallation, type OrgView } from "./org.ts";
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
  const purged: string[] = [];
  const detachCtx = { ...ctx, purgeTenant: async (id: string) => { purged.push(id); return true; } };
  assert.equal((await detachOrgInstallation(detachCtx, "7", (id) => void forgotten.push(id))).status, 200);
  assert.deepEqual(forgotten, [7]);
  assert.deepEqual(purged, [store.state.workspaces[0].id]);
  assert.equal(store.state.repos.some((r) => r.installationId === 7), false);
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
