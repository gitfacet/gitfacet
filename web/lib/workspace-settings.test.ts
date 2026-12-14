// Workspace settings: only admins of the active organization change the name or URL.
import { test } from "node:test";
import assert from "node:assert/strict";
import { memoryStore } from "./testing/memory-store.ts";
import { cleanName, updateWorkspaceSettings, type OrgNamer } from "./workspace-settings.ts";

const APP = "https://gitfacet.com";
const admin = { userId: "user_ad", orgId: "org_a", orgRole: "org:admin" };
const member = { userId: "user_m", orgId: "org_a", orgRole: "org:member" };
const ctx = (session: typeof admin | null, origin: string | null = APP) => ({ session, origin, appUrl: APP });

async function setup() {
  const store = memoryStore();
  await store.upsertWorkspace("org_a", "facet-1796825341196941337", "Facet");
  await store.upsertWorkspace("org_b", "taken", "Other");
  const renamed: { org: string; name: string }[] = [];
  const org: OrgNamer = { rename: async (o, name) => void renamed.push({ org: o, name }) };
  return { store, org, renamed };
}

test("an admin changes the workspace URL", async () => {
  const { store, org, renamed } = await setup();
  const r = await updateWorkspaceSettings(ctx(admin), { slug: "facet" }, store, org);
  assert.equal(r.status, 200);
  assert.deepEqual(r.body, { workspace: { slug: "facet", name: "Facet" } });
  assert.equal((await store.getWorkspaceByOrg("org_a"))?.slug, "facet");
  assert.equal(await store.getWorkspaceBySlug("facet-1796825341196941337"), null);
  assert.deepEqual(renamed, []);
});

test("an admin renames the workspace's organization and the store", async () => {
  const { store, org, renamed } = await setup();
  const r = await updateWorkspaceSettings(ctx(admin), { name: "  Facet   Labs " }, store, org);
  assert.equal(r.status, 200);
  assert.deepEqual(renamed, [{ org: "org_a", name: "Facet Labs" }]);
  assert.equal((await store.getWorkspaceByOrg("org_a"))?.name, "Facet Labs");
});

test("members, other origins and signed-out users are refused", async () => {
  const { store, org } = await setup();
  assert.equal((await updateWorkspaceSettings(ctx(member), { slug: "facet" }, store, org)).status, 403);
  assert.equal((await updateWorkspaceSettings(ctx(admin, "https://evil.io"), { slug: "facet" }, store, org)).status, 403);
  assert.equal((await updateWorkspaceSettings(ctx(null), { slug: "facet" }, store, org)).status, 403);
  assert.equal((await store.getWorkspaceByOrg("org_a"))?.slug, "facet-1796825341196941337");
});

test("invalid, reserved and taken slugs are refused without writing", async () => {
  const { store, org, renamed } = await setup();
  for (const [slug, reason] of [["Facet", "invalid_chars"], ["settings", "reserved"], ["a", "too_short"], ["-x", "bad_edges"]]) {
    const r = await updateWorkspaceSettings(ctx(admin), { slug, name: "New" }, store, org);
    assert.equal(r.status, 400, slug);
    assert.deepEqual(r.body, { error: "invalid_slug", reason }, slug);
  }
  const taken = await updateWorkspaceSettings(ctx(admin), { slug: "taken", name: "New" }, store, org);
  assert.equal(taken.status, 409);
  assert.deepEqual(renamed, []);
  assert.equal(store.state.writes, 2);
});

test("unchanged values are a no-op", async () => {
  const { store, org } = await setup();
  const r = await updateWorkspaceSettings(ctx(admin), { slug: "facet-1796825341196941337", name: "Facet" }, store, org);
  assert.equal(r.status, 200);
  assert.equal(store.state.writes, 2);
});

test("names are trimmed and bounded", () => {
  assert.equal(cleanName("  a  b "), "a b");
  assert.equal(cleanName("   "), null);
  assert.equal(cleanName("x".repeat(65)), null);
  assert.equal(cleanName("a\u0000b"), null);
});
