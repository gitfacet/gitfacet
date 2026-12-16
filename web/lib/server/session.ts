import "server-only";
import { randomBytes } from "node:crypto";
import { headers } from "next/headers";
import { redirect } from "next/navigation";
import { auth, issuerUrl } from "@/lib/server/auth";
import { query } from "@/lib/server/db";
import type { MachineClient } from "@/lib/service-accounts";
import type { Member, Role, TeamClient } from "@/lib/team";
import type { OrgNamer } from "@/lib/workspace-settings";

// Sessions, organizations and machines, backed by Better Auth (lib/server/auth.ts). The rest of the
// app speaks in `org:admin` / `org:member`: Better Auth's `owner` and `admin` are `org:admin`.

export type Session = { userId: string; orgId: string | null; orgRole: string | null };

/** App role for a Better Auth member role (several roles are comma-separated). */
export function appRole(role: string | null | undefined): Role | null {
  if (!role) return null;
  const roles = role.split(",").map((r) => r.trim());
  return roles.includes("owner") || roles.includes("admin") ? "org:admin" : "org:member";
}

/** Whether a Better Auth member role includes `owner` (the creator role, lib/server/auth.ts). */
export const isOwner = (role: string | null | undefined) => !!role && role.split(",").some((r) => r.trim() === "owner");

const authRole = (role: Role): "admin" | "member" => (role === "org:admin" ? "admin" : "member");

async function memberRole(userId: string, orgId: string): Promise<Role | null> {
  const { rows } = await query<{ role: string }>(`SELECT role FROM "member" WHERE "userId" = $1 AND "organizationId" = $2`, [userId, orgId]);
  return appRole(rows[0]?.role);
}

async function rawSession() {
  // Headers first: reading them marks the page as rendered on demand. The image build has no
  // DATABASE_URL, so auth() must not run while Next.js prerenders.
  const requestHeaders = await headers();
  return auth().api.getSession({ headers: requestHeaders });
}

/** Current request session, or `null` if no user is signed in. */
export async function currentSession(): Promise<Session | null> {
  const s = await rawSession();
  if (!s) return null;
  const orgId = (s.session as { activeOrganizationId?: string | null }).activeOrganizationId ?? null;
  // The active organization only counts while the user is still a member of it.
  const orgRole = orgId ? await memberRole(s.user.id, orgId) : null;
  return { userId: s.user.id, orgId: orgRole ? orgId : null, orgRole };
}

/** Like `currentSession`, but sends a signed-out visitor to sign-in. */
export async function requireSession(): Promise<Session> {
  const s = await currentSession();
  if (!s) redirect("/sign-in");
  return s;
}

/** The signed-in person's id and verified emails, or `null` without a session. */
export async function currentIdentity(): Promise<{ sub: string; emails: string[] } | null> {
  const s = await rawSession();
  if (!s) return null;
  return { sub: s.user.id, emails: s.user.emailVerified ? [s.user.email] : [] };
}

/** All organizations the user belongs to. */
export async function listUserOrgIds(userId: string): Promise<string[]> {
  const { rows } = await query<{ organizationId: string }>(`SELECT "organizationId" FROM "member" WHERE "userId" = $1 ORDER BY "createdAt"`, [userId]);
  return rows.map((r) => r.organizationId);
}

export async function isOrgAdmin(userId: string, orgId: string): Promise<boolean> {
  return (await memberRole(userId, orgId)) === "org:admin";
}

export async function getOrg(orgId: string): Promise<{ slug: string | null; name: string }> {
  const { rows } = await query<{ slug: string | null; name: string }>(`SELECT slug, name FROM "organization" WHERE id = $1`, [orgId]);
  if (!rows[0]) throw new Error("organization not found");
  return rows[0];
}

/** Renames the organization behind a workspace (Better Auth checks the caller's role again). */
export function orgNamer(): OrgNamer {
  return {
    async rename(orgId, name) {
      await auth().api.updateOrganization({ headers: await headers(), body: { organizationId: orgId, data: { name } } });
    },
  };
}

// ---------------------------------------------------------------------------
// Team (members and invitations).
// ---------------------------------------------------------------------------

export function teamClient(): TeamClient {
  return {
    async listMembers(orgId) {
      const { rows } = await query<{ userId: string; role: string; name: string; email: string; emailVerified: boolean; image: string | null }>(
        `SELECT m."userId", m.role, u.name, u.email, u."emailVerified", u.image
           FROM "member" m JOIN "user" u ON u.id = m."userId"
          WHERE m."organizationId" = $1
          ORDER BY m."createdAt" LIMIT 1000`,
        [orgId],
      );
      return rows.map(
        (r): Member => ({
          userId: r.userId,
          name: r.name || r.email,
          email: r.email,
          emailVerified: r.emailVerified,
          role: appRole(r.role) ?? "org:member",
          owner: isOwner(r.role),
          imageUrl: r.image,
        }),
      );
    },
    async listInvitations(orgId) {
      const { rows } = await query<{ id: string; email: string; role: string | null; createdAt: Date }>(
        `SELECT id, email, role, "createdAt" FROM "invitation"
          WHERE "organizationId" = $1 AND status = 'pending' AND "expiresAt" > now()
          ORDER BY "createdAt" LIMIT 100`,
        [orgId],
      );
      return rows.map((r) => ({ id: r.id, email: r.email, role: appRole(r.role) ?? "org:member", createdAt: new Date(r.createdAt).getTime() }));
    },
    async invite(orgId, _inviterUserId, email, role) {
      try {
        await auth().api.createInvitation({ headers: await headers(), body: { organizationId: orgId, email, role: authRole(role) } });
        return "ok";
      } catch (err) {
        const msg = String((err as { body?: { code?: string }; message?: string })?.body?.code ?? (err as Error)?.message ?? "");
        if (/ALREADY|already/.test(msg)) return "duplicate";
        throw err;
      }
    },
    async revoke(orgId, invitationId) {
      // Scoped to the organization: an id from another workspace is treated as missing.
      const { rowCount } = await query(`SELECT 1 FROM "invitation" WHERE id = $1 AND "organizationId" = $2`, [invitationId, orgId]);
      if (!rowCount) return;
      await auth().api.cancelInvitation({ headers: await headers(), body: { invitationId } });
    },
    async setRole(orgId, userId, role) {
      // Better Auth takes the membership's own id; looked up within the organization only.
      const { rows } = await query<{ id: string }>(`SELECT id FROM "member" WHERE "userId" = $1 AND "organizationId" = $2`, [userId, orgId]);
      if (!rows[0]) throw new Error("member not found");
      await auth().api.updateMemberRole({ headers: await headers(), body: { organizationId: orgId, memberId: rows[0].id, role: authRole(role) } });
    },
  };
}

// ---------------------------------------------------------------------------
// Machines (service accounts): ids made here, tokens signed with the issuer's keys.
// ---------------------------------------------------------------------------

/** A new service account id: `mch_` and 32 hexadecimal characters. */
export const newMachineId = () => `mch_${randomBytes(16).toString("hex")}`;

export function machineClient(): MachineClient {
  return {
    async create() {
      return newMachineId();
    },
    async remove() {
      // Nothing outside our database: removing the binding (and its secrets) is the whole job.
    },
    async mintJwt(machineId, seconds) {
      const now = Math.floor(Date.now() / 1000);
      const exp = now + Math.min(Math.max(seconds, 60), 3600);
      const { token } = await auth().api.signJWT({ body: { payload: { iss: issuerUrl(), sub: machineId, iat: now, exp } } });
      return { token, expiresAt: exp * 1000 };
    },
  };
}
