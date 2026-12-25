// PATCH /api/v1/workspaces/<slug>: { name?, slug? }. Workspace admins only; 404 for anyone outside it.
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { updateWorkspace } from "@/lib/server/api-v1-workspaces";

export const dynamic = "force-dynamic";

export function PATCH(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return withApiCaller(req, "api", async (caller) => updateWorkspace(req, caller, (await params).workspace));
}
