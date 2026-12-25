// GET /api/v1/auth/me: the caller, their workspaces, and what they could still join or create.
import { apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { invitationJson } from "@/lib/server/api-v1-views";
import { hasPendingEnrollment, isPlatformAdminUser } from "@/lib/server/enrollment";
import { listReceivedInvitations } from "@/lib/server/received-invitations";
import { listUserWorkspaces } from "@/lib/server/user-workspaces";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "onboarding", async ({ id, email, name, scope }) => {
    const [platformAdmin, workspaces, pendingEnrollment, invitations] = await Promise.all([
      isPlatformAdminUser(id, true),
      listUserWorkspaces(id),
      hasPendingEnrollment(email),
      listReceivedInvitations(email),
    ]);
    return apiJson({
      user: { id, email, name },
      scope,
      is_platform_admin: platformAdmin,
      workspaces,
      pending_enrollment: pendingEnrollment,
      pending_invitations: invitations.map(invitationJson),
    });
  });
}
