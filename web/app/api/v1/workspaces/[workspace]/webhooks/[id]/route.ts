// GET, PATCH, DELETE /api/v1/workspaces/<slug>/webhooks/<id>: one outbound webhook, never its secret.
// Workspace admins only; 404 for anyone outside it.
import { webhookRoute } from "@/lib/server/api-v1-ops";
import { webhookItem } from "@/lib/webhook-settings";

export const dynamic = "force-dynamic";

async function handle(req: Request, { params }: { params: Promise<{ workspace: string; id: string }> }) {
  const { workspace, id } = await params;
  return webhookRoute(req, workspace, (checked, deps) => webhookItem(checked, id, deps));
}

export { handle as GET, handle as PATCH, handle as DELETE };
