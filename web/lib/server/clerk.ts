import "server-only";
import { auth, clerkClient } from "@clerk/nextjs/server";

/** Toutes les organisations Clerk de l'utilisateur (pagination complète). */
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

/** Session de la requête courante, ou `null` sans utilisateur connecté. */
export async function currentSession(): Promise<{ userId: string; orgId: string | null; orgRole: string | null } | null> {
  const { userId, orgId, orgRole } = await auth();
  if (!userId) return null;
  return { userId, orgId: orgId ?? null, orgRole: orgRole ?? null };
}
