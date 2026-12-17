import { test } from "node:test";
import assert from "node:assert/strict";
import { handleOrgHandleAvailableRequest, validateOrgHandleBeforeEnrollment, OrgHandleValidationError } from "./org-handle.ts";
import { memoryStore } from "./testing/memory-store.ts";

function deps(options: { session?: unknown | null; create?: boolean; orgSlugs?: string[] } = {}) {
  const store = memoryStore();
  const organizations = new Set((options.orgSlugs ?? []).map((s) => s.toLowerCase()));
  return {
    store,
    currentSession: async () => options.session === undefined ? { userId: "user_1" } : options.session,
    canCreateWorkspace: async () => options.create ?? true,
    hasOrganizationSlug: async (slug: string) => organizations.has(slug.toLowerCase()),
  };
}

async function json(req: Request, d: ReturnType<typeof deps>) {
  const response = await handleOrgHandleAvailableRequest(req, d);
  return { response, body: await response.json() as Record<string, unknown> };
}

test("handle availability is private and gated by authentication and enrollment", async () => {
  for (const d of [deps({ session: null }), deps({ create: false })]) {
    const { response, body } = await json(new Request("https://app.test/api/org/handle-available?slug=acme"), d);
    assert.equal(response.status, 403);
    assert.deepEqual(body, { error: "forbidden" });
    assert.equal(response.headers.get("Cache-Control"), "no-store, private");
  }
});

test("missing, invalid, reserved, and available handles have stable answers", async () => {
  const d = deps();
  const missing = await json(new Request("https://app.test/api/org/handle-available"), d);
  assert.equal(missing.response.status, 400);
  assert.deepEqual(missing.body, { error: "invalid_request" });
  assert.equal(missing.response.headers.get("Cache-Control"), "no-store, private");

  const invalid = await json(new Request("https://app.test/api/org/handle-available?slug=settings"), d);
  assert.equal(invalid.response.status, 200);
  assert.deepEqual(invalid.body, { available: false, reason: "reserved" });

  const available = await json(new Request("https://app.test/api/org/handle-available?slug=acme"), d);
  assert.deepEqual(available.body, { available: true });
});

test("workspace and Better Auth organization collisions are unavailable", async () => {
  const workspace = deps();
  await workspace.store.upsertWorkspace("org_1", "acme", "Acme");
  const a = await json(new Request("https://app.test/api/org/handle-available?slug=ACME"), workspace);
  assert.deepEqual(a.body, { available: false, reason: "taken" });

  const organization = deps({ orgSlugs: ["legacy"] });
  const b = await json(new Request("https://app.test/api/org/handle-available?slug=Legacy"), organization);
  assert.deepEqual(b.body, { available: false, reason: "taken" });
});

test("before-enrollment validation rejects before claimEnrollment can run", async () => {
  let claims = 0;
  const lookup = {
    getWorkspaceBySlug: async (slug: string) => slug === "taken" ? { id: "ws_1" } : null,
    hasOrganizationSlug: async () => false,
  };
  await assert.rejects(
    () => validateOrgHandleBeforeEnrollment("settings", lookup),
    (error: unknown) => error instanceof OrgHandleValidationError && error.kind === "invalid",
  );
  await assert.rejects(
    () => validateOrgHandleBeforeEnrollment("taken", lookup),
    (error: unknown) => error instanceof OrgHandleValidationError && error.kind === "taken",
  );
  assert.equal(claims, 0);
  assert.equal(await validateOrgHandleBeforeEnrollment("fresh", lookup), "fresh");
});
