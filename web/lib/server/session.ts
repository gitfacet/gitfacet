import "server-only";
import { randomBytes } from "node:crypto";
import { headers } from "next/headers";
import { authHeaders } from "@/lib/client-ip";
import { redirect } from "next/navigation";
import { auth, withoutInvitationEmail, hasActiveWorkspaceMembership, issuerUrl } from "@/lib/server/auth";
import { currentIdentityFromSession } from "@/lib/oauth-membership";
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
  const requestHeaders = authHeaders(await headers());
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

/** The signed-in person, or `null` without a session. */
export async function currentUser(): Promise<{ id: string; email: string; emailVerified: boolean; name: string } | null> {
  const s = await rawSession();
  if (!s) return null;
  return { id: s.user.id, email: s.user.email, emailVerified: s.user.emailVerified, name: s.user.name };
}

/** The signed-in person's id and verified emails, or `null` without a session. */
export async function currentIdentity(): Promise<{ sub: string; emails: string[]; iss?: string } | null> {
  const s = await rawSession();
  // A Better Auth session may outlive a workspace membership. Do not let a removed member use a
  // still-valid browser session to derive an OIDC identity or mint credentials through a caller
  // that only needs the identity. Membership is checked against the live Better Auth table.
  return currentIdentityFromSession(s, hasActiveWorkspaceMembership, issuerUrl());
}

/** A session for pages that require membership in at least one workspace. */
export async function requireWorkspaceSession(): Promise<Session> {
  const s = await currentSession();
  if (!s || !(await hasActiveWorkspaceMembership(s.userId))) redirect("/sign-in");
  return s;
}

/**
 * Mints the short-lived OIDC token used when the web app writes through the GitFacet gateway.
 * The token represents the current session user, so the gateway evaluates the repository ACL for
 * that caller instead of accepting the web service's installation credentials.
 */
export async function mintIdentityToken(identity: { sub: string; emails: string[] }): Promise<string> {
  const now = Math.floor(Date.now() / 1000);
  const email = identity.emails[0];
  const { token } = await auth().api.signJWT({
    body: {
      payload: {
        iss: issuerUrl(),
        sub: identity.sub,
        ...(email ? { email, email_verified: true } : {}),
        aud: process.env.GITACL_OIDC_AUDIENCE || "gfct",
        iat: now,
        exp: now + 900,
      },
    },
  });
  return token;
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
      await auth().api.updateOrganization({ headers: authHeaders(await headers()), body: { organizationId: orgId, data: { name } } });
    },
  };
}

// ---------------------------------------------------------------------------
// Team (members and invitations).
// ---------------------------------------------------------------------------

/**
 * SQL condition on `u`: an account made at invite time (reserveAccount) that nobody took over. Signing in
 * proves the email (code or Google) and verifies it; a password sign-up adds an account row; either makes
 * it a real account. Kept while any pending invitation, in any workspace, still names the email.
 */
export const RESERVED_ACCOUNT = `u."emailVerified" = false
   AND NOT EXISTS (SELECT 1 FROM "account" a WHERE a."userId" = u.id)
   AND NOT EXISTS (SELECT 1 FROM "session" s WHERE s."userId" = u.id)
   AND NOT EXISTS (SELECT 1 FROM "member" m WHERE m."userId" = u.id)
   AND NOT EXISTS (SELECT 1 FROM "invitation" i WHERE lower(i.email) = u.email AND i.status = 'pending' AND i."expiresAt" > now())`;

/** `requestHeaders`: what Better Auth reads the session and the address from, the current request's by default. */
export function teamClient(requestHeaders: () => Promise<Headers> = async () => authHeaders(await headers())): TeamClient {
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
      // The account of the invited email (made by reserveAccount, or one they already had).
      const { rows } = await query<{ id: string; email: string; role: string | null; createdAt: Date; userId: string | null }>(
        `SELECT i.id, i.email, i.role, i."createdAt", u.id AS "userId"
           FROM "invitation" i LEFT JOIN "user" u ON u.email = lower(i.email)
          WHERE i."organizationId" = $1 AND i.status = 'pending' AND i."expiresAt" > now()
          ORDER BY i."createdAt" LIMIT 100`,
        [orgId],
      );
      return rows.map((r) => ({
        id: r.id,
        email: r.email,
        role: appRole(r.role) ?? "org:member",
        createdAt: new Date(r.createdAt).getTime(),
        ...(r.userId ? { userId: r.userId } : {}),
      }));
    },
    async invite(orgId, _inviterUserId, email, role, notify) {
      try {
        const from = await requestHeaders();
        const create = () => auth().api.createInvitation({ headers: from, body: { organizationId: orgId, email, role: authRole(role) } });
        await (notify ? create() : withoutInvitationEmail(create));
        return "ok";
      } catch (err) {
        const msg = String((err as { body?: { code?: string }; message?: string })?.body?.code ?? (err as Error)?.message ?? "");
        if (/ALREADY|already/.test(msg)) return "duplicate";
        throw err;
      }
    },
    async reserveAccount(email) {
      const ctx = await auth().$context;
      const address = email.toLowerCase();
      if (await ctx.internalAdapter.findUserByEmail(address)) return;
      try {
        // No name, no sign-in method, email not verified: see RESERVED_ACCOUNT.
        await ctx.internalAdapter.createUser({ email: address, name: "", emailVerified: false }, { method: "admin" });
      } catch (err) {
        // Invited twice at the same moment: the other request made it.
        if (!(await ctx.internalAdapter.findUserByEmail(address))) throw err;
      }
    },
    async revoke(orgId, invitationId) {
      // Scoped to the organization: an id from another workspace is treated as missing.
      const { rows } = await query<{ email: string }>(`SELECT email FROM "invitation" WHERE id = $1 AND "organizationId" = $2`, [invitationId, orgId]);
      if (!rows[0]) return;
      await auth().api.cancelInvitation({ headers: await requestHeaders(), body: { invitationId } });
      // The account made for this invitation goes too, if nobody ever used it and no other invitation names it.
      try {
        await query(`DELETE FROM "user" u WHERE u.email = lower($1) AND ${RESERVED_ACCOUNT}`, [rows[0].email]);
      } catch (err) {
        console.error("team: keeping a reserved account:", (err as Error).message);
      }
    },
    async setRole(orgId, userId, role) {
      // Better Auth takes the membership's own id; looked up within the organization only.
      const { rows } = await query<{ id: string }>(`SELECT id FROM "member" WHERE "userId" = $1 AND "organizationId" = $2`, [userId, orgId]);
      if (!rows[0]) throw new Error("member not found");
      await auth().api.updateMemberRole({ headers: await requestHeaders(), body: { organizationId: orgId, memberId: rows[0].id, role: authRole(role) } });
    },
    async remove(orgId, userId) {
      // Every row: nothing in the schema forbids a second one, and it would keep the access.
      const { rows } = await query<{ id: string }>(`SELECT id FROM "member" WHERE "userId" = $1 AND "organizationId" = $2`, [userId, orgId]);
      for (const { id } of rows) {
        await auth().api.removeMember({ headers: await requestHeaders(), body: { organizationId: orgId, memberIdOrEmail: id } });
      }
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
    async mintJwt(machineId, seconds, secretId, extraClaims) {
      const now = Math.floor(Date.now() / 1000);
      const exp = now + Math.min(Math.max(seconds, 60), 3600);
      const { token } = await auth().api.signJWT({ body: { payload: { iss: issuerUrl(), sub: machineId, iat: now, exp, ...(secretId ? { secret_id: secretId } : {}), ...(extraClaims || {}) } } });
      return { token, expiresAt: exp * 1000 };
    },
  };
}
