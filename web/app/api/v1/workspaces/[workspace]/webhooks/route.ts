// GET /api/v1/workspaces/<slug>/webhooks: the workspace's outbound webhooks, never their secrets.
// POST { url, as_identity, events, repo_id?, enabled? }: creates one. The signing secret is in this answer and
// nowhere else. Workspace admins only; 404 for anyone outside it.
import { webhookRoute } from "@/lib/server/api-v1-ops";
import { webhookCollection } from "@/lib/webhook-settings";

export const dynamic = "force-dynamic";

async function handle(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return webhookRoute(req, (await params).workspace, webhookCollection);
}

export { handle as GET, handle as POST };
