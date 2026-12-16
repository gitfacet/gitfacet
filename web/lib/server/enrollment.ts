import "server-only";
import { randomBytes } from "node:crypto";
import { query } from "@/lib/server/db";
import { ENROLLMENT_DAYS, isPlatformAdmin, type Enrollment } from "@/lib/enrollment";

// Postgres side of the invite-only beta (migration 0006). Used by the Better Auth hooks in
// lib/server/auth.ts and by the GitFacet admin console (/admin).

/** Organization id of GitFacet's own workspace: its owners and admins are the GitFacet admins. */
export const adminOrgId = (): string | null => process.env.GITFACET_ADMIN_ORG_ID?.trim() || null;

/** Whether this user is a GitFacet admin (owner or admin of the pinned workspace, verified email). */
export async function isPlatformAdminUser(userId: string, emailVerified: boolean): Promise<boolean> {
  const orgId = adminOrgId();
  if (!orgId || !emailVerified) return false;
  const { rows } = await query<{ role: string }>(`SELECT role FROM "member" WHERE "userId" = $1 AND "organizationId" = $2`, [userId, orgId]);
  return isPlatformAdmin({ adminOrgId: orgId, emailVerified, roleInAdminOrg: rows[0]?.role });
}

const PENDING = "revoked_at IS NULL AND used_at IS NULL AND expires_at > now()";

/** A pending invitation to join an existing workspace. */
export async function hasPendingOrgInvitation(email: string): Promise<boolean> {
  const { rows } = await query(`SELECT 1 FROM "invitation" WHERE lower(email) = lower($1) AND status = 'pending' AND "expiresAt" > now() LIMIT 1`, [email]);
  return rows.length > 0;
}

/** A pending GitFacet enrollment (lets this email create one workspace). */
export async function hasPendingEnrollment(email: string): Promise<boolean> {
  const { rows } = await query(`SELECT 1 FROM workspace_enrollments WHERE lower(email) = lower($1) AND ${PENDING} LIMIT 1`, [email]);
  return rows.length > 0;
}

/**
 * Uses up the oldest pending enrollment of `email`, atomically: two workspaces created at the same
 * time never share one. Returns its id, or null when none is left.
 */
export async function claimEnrollment(email: string): Promise<string | null> {
  const { rows } = await query<{ id: string }>(
    `UPDATE workspace_enrollments SET used_at = now()
      WHERE id = (SELECT id FROM workspace_enrollments WHERE lower(email) = lower($1) AND ${PENDING}
                   ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED)
      RETURNING id`,
    [email],
  );
  return rows[0]?.id ?? null;
}

/** Records the workspace created with the enrollment `email` used last. */
export async function recordEnrolledWorkspace(email: string, organizationId: string): Promise<void> {
  await query(
    `UPDATE workspace_enrollments SET organization_id = $2
      WHERE id = (SELECT id FROM workspace_enrollments WHERE lower(email) = lower($1) AND used_at IS NOT NULL AND organization_id IS NULL
                   ORDER BY used_at DESC LIMIT 1)`,
    [email, organizationId],
  );
}

type Row = {
  id: string;
  email: string;
  note: string;
  invited_by: string;
  created_at: Date;
  expires_at: Date;
  revoked_at: Date | null;
  used_at: Date | null;
  organization_id: string | null;
};

const toEnrollment = (r: Row): Enrollment => ({
  id: r.id,
  email: r.email,
  note: r.note,
  invitedBy: r.invited_by,
  createdAt: r.created_at,
  expiresAt: r.expires_at,
  revokedAt: r.revoked_at,
  usedAt: r.used_at,
  organizationId: r.organization_id,
});

export async function listEnrollments(limit = 200): Promise<Enrollment[]> {
  const { rows } = await query<Row>(`SELECT * FROM workspace_enrollments ORDER BY created_at DESC LIMIT $1`, [limit]);
  return rows.map(toEnrollment);
}

export async function getEnrollment(id: string): Promise<Enrollment | null> {
  const { rows } = await query<Row>(`SELECT * FROM workspace_enrollments WHERE id = $1`, [id]);
  return rows[0] ? toEnrollment(rows[0]) : null;
}

export async function createEnrollment(input: { email: string; note: string; invitedBy: string }): Promise<Enrollment> {
  const id = randomBytes(24).toString("base64url");
  const { rows } = await query<Row>(
    `INSERT INTO workspace_enrollments (id, email, note, invited_by, expires_at)
     VALUES ($1, $2, $3, $4, now() + make_interval(days => $5)) RETURNING *`,
    [id, input.email, input.note, input.invitedBy, ENROLLMENT_DAYS],
  );
  return toEnrollment(rows[0]);
}

/** Revokes an enrollment that has no workspace yet; false if it has one, was revoked or is unknown. */
export async function revokeEnrollment(id: string): Promise<boolean> {
  const { rowCount } = await query(`UPDATE workspace_enrollments SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL AND organization_id IS NULL`, [id]);
  return (rowCount ?? 0) > 0;
}

/**
 * Gives an enrollment without a workspace a fresh validity period (for a resend). An incomplete
 * one (claimed, then the workspace creation failed) becomes usable again.
 */
export async function renewEnrollment(id: string): Promise<Enrollment | null> {
  const { rows } = await query<Row>(
    `UPDATE workspace_enrollments SET expires_at = now() + make_interval(days => $2), used_at = NULL
      WHERE id = $1 AND revoked_at IS NULL AND organization_id IS NULL RETURNING *`,
    [id, ENROLLMENT_DAYS],
  );
  return rows[0] ? toEnrollment(rows[0]) : null;
}

export type WorkspaceSummary = { id: string; name: string; slug: string | null; createdAt: Date; members: number; owners: string[] };

/** Every workspace, newest first, for the admin console. */
export async function listWorkspaces(limit = 500): Promise<WorkspaceSummary[]> {
  const { rows } = await query<{ id: string; name: string; slug: string | null; created_at: Date; members: string; owners: string[] | null }>(
    `SELECT o.id, o.name, w.slug, o."createdAt" AS created_at,
            count(m.id) AS members,
            array_remove(array_agg(u.email) FILTER (WHERE m.role LIKE '%owner%'), NULL) AS owners
       FROM "organization" o
       LEFT JOIN workspaces w ON w.org_id = o.id
       LEFT JOIN "member" m ON m."organizationId" = o.id
       LEFT JOIN "user" u ON u.id = m."userId"
      GROUP BY o.id, o.name, w.slug, o."createdAt"
      ORDER BY o."createdAt" DESC
      LIMIT $1`,
    [limit],
  );
  return rows.map((r) => ({ id: r.id, name: r.name, slug: r.slug, createdAt: r.created_at, members: Number(r.members), owners: r.owners ?? [] }));
}
