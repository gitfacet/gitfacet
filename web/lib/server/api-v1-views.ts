import "server-only";
import { enrollmentStatus, type Enrollment } from "@/lib/enrollment";
import type { PendingAccount, WorkspaceSummary } from "./enrollment";
import type { ReceivedInvitation } from "./received-invitations";

// JSON shapes of the control-plane API: snake_case, dates as ISO strings.

export const enrollmentJson = (e: Enrollment) => ({
  id: e.id,
  email: e.email,
  note: e.note,
  status: enrollmentStatus(e),
  invited_by: e.invitedBy,
  created_at: e.createdAt,
  expires_at: e.expiresAt,
  used_at: e.usedAt,
  revoked_at: e.revokedAt,
  organization_id: e.organizationId,
});

export const pendingUserJson = (a: PendingAccount) => ({ id: a.id, email: a.email, name: a.name, created_at: a.createdAt });

export const workspaceSummaryJson = (w: WorkspaceSummary) => ({
  id: w.id,
  slug: w.slug,
  name: w.name,
  created_at: w.createdAt,
  members: w.members,
  owners: w.owners,
});

export const invitationJson = (i: ReceivedInvitation) => ({
  id: i.id,
  organization_id: i.organizationId,
  workspace_slug: i.workspaceSlug,
  workspace_name: i.workspaceName,
  role: i.role,
  expires_at: i.expiresAt,
});
