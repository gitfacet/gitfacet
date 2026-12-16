// Invite-only beta: who may create an account or a workspace, and who is a GitFacet admin.
import { test } from "node:test";
import assert from "node:assert/strict";
import { enrollmentStatus, isPlatformAdmin, mayCreateAccount, mayCreateWorkspace, parseEnrollmentInput } from "./enrollment.ts";

test("a GitFacet admin is an owner or admin of the pinned workspace, with a verified email", () => {
  const base = { adminOrgId: "org_gitfacet", emailVerified: true };
  assert.equal(isPlatformAdmin({ ...base, roleInAdminOrg: "owner" }), true);
  assert.equal(isPlatformAdmin({ ...base, roleInAdminOrg: "admin" }), true);
  assert.equal(isPlatformAdmin({ ...base, roleInAdminOrg: "member, admin" }), true);
  // A plain member of GitFacet's workspace is not a GitFacet admin.
  assert.equal(isPlatformAdmin({ ...base, roleInAdminOrg: "member" }), false);
  // Not in the workspace at all.
  assert.equal(isPlatformAdmin({ ...base, roleInAdminOrg: null }), false);
  // An unverified address proves nothing.
  assert.equal(isPlatformAdmin({ ...base, emailVerified: false, roleInAdminOrg: "owner" }), false);
  // No pinned workspace: nobody, whatever their role elsewhere.
  assert.equal(isPlatformAdmin({ adminOrgId: "", emailVerified: true, roleInAdminOrg: "owner" }), false);
  assert.equal(isPlatformAdmin({ adminOrgId: undefined, emailVerified: true, roleInAdminOrg: "owner" }), false);
});

test("an account needs an invitation or an enrollment", () => {
  assert.equal(mayCreateAccount({ pendingInvitation: false, pendingEnrollment: false }), false);
  assert.equal(mayCreateAccount({ pendingInvitation: true, pendingEnrollment: false }), true);
  assert.equal(mayCreateAccount({ pendingInvitation: false, pendingEnrollment: true }), true);
});

test("a workspace needs a verified enrollment or a GitFacet admin", () => {
  assert.equal(mayCreateWorkspace({ emailVerified: true, platformAdmin: false, pendingEnrollment: false }), false);
  assert.equal(mayCreateWorkspace({ emailVerified: true, platformAdmin: false, pendingEnrollment: true }), true);
  assert.equal(mayCreateWorkspace({ emailVerified: false, platformAdmin: false, pendingEnrollment: true }), false);
  assert.equal(mayCreateWorkspace({ emailVerified: true, platformAdmin: true, pendingEnrollment: false }), true);
});

test("enrollment status: used, then revoked, then expired, else pending", () => {
  const now = new Date("2026-12-16T12:00:00Z");
  const later = new Date("2026-12-20T00:00:00Z");
  const earlier = new Date("2026-12-01T00:00:00Z");
  assert.equal(enrollmentStatus({ expiresAt: later, revokedAt: null, usedAt: null }, now), "pending");
  assert.equal(enrollmentStatus({ expiresAt: earlier, revokedAt: null, usedAt: null }, now), "expired");
  assert.equal(enrollmentStatus({ expiresAt: later, revokedAt: earlier, usedAt: null }, now), "revoked");
  assert.equal(enrollmentStatus({ expiresAt: earlier, revokedAt: null, usedAt: earlier }, now), "used");
});

test("enrollment input: lowercased email, optional bounded note", () => {
  assert.deepEqual(parseEnrollmentInput({ email: " CTO@Acme.com ", note: " Acme, 40 devs " }), { ok: true, email: "cto@acme.com", note: "Acme, 40 devs" });
  assert.deepEqual(parseEnrollmentInput({ email: "cto@acme.com" }), { ok: true, email: "cto@acme.com", note: "" });
  assert.equal(parseEnrollmentInput({ email: "nope" }).ok, false);
  assert.equal(parseEnrollmentInput({ email: "cto@acme.com", note: "x".repeat(501) }).ok, false);
});
