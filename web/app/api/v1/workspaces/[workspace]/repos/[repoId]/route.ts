// PATCH /api/v1/workspaces/<slug>/repos/<repo id>: { enabled }. Workspace admins only.
import { updateRepo } from "@/lib/server/api-v1-repos";
import { withApiWorkspace } from "@/lib/server/api-v1-workspaces";

export const dynamic = "force-dynamic";

export function PATCH(req: Request, { params }: { params: Promise<{ workspace: string; repoId: string }> }) {
  return withApiWorkspace(req, params, "org:admin", async (call) => updateRepo(req, call, (await params).repoId));
}
