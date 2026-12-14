import "server-only";
import { workspaceMembership as workspaceMembershipCore } from "@/lib/mcp";
import type { WorkspaceRow } from "@/lib/store";
import { listUserOrgIds, requireSession } from "@/lib/server/session";
import { store } from "./store";

export type WorkspaceAccess =
  /** The workspace of the active organization: render it. */
  | { kind: "active"; workspace: WorkspaceRow; userId: string; orgId: string; orgRole: string | null }
  /** A workspace of another organization the user belongs to: activate it, then render. */
  | { kind: "switch"; workspace: WorkspaceRow }
  /** Unknown slug, or a workspace the user is not a member of (same answer: no existence leak). */
  | { kind: "none" };

/** Session-free membership lookup used by bearer-authenticated connectors. */
export async function workspaceMembership(userId: string, slug: string): Promise<WorkspaceRow | null> {
  return workspaceMembershipCore(userId, slug, {
    getWorkspaceBySlug: (s) => store.getWorkspaceBySlug(s),
    listUserOrgIds,
  });
}

/** Resolves the `/<slug>` segment of a workspace URL for the signed-in user. */
export async function workspaceAccess(slug: string): Promise<WorkspaceAccess> {
  const { userId, orgId, orgRole } = await requireSession();
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/i.test(slug)) return { kind: "none" };
  const workspace = await store.getWorkspaceBySlug(slug);
  if (!workspace) return { kind: "none" };
  if (workspace.orgId === orgId) return { kind: "active", workspace, userId, orgId, orgRole: orgRole ?? null };
  const orgIds = await listUserOrgIds(userId);
  return orgIds.includes(workspace.orgId) ? { kind: "switch", workspace } : { kind: "none" };
}
