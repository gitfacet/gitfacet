// GET /api/v1/admin/workspaces: every workspace, newest first. GitFacet admins only.
import { apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { workspaceSummaryJson } from "@/lib/server/api-v1-views";
import { listWorkspaces } from "@/lib/server/enrollment";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "platform-admin", async () => apiJson({ workspaces: (await listWorkspaces()).map(workspaceSummaryJson) }));
}
