// GET /api/v1/workspaces/<slug>/members: { members, invitations }, for any member of the workspace.
import { apiJson } from "@/lib/api-v1-auth";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";
import { teamClient } from "@/lib/server/session";
import { getTeam } from "@/lib/team";

export const dynamic = "force-dynamic";

export function GET(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return withApiWorkspace(req, params, "org:member", async ({ ctx }) => {
    const { body, status } = await getTeam(ctx.session, teamClient());
    return apiJson(body, status);
  });
}
