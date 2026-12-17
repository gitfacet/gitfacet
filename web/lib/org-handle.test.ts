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

test("runWithEnrollmentRollback releases only on definitive rejections, not ambiguous timeouts or successes", async () => {
  const released: string[] = [];
  const takenHandles = new Set<string>();
  const deps = {
    releaseEnrollment: async (id: string) => {
      released.push(id);
    },
    isHandleTaken: async (slug: string) => takenHandles.has(slug),
  };

  // 4xx rejection (e.g. 409) rolls back immediately.
  const conflict = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_409", "free");
    return new Response("conflict", { status: 409 });
  }, deps);
  assert.equal(conflict.status, 409);

  // 500 when the contested handle is confirmed taken (race won by concurrent insert) rolls back.
  takenHandles.add("raced");
  const raced500 = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_raced_500", "raced");
    return new Response("error", { status: 500 });
  }, deps);
  assert.equal(raced500.status, 500);

  // Ambiguous 503/timeout when the handle is NOT taken must not bypass CLAIM_SETTLED.
  const ambiguous503 = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_ambiguous_503", "still-free");
    return new Response("unavailable", { status: 503 });
  }, deps);
  assert.equal(ambiguous503.status, 503);

  // Thrown 23505 unique-violation (direct or in cause) rolls back immediately and rethrows.
  await assert.rejects(
    () =>
      runWithEnrollmentRollback(async () => {
        recordClaimedEnrollmentForRollback("enr_23505", "free");
        throw Object.assign(new Error("unique"), { cause: { code: "23505" } });
      }, deps),
    /unique/,
  );

  // Thrown ambiguous network/query timeout without taken handle keeps CLAIM_SETTLED intact.
  await assert.rejects(
    () =>
      runWithEnrollmentRollback(async () => {
        recordClaimedEnrollmentForRollback("enr_timeout", "still-free");
        throw new Error("query timeout");
      }, deps),
    /query timeout/,
  );

  // Successful 2xx response keeps the claim intact even if the handle now exists!
  const ok = await runWithEnrollmentRollback(async () => {
    recordClaimedEnrollmentForRollback("enr_ok", "raced");
    return new Response("created", { status: 201 });
  }, deps);
  assert.equal(ok.status, 201);

  // Pre-claim 4xx without claiming an enrollment never triggers rollback.
  const invalid = await runWithEnrollmentRollback(async () => new Response("bad", { status: 400 }), deps);
  assert.equal(invalid.status, 400);

  assert.deepEqual(released, ["enr_409", "enr_raced_500", "enr_23505"]);
});
