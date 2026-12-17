import "server-only";
import { notFound } from "next/navigation";
import { mayCreateWorkspace } from "@/lib/enrollment";
import { hasPendingEnrollment, isPlatformAdminUser } from "@/lib/server/enrollment";
import { currentUser } from "@/lib/server/session";

export type PlatformAdmin = { id: string; email: string; name: string };

/**
 * The signed-in GitFacet admin (owner or admin of GitFacet's own workspace, GITFACET_ADMIN_ORG_ID),
 * or `null` for anyone else, signed out included.
 */
export async function currentPlatformAdmin(): Promise<PlatformAdmin | null> {
  const user = await currentUser();
  if (!user || !(await isPlatformAdminUser(user.id, user.emailVerified))) return null;
  return { id: user.id, email: user.email, name: user.name };
}

/** For the admin console: anyone else gets the same 404 as for a page that does not exist. */
export async function requirePlatformAdmin(): Promise<PlatformAdmin> {
  const admin = await currentPlatformAdmin();
  if (!admin) notFound();
  return admin;
}

/** Whether the signed-in person may create a workspace (same rule as the Better Auth hook). */
export async function canCreateWorkspace(): Promise<boolean> {
  const user = await currentUser();
  if (!user) return false;
  const [platformAdmin, pendingEnrollment] = await Promise.all([isPlatformAdminUser(user.id, user.emailVerified), hasPendingEnrollment(user.email)]);
  return mayCreateWorkspace({ emailVerified: user.emailVerified, platformAdmin, pendingEnrollment });
}
