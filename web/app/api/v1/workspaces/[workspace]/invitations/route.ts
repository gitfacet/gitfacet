// POST /api/v1/workspaces/<slug>/invitations: { emails, role?, notify? }. Workspace admins only.
// `notify: false` creates the invitations without emailing them.
import { invalidBody, readApiBody } from "@/lib/server/api-v1-auth";
import { changeTeam } from "@/lib/server/api-v1-team";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";
import { inviteMembers } from "@/lib/team";

export const dynamic = "force-dynamic";

export function POST(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return withApiWorkspace(req, params, "org:admin", async (call) => {
    const body = await readApiBody(req);
    return body ? changeTeam(req, call, (ctx, client) => inviteMembers(ctx, body, client)) : invalidBody();
  });
}
