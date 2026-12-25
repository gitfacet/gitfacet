import "server-only";
import type { Role } from "@/lib/team";
import { newId } from "./auth";
import { query, withTransaction } from "./db";
import { appRole } from "./session";

// Invitations seen by the person invited, for callers without a browser session (Better Auth's own
// endpoints need one). An invitation belongs to the caller when it names their verified email; any
// other one answers like one that does not exist.

/** Better Auth's default `membershipLimit`, which its own accept endpoint applies. */
const MEMBERSHIP_LIMIT = 100;

const PENDING = `i.status = 'pending' AND i."expiresAt" > now()`;

export type ReceivedInvitation = {
  id: string;
  organizationId: string;
  workspaceSlug: string | null;
  workspaceName: string;
  role: Role;
  expiresAt: Date;
};

export async function listReceivedInvitations(email: string): Promise<ReceivedInvitation[]> {
  const { rows } = await query<{ id: string; organizationId: string; slug: string | null; name: string; role: string | null; expiresAt: Date }>(
    `SELECT i.id, i."organizationId", w.slug, o.name, i.role, i."expiresAt"
       FROM "invitation" i
       JOIN "organization" o ON o.id = i."organizationId"
       LEFT JOIN workspaces w ON w.org_id = o.id
      WHERE lower(i.email) = lower($1) AND ${PENDING}
      ORDER BY i."createdAt", i.id LIMIT 100`,
    [email],
  );
  return rows.map((r) => ({
    id: r.id,
    organizationId: r.organizationId,
    workspaceSlug: r.slug,
    workspaceName: r.name,
    role: appRole(r.role) ?? "org:member",
    expiresAt: r.expiresAt,
  }));
}

export type AcceptResult =
  /** `joined` is false for someone who was already a member: their role stays as it was. */
  { status: "accepted"; organizationId: string; joined: boolean; role: string } | { status: "not_found" } | { status: "workspace_full" };

/** Joins the workspace and uses up the invitation, both or neither. */
export async function acceptReceivedInvitation(userId: string, invitationId: string): Promise<AcceptResult> {
  return withTransaction(async (tx) => {
    // Locks the person first, so that two invitations to one workspace never add them twice.
    const { rows: [user] } = await tx.query<{ email: string }>(`SELECT email FROM "user" WHERE id = $1 AND "emailVerified" = true FOR UPDATE`, [userId]);
    if (!user) return { status: "not_found" };
    const { rows: [invitation] } = await tx.query<{ organizationId: string; role: string | null }>(
      `SELECT i."organizationId", i.role FROM "invitation" i WHERE i.id = $1 AND lower(i.email) = lower($2) AND ${PENDING} FOR UPDATE`,
      [invitationId, user.email],
    );
    if (!invitation) return { status: "not_found" };
    const { organizationId } = invitation;
    const { rows: [current] } = await tx.query<{ role: string }>(`SELECT role FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 LIMIT 1`, [organizationId, userId]);
    const role = current?.role ?? (invitation.role || "member");
    if (!current) {
      // Locks the workspace, so that two people never take its last place.
      await tx.query(`SELECT 1 FROM "organization" WHERE id = $1 FOR UPDATE`, [organizationId]);
      const { rows: [members] } = await tx.query<{ count: number }>(`SELECT count(*)::int AS count FROM "member" WHERE "organizationId" = $1`, [organizationId]);
      if (members.count >= MEMBERSHIP_LIMIT) return { status: "workspace_full" };
      await tx.query(`INSERT INTO "member" ("id", "organizationId", "userId", "role", "createdAt") VALUES ($1, $2, $3, $4, now())`, [newId("member"), organizationId, userId, role]);
    }
    await tx.query(`UPDATE "invitation" SET status = 'accepted' WHERE id = $1`, [invitationId]);
    return { status: "accepted", organizationId, joined: !current, role };
  });
}

/** False when the invitation is not the caller's, or no longer pending. */
export async function rejectReceivedInvitation(email: string, invitationId: string): Promise<boolean> {
  const { rowCount } = await query(`UPDATE "invitation" i SET status = 'rejected' WHERE i.id = $1 AND lower(i.email) = lower($2) AND ${PENDING}`, [invitationId, email]);
  return (rowCount ?? 0) > 0;
}
