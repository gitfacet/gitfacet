// GET /api/v1/workspaces/<slug>/audit-log: security events of the workspace, newest first.
// Filters: action, actor_id, resource_type, from, to; pages: cursor, limit; ?format=json|csv.
// Workspace admins only; 404 for anyone outside it.
import { auditLogRoute } from "@/lib/server/api-v1-ops";

export const dynamic = "force-dynamic";

export async function GET(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return auditLogRoute(req, (await params).workspace);
}
