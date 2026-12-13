import "server-only";
import { auth, clerkClient, currentUser } from "@clerk/nextjs/server";
import type { MachineClient } from "@/lib/service-accounts";
import type { Member, TeamClient } from "@/lib/team";
import type { OrgNamer } from "@/lib/workspace-settings";

/** All Clerk organizations the user belongs to (full pagination). */
export async function listUserOrgIds(userId: string): Promise<string[]> {
  const client = await clerkClient();
  const out: string[] = [];
  for (let offset = 0; offset < 2000; offset += 100) {
    const { data } = await client.users.getOrganizationMembershipList({ userId, limit: 100, offset });
    out.push(...data.map((m) => m.organization.id));
    if (data.length < 100) break;
  }
  return out;
}

export async function isOrgAdmin(userId: string, orgId: string): Promise<boolean> {
  const client = await clerkClient();
  const { data } = await client.organizations.getOrganizationMembershipList({ organizationId: orgId, userId: [userId], limit: 1 });
  return data.some((m) => m.publicUserData?.userId === userId && m.role === "org:admin");
}

export async function getOrg(orgId: string): Promise<{ slug: string | null; name: string }> {
  const client = await clerkClient();
  const org = await client.organizations.getOrganization({ organizationId: orgId });
  return { slug: org.slug ?? null, name: org.name };
}

/** Renames the Clerk organization behind a workspace. */
export function orgNamer(): OrgNamer {
  return {
    async rename(orgId, name) {
      const client = await clerkClient();
      await client.organizations.updateOrganization(orgId, { name });
    },
  };
}

/** Current request session, or `null` if no user is signed in. */
export async function currentSession(): Promise<{ userId: string; orgId: string | null; orgRole: string | null } | null> {
  const { userId, orgId, orgRole } = await auth();
  if (!userId) return null;
  return { userId, orgId: orgId ?? null, orgRole: orgRole ?? null };
}

/** The signed-in person's Clerk id and verified emails, or `null` without a session. */
export async function currentIdentity(): Promise<{ sub: string; emails: string[] } | null> {
  const user = await currentUser();
  if (!user) return null;
  const emails = user.emailAddresses.filter((e) => e.verification?.status === "verified").map((e) => e.emailAddress);
  return { sub: user.id, emails };
}

// ---------------------------------------------------------------------------
// Team (members and invitations): Clerk implementation of TeamClient.
// ---------------------------------------------------------------------------

function clerkErrorCode(err: unknown): string | null {
  const errors = (err as { errors?: { code?: string }[] } | null)?.errors;
  return errors?.[0]?.code ?? null;
}

export function teamClient(): TeamClient {
  return {
    async listMembers(orgId) {
      const client = await clerkClient();
      const out: Member[] = [];
      for (let offset = 0; offset < 1000; offset += 100) {
        const { data } = await client.organizations.getOrganizationMembershipList({ organizationId: orgId, limit: 100, offset });
        for (const m of data) {
          const u = m.publicUserData;
          if (!u?.userId) continue;
          const name = [u.firstName, u.lastName].filter(Boolean).join(" ") || u.identifier || "—";
          out.push({ userId: u.userId, name, email: u.identifier?.includes("@") ? u.identifier : null, role: m.role, imageUrl: u.imageUrl || null });
        }
        if (data.length < 100) break;
      }
      return out;
    },
    async listInvitations(orgId) {
      const client = await clerkClient();
      const { data } = await client.organizations.getOrganizationInvitationList({ organizationId: orgId, status: ["pending"], limit: 100 });
      return data.map((i) => ({ id: i.id, email: i.emailAddress, role: i.role, createdAt: i.createdAt }));
    },
    async invite(orgId, inviterUserId, email, role) {
      const client = await clerkClient();
      const appUrl = process.env.APP_URL?.replace(/\/+$/, "");
      try {
        await client.organizations.createOrganizationInvitation({
          organizationId: orgId,
          inviterUserId,
          emailAddress: email,
          role,
          // The email link lands on our sign-up page, which accepts the invitation.
          redirectUrl: appUrl ? `${appUrl}/sign-up` : undefined,
        });
        return "ok";
      } catch (err) {
        const code = clerkErrorCode(err);
        if (code && /duplicate|already/.test(code)) return "duplicate";
        throw err;
      }
    },
    async revoke(orgId, invitationId, requestingUserId) {
      const client = await clerkClient();
      await client.organizations.revokeOrganizationInvitation({ organizationId: orgId, invitationId, requestingUserId });
    },
  };
}

// ---------------------------------------------------------------------------
// Machines (service accounts): Clerk implementation of MachineClient.
// ---------------------------------------------------------------------------

/** Clerk machines and their M2M JWTs. Tokens never pass through logs. */
export function machineClient(): MachineClient {
  return {
    async create(name) {
      const client = await clerkClient();
      const m = await client.machines.create({ name: name.slice(0, 120), defaultTokenTtl: 3600 });
      return m.id;
    },
    async remove(machineId) {
      const client = await clerkClient();
      await client.machines.delete(machineId);
    },
    async mintJwt(machineId, seconds) {
      const client = await clerkClient();
      const { secret } = await client.machines.getSecretKey(machineId);
      const t = await client.m2m.createToken({ machineSecretKey: secret, tokenFormat: "jwt", secondsUntilExpiration: seconds });
      if (!t.token) throw new Error("Clerk returned no token");
      return { token: t.token, expiresAt: t.expiration ?? Date.now() + seconds * 1000 };
    },
  };
}
