import "server-only";
import { auth } from "@clerk/nextjs/server";
import type { WorkspaceRow } from "@/lib/store";
import { listUserOrgIds } from "./clerk";
import { store } from "./store";

export type WorkspaceAccess =
  /** The workspace of the active Clerk organization: render it. */
  | { kind: "active"; workspace: WorkspaceRow; userId: string; orgId: string; orgRole: string | null }
  /** A workspace of another organization the user belongs to: activate it, then render. */
  | { kind: "switch"; workspace: WorkspaceRow }
  /** Unknown slug, or a workspace the user is not a member of (same answer: no existence leak). */
  | { kind: "none" };

/** Session-free membership lookup used by bearer-authenticated connectors. */
export async function workspaceMembership(userId: string, slug: string): Promise<WorkspaceRow | null> {
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/i.test(slug)) return null;
  const workspace = await store.getWorkspaceBySlug(slug);
  if (!workspace) return null;
  const orgIds = await listUserOrgIds(userId);
  return orgIds.includes(workspace.clerkOrgId) ? workspace : null;
}

/** Resolves the `/<slug>` segment of a workspace URL for the signed-in user. */
export async function workspaceAccess(slug: string): Promise<WorkspaceAccess> {
  const { userId, orgId, orgRole } = await auth.protect();
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/i.test(slug)) return { kind: "none" };
  const workspace = await store.getWorkspaceBySlug(slug);
  if (!workspace) return { kind: "none" };
  if (workspace.clerkOrgId === orgId) return { kind: "active", workspace, userId, orgId, orgRole: orgRole ?? null };
  const orgIds = await listUserOrgIds(userId);
  return orgIds.includes(workspace.clerkOrgId) ? { kind: "switch", workspace } : { kind: "none" };
}
