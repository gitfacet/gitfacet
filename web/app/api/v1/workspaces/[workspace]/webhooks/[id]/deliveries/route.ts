// GET /api/v1/workspaces/<slug>/webhooks/<id>/deliveries: outcome of the latest attempts, without payloads.
// POST { "action": "test" } or { "action": "redeliver", "id": "<attempt id>" }.
// Workspace admins only; 404 for anyone outside it.
import { webhookRoute } from "@/lib/server/api-v1-ops";
import { webhookDeliveries } from "@/lib/webhook-settings";

export const dynamic = "force-dynamic";

async function handle(req: Request, { params }: { params: Promise<{ workspace: string; id: string }> }) {
  const { workspace, id } = await params;
  return webhookRoute(req, workspace, (checked, deps) => webhookDeliveries(checked, id, deps));
}

export { handle as GET, handle as POST };
