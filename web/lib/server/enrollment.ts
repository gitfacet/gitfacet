import "server-only";
import { randomBytes } from "node:crypto";
import { query, withTransaction, type Queryable } from "@/lib/server/db";
import { ENROLLMENT_DAYS, isPlatformAdmin, type Enrollment } from "@/lib/enrollment";

// Postgres side of the beta's workspace approval (migration 0006): anyone may create an account, an
// enrollment lets its email create one workspace. Used by the Better Auth hooks in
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

const PENDING = "revoked_at IS NULL AND used_at IS NULL AND organization_id IS NULL AND expires_at > now()";

/** A pending GitFacet enrollment (lets this email create one workspace). */
export async function hasPendingEnrollment(email: string): Promise<boolean> {
  const { rows } = await query(`SELECT 1 FROM workspace_enrollments WHERE lower(email) = lower($1) AND ${PENDING} LIMIT 1`, [email]);
  return rows.length > 0;
}

/** An account that waits for a GitFacet admin: verified, with no workspace and no way to get one yet. */
export type PendingAccount = { id: string; email: string; name: string; createdAt: Date };

const PENDING_ACCOUNTS = `SELECT u.id, u.email, u.name, u."createdAt" FROM "user" u
    WHERE u."emailVerified" = true
      AND NOT EXISTS (SELECT 1 FROM "member" m WHERE m."userId" = u.id)
      AND NOT EXISTS (SELECT 1 FROM workspace_enrollments e WHERE lower(e.email) = lower(u.email) AND ${PENDING})
      AND NOT EXISTS (SELECT 1 FROM "invitation" i WHERE lower(i.email) = lower(u.email) AND i.status = 'pending' AND i."expiresAt" > now())`;

/** The accounts waiting for approval, newest first. */
export async function listPendingAccounts(limit = 200): Promise<PendingAccount[]> {
  const { rows } = await query<PendingAccount>(`${PENDING_ACCOUNTS} ORDER BY u."createdAt" DESC LIMIT $1`, [limit]);
  return rows;
}

/** The account `userId` when it waits for approval, else null. */
export async function getPendingAccount(userId: string): Promise<PendingAccount | null> {
  const { rows } = await query<PendingAccount>(`${PENDING_ACCOUNTS} AND u.id = $1`, [userId]);
  return rows[0] ?? null;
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

/**
 * Releases a claimed enrollment ONLY when no Better Auth `organization` row exists for it
 * (e.g. a concurrent `organization.slug` unique-constraint failure). Never re-arms an
 * enrollment whose organization was already created.
 */
export async function releaseEnrollmentIfUncreated(enrollmentId: string): Promise<boolean> {
  const { rowCount } = await query(
    `UPDATE workspace_enrollments e
        SET used_at = NULL
      WHERE e.id = $1
        AND e.organization_id IS NULL
        AND e.revoked_at IS NULL
        AND NOT EXISTS (${WORKSPACE_OF_ENROLLMENT})`,
    [enrollmentId],
  );
  return (rowCount ?? 0) > 0;
}

/**
 * Records the workspace created with enrollment `enrollmentId` (read back from the organization's
 * metadata, see ENROLLMENT_METADATA_KEY). Matching by id, not by email or time: an enrollment is
 * only ever tied to the workspace its own claim produced, even if a resend re-armed it meanwhile.
 */
export async function recordEnrolledWorkspace(enrollmentId: string, organizationId: string): Promise<void> {
  await query(`UPDATE workspace_enrollments SET organization_id = $2, used_at = coalesce(used_at, now()) WHERE id = $1 AND organization_id IS NULL`, [enrollmentId, organizationId]);
}

/** Key of the organization metadata entry naming the enrollment a workspace was created with. */
export const ENROLLMENT_METADATA_KEY = "enrollmentId";

/** The enrollment a workspace was created with, from its stored metadata; null for none. */
export async function enrollmentOfWorkspace(organizationId: string): Promise<string | null> {
  const { rows } = await query<{ metadata: string | null }>(`SELECT metadata FROM "organization" WHERE id = $1`, [organizationId]);
  try {
    const value = rows[0]?.metadata ? (JSON.parse(rows[0].metadata) as Record<string, unknown>)[ENROLLMENT_METADATA_KEY] : null;
    return typeof value === "string" ? value : null;
  } catch {
    return null;
  }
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

type EnrollmentInput = { email: string; note: string; invitedBy: string };

async function insertEnrollment(db: Queryable, input: EnrollmentInput): Promise<Enrollment> {
  const id = randomBytes(24).toString("base64url");
  const { rows } = await db.query<Row>(
    `INSERT INTO workspace_enrollments (id, email, note, invited_by, expires_at)
     VALUES ($1, $2, $3, $4, now() + make_interval(days => $5)) RETURNING *`,
    [id, input.email, input.note, input.invitedBy, ENROLLMENT_DAYS],
  );
  return toEnrollment(rows[0]);
}

export const createEnrollment = (input: EnrollmentInput): Promise<Enrollment> => insertEnrollment({ query }, input);

/**
 * Enrolls `email` unless it already has a pending enrollment (then null). The lock is per email and
 * held until the transaction ends: of two calls at the same time, the second sees the first's row.
 */
export async function createEnrollmentIfNonePending(input: EnrollmentInput): Promise<Enrollment | null> {
  return withTransaction(async (tx) => {
    await tx.query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", [`workspace-enrollment:${input.email.toLowerCase()}`]);
    const { rows } = await tx.query(`SELECT 1 FROM workspace_enrollments WHERE lower(email) = lower($1) AND ${PENDING} LIMIT 1`, [input.email]);
    return rows.length ? null : insertEnrollment(tx, input);
  });
}

/** Revokes an enrollment that has no workspace yet; false if it has one, was revoked or is unknown. */
export async function revokeEnrollment(id: string): Promise<boolean> {
  const { rowCount } = await query(`UPDATE workspace_enrollments SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL AND organization_id IS NULL`, [id]);
  return (rowCount ?? 0) > 0;
}

/**
 * The workspace created with enrollment `e` (the enrollment row): the one whose metadata names it.
 * Better Auth writes metadata with JSON.stringify, so the entry reads `"enrollmentId":"<id>"`.
 */
const WORKSPACE_OF_ENROLLMENT = `SELECT o.id FROM "organization" o
    WHERE position(('"${ENROLLMENT_METADATA_KEY}":' || to_json(e.id)::text) in coalesce(o.metadata, '')) > 0
    ORDER BY o."createdAt" LIMIT 1`;

/** A claim this recent may belong to a workspace creation still running: not re-armed yet. */
const CLAIM_SETTLED = `(e.used_at IS NULL OR e.used_at < now() - interval '1 minute')`;

export type RenewResult =
  | { status: "renewed"; enrollment: Enrollment }
  /** It did produce a workspace, which is now recorded: nothing to resend. */
  | { status: "recorded" }
  /** Claimed less than a minute ago: a workspace creation may still be running. */
  | { status: "in_progress" }
  /** Revoked, unknown, or it has a workspace. */
  | { status: "unavailable" };

/**
 * Gives an enrollment without a workspace a fresh validity period (for a resend). A claimed one
 * ("incomplete") becomes usable again only when no workspace came out of the claim: if one did
 * (the creation succeeded but recording it failed), it is recorded instead, so one enrollment never
 * yields two workspaces.
 */
export async function renewEnrollment(id: string): Promise<RenewResult> {
  const recorded = await query(
    `UPDATE workspace_enrollments e SET organization_id = (${WORKSPACE_OF_ENROLLMENT}), used_at = coalesce(e.used_at, now())
      WHERE e.id = $1 AND e.organization_id IS NULL AND EXISTS (${WORKSPACE_OF_ENROLLMENT})`,
    [id],
  );
  if (recorded.rowCount) return { status: "recorded" };
  const { rows } = await query<Row>(
    `UPDATE workspace_enrollments e SET expires_at = now() + make_interval(days => $2), used_at = NULL
      WHERE e.id = $1 AND e.revoked_at IS NULL AND e.organization_id IS NULL AND ${CLAIM_SETTLED} RETURNING *`,
    [id, ENROLLMENT_DAYS],
  );
  if (rows[0]) return { status: "renewed", enrollment: toEnrollment(rows[0]) };
  const { rows: recent } = await query(`SELECT 1 FROM workspace_enrollments e WHERE e.id = $1 AND e.revoked_at IS NULL AND e.organization_id IS NULL AND NOT ${CLAIM_SETTLED}`, [id]);
  return recent.length ? { status: "in_progress" } : { status: "unavailable" };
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
