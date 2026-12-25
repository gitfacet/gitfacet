// /api/v1/workspaces/<slug>/repos/<repo id>/pull-protection. Workspace admins only.
// GET: { policy }, null when nothing was saved. PUT: changes the settings given and keeps the others.
// DELETE: forgets the saved policy.
import { repoPullProtection } from "@/lib/server/api-v1-repos";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";

export const dynamic = "force-dynamic";

function handle(req: Request, { params }: { params: Promise<{ workspace: string; repoId: string }> }) {
  return withApiWorkspace(req, params, "org:admin", async (call) => repoPullProtection(req, call, (await params).repoId));
}

export { handle as GET, handle as PUT, handle as DELETE };
