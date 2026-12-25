// PATCH /api/v1/workspaces/<slug>/members/<user id>: { role: "org:member" | "org:admin" }.
// DELETE: takes the person out of the workspace. Workspace admins only, never on themselves or the owner.
import { invalidBody, readApiBody } from "@/lib/server/api-v1-auth";
import { changeTeam } from "@/lib/server/api-v1-team";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";
import { changeMemberRole, removeMember } from "@/lib/team";

export const dynamic = "force-dynamic";

type Context = { params: Promise<{ workspace: string; userId: string }> };

export function PATCH(req: Request, { params }: Context) {
  return withApiWorkspace(req, params, "org:admin", async (call) => {
    const [{ userId }, body] = await Promise.all([params, readApiBody(req)]);
    return body ? changeTeam(req, call, (ctx, client) => changeMemberRole(ctx, userId, body, client)) : invalidBody();
  });
}

export function DELETE(req: Request, { params }: Context) {
  return withApiWorkspace(req, params, "org:admin", async (call) => {
    const { userId } = await params;
    return changeTeam(req, call, (ctx, client) => removeMember(ctx, userId, client));
  });
}
