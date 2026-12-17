import { test } from "node:test";
import assert from "node:assert/strict";
import {
  EnrollmentRequiredError,
  handleOrgHandleAvailableRequest,
  OrgHandleValidationError,
  prepareOrganizationCreation,
  recordClaimedEnrollmentForRollback,
  runWithEnrollmentRollback,
} from "./org-handle.ts";
import { memoryStore } from "./testing/memory-store.ts";

function deps(options: { session?: unknown | null; create?: boolean; orgSlugs?: string[] } = {}) {
  const store = memoryStore();
  const organizations = new Set((options.orgSlugs ?? []).map((s) => s.toLowerCase()));
  return {
    store,
    currentSession: async () => (options.session === undefined ? { userId: "user_1" } : options.session),
    canCreateWorkspace: async () => options.create ?? true,
    hasOrganizationSlug: async (slug: string) => organizations.has(slug.toLowerCase()),
  };
}

async function json(req: Request, d: ReturnType<typeof deps>) {
  const response = await handleOrgHandleAvailableRequest(req, d);
  return { response, body: (await response.json()) as Record<string, unknown> };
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

test("prepareOrganizationCreation validates handle before claiming enrollment and strips forged metadata", async () => {
  let claims = 0;
  let adminChecks = 0;
  const recorded: string[] = [];
  const lookup = {
    getWorkspaceBySlug: async (slug: string) => (slug === "taken" ? { id: "ws_1" } : null),
    hasOrganizationSlug: async () => false,
  };
  const baseInput = {
    userId: "user_1",
    email: "alice@example.com",
    emailVerified: true,
    metadata: { enrollmentId: "forged", custom: "keep" },
    enrollmentMetadataKey: "enrollmentId",
  };

  await assert.rejects(
    () =>
      prepareOrganizationCreation(
        { ...baseInput, slug: "settings" },
        {
          lookup,
          isPlatformAdminUser: async () => {
            adminChecks += 1;
            return false;
          },
          claimEnrollment: async () => {
            claims += 1;
            return "enr_1";
          },
          onEnrollmentClaimed: (id) => recorded.push(id),
        },
      ),
    (error: unknown) => error instanceof OrgHandleValidationError && error.kind === "invalid",
  );
  await assert.rejects(
    () =>
      prepareOrganizationCreation(
        { ...baseInput, slug: "taken" },
        {
          lookup,
          isPlatformAdminUser: async () => {
            adminChecks += 1;
            return false;
          },
          claimEnrollment: async () => {
            claims += 1;
            return "enr_1";
          },
          onEnrollmentClaimed: (id) => recorded.push(id),
        },
      ),
    (error: unknown) => error instanceof OrgHandleValidationError && error.kind === "taken",
  );
  assert.equal(adminChecks, 0);
  assert.equal(claims, 0);
  assert.deepEqual(recorded, []);

  // Platform admins create organizations without claiming an enrollment and keep forged markers stripped.
  const adminPrepared = await prepareOrganizationCreation(
    { ...baseInput, slug: " Fresh-Team " },
    {
      lookup,
      isPlatformAdminUser: async () => true,
      claimEnrollment: async () => {
        claims += 1;
        return "enr_should_not_claim";
      },
      onEnrollmentClaimed: (id) => recorded.push(id),
    },
  );
  assert.equal(claims, 0);
  assert.deepEqual(recorded, []);
  assert.equal(adminPrepared.slug, "fresh-team");
  assert.equal(adminPrepared.enrollmentId, null);
  assert.deepEqual(adminPrepared.metadata, { custom: "keep" });

  // Missing enrollment rejects cleanly with EnrollmentRequiredError.
  await assert.rejects(
    () =>
      prepareOrganizationCreation(
        { ...baseInput, slug: "fresh" },
        {
          lookup,
          isPlatformAdminUser: async () => false,
          claimEnrollment: async () => null,
        },
      ),
    (error: unknown) => error instanceof EnrollmentRequiredError,
  );

  // Valid enrolled creation claims once and notifies the rollback tracker.
  const enrolledPrepared = await prepareOrganizationCreation(
    { ...baseInput, slug: "Fresh" },
    {
      lookup,
      isPlatformAdminUser: async () => false,
      claimEnrollment: async () => {
        claims += 1;
        return "enr_42";
      },
      onEnrollmentClaimed: (id) => recorded.push(id),
    },
  );
  assert.equal(claims, 1);
  assert.deepEqual(recorded, ["enr_42"]);
  assert.deepEqual(enrolledPrepared, {
    slug: "fresh",
    enrollmentId: "enr_42",
    metadata: { custom: "keep", enrollmentId: "enr_42" },
  });
});

test("runWithEnrollmentRollback releases only failed or thrown runs after claiming", async () => {
  const released: string[] = [];
  const release = async (id: string) => {
    released.push(id);
  };

  // Non-OK responses (e.g. 409/500 concurrent slug collision) roll back claimed enrollment.
  const conflict = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_conflict");
    return new Response("conflict", { status: 409 });
  }, release);
  assert.equal(conflict.status, 409);

  const serverErr = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_500");
    return new Response("error", { status: 500 });
  }, release);
  assert.equal(serverErr.status, 500);

  // Thrown errors also roll back and rethrow.
  await assert.rejects(
    () =>
      runWithEnrollmentRollback(async () => {
        recordClaimedEnrollmentForRollback("enr_throw");
        throw new Error("boom");
      }, release),
    /boom/,
  );

  // Successful 2xx responses keep the claim intact.
  const ok = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_ok");
    return new Response("created", { status: 201 });
  }, release);
  assert.equal(ok.status, 201);

  // Failed pre-claim responses without an enrollment claim do not trigger rollback.
  const invalid = await runWithEnrollmentRollback(async () => new Response("bad", { status: 400 }), release);
  assert.equal(invalid.status, 400);

  assert.deepEqual(released, ["enr_conflict", "enr_500", "enr_throw"]);
});
