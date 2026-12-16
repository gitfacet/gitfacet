// Invite-only beta rules. Who may create an account, who may create a workspace, and who is a
// GitFacet admin. Pure functions: lib/server/enrollment.ts feeds them from Postgres.
//
// GitFacet admins are the owners and admins of one workspace, GitFacet's own, pinned by its
// organization id (GITFACET_ADMIN_ORG_ID). They are managed from that workspace's team settings.

import { isValidEmail } from "./request-access.ts";

/** Days an enrollment link stays valid. */
export const ENROLLMENT_DAYS = 14;
export const NOTE_MAX = 500;

/** Shown when someone without an invitation tries to create an account or a workspace. */
export const INVITE_ONLY_MESSAGE = "GitFacet is invite-only during the beta. Request access and we'll reach out.";

/** Error code put in the sign-in URL when Google sign-in is refused for lack of an invitation. */
export const INVITE_ONLY_CODE = "invite_only";

export type Enrollment = {
  id: string;
  email: string;
  note: string;
  invitedBy: string;
  createdAt: Date;
  expiresAt: Date;
  revokedAt: Date | null;
  usedAt: Date | null;
  organizationId: string | null;
};

/**
 * `incomplete`: claimed when a workspace creation started, but no workspace was recorded (the
 * creation failed after the claim). An admin can resend it, which makes it usable again.
 */
export type EnrollmentStatus = "pending" | "used" | "incomplete" | "revoked" | "expired";

export function enrollmentStatus(e: Pick<Enrollment, "expiresAt" | "revokedAt" | "usedAt" | "organizationId">, now = new Date()): EnrollmentStatus {
  if (e.usedAt && e.organizationId) return "used";
  if (e.revokedAt) return "revoked";
  if (e.usedAt) return "incomplete";
  if (e.expiresAt.getTime() <= now.getTime()) return "expired";
  return "pending";
}

/**
 * A GitFacet admin: owner or admin of the pinned GitFacet workspace, with a verified email. No
 * pinned workspace (GITFACET_ADMIN_ORG_ID unset): nobody.
 */
export function isPlatformAdmin(c: { adminOrgId: string | null | undefined; emailVerified: boolean; roleInAdminOrg: string | null | undefined }): boolean {
  if (!c.adminOrgId || !c.emailVerified || !c.roleInAdminOrg) return false;
  // Better Auth roles: "owner", "admin", "member", comma-separated when several.
  return c.roleInAdminOrg.split(",").some((r) => ["owner", "admin"].includes(r.trim()));
}

/**
 * An account may be created for an email with a pending invitation to a workspace or a pending
 * enrollment. Nobody else (invite-only beta).
 */
export function mayCreateAccount(c: { pendingInvitation: boolean; pendingEnrollment: boolean }): boolean {
  return c.pendingInvitation || c.pendingEnrollment;
}

/** A workspace may be created by a GitFacet admin, or by a verified email holding a pending enrollment. */
export function mayCreateWorkspace(c: { emailVerified: boolean; platformAdmin: boolean; pendingEnrollment: boolean }): boolean {
  return c.platformAdmin || (c.emailVerified && c.pendingEnrollment);
}

export type EnrollmentInput = { ok: true; email: string; note: string } | { ok: false; error: string };

export function parseEnrollmentInput(fields: { email?: unknown; note?: unknown }): EnrollmentInput {
  const email = typeof fields.email === "string" ? fields.email.trim().toLowerCase() : "";
  const note = typeof fields.note === "string" ? fields.note.trim() : "";
  if (!isValidEmail(email)) return { ok: false, error: "Enter a valid email address." };
  if (note.length > NOTE_MAX) return { ok: false, error: `Keep the note under ${NOTE_MAX} characters.` };
  return { ok: true, email, note };
}
