import "server-only";
import { clerkClient } from "@clerk/nextjs/server";

export async function isOrgMember(clerkOrgId: string, userId: string): Promise<boolean> {
  const client = await clerkClient();
  const { data } = await client.organizations.getOrganizationMembershipList({
    organizationId: clerkOrgId,
    userId: [userId],
    limit: 1,
  });
  return data.some((m) => m.publicUserData?.userId === userId);
}
