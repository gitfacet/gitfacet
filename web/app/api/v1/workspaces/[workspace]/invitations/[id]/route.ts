// DELETE /api/v1/workspaces/<slug>/invitations/<id>: revokes a pending invitation. Workspace admins only.
import { changeTeam } from "@/lib/server/api-v1-team";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";
import { revokeInvitation } from "@/lib/team";

export const dynamic = "force-dynamic";

export function DELETE(req: Request, { params }: { params: Promise<{ workspace: string; id: string }> }) {
  return withApiWorkspace(req, params, "org:admin", async (call) => {
    const { id } = await params;
    return changeTeam(req, call, (ctx, client) => revokeInvitation(ctx, id, client));
  });
}
