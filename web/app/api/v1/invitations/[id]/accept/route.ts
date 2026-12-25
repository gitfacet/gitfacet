// POST /api/v1/invitations/<id>/accept: joins the workspace. Someone else's invitation answers 404.
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { clientIP } from "@/lib/client-ip";
import { upgradedAuth, withApiCaller } from "@/lib/server/api-v1-auth";
import { auditOrgAction } from "@/lib/server/audit-request";
import { acceptReceivedInvitation } from "@/lib/server/received-invitations";
import { userWorkspace } from "@/lib/server/user-workspaces";

export const dynamic = "force-dynamic";

export function POST(req: Request, { params }: { params: Promise<{ id: string }> }) {
  return withApiCaller(req, "onboarding", async (caller) => {
    const accepted = await acceptReceivedInvitation(caller.id, (await params).id);
    if (accepted.status === "not_found") return apiError(404, "not_found");
    if (accepted.status === "workspace_full") return apiError(403, "workspace_full", "This workspace has reached its member limit.");
    const { organizationId, joined, role } = accepted;
    if (joined) {
      await auditOrgAction(organizationId, caller.id, clientIP(req.headers), { action: "member.joined", resourceType: "member", resourceId: caller.id, metadata: { role } });
    }
    return apiJson({ workspace: await userWorkspace(caller.id, { id: organizationId }), joined, ...(await upgradedAuth(caller)) });
  });
}
