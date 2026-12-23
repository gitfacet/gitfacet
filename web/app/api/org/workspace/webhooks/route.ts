// GET /api/org/workspace/webhooks — admin: the workspace's outbound webhooks, never their secrets.
// POST — admin: creates one. The signing secret is in this answer and nowhere else.
import { webhookCollection } from "@/lib/webhook-settings";
import { jsonNoStore } from "@/lib/server/http";
import { webhookSettingsDeps } from "@/lib/server/webhook-settings";

export const dynamic = "force-dynamic";

async function handle(req: Request) {
  try {
    const r = await webhookCollection(req, await webhookSettingsDeps(req));
    return jsonNoStore(r.body, r.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as POST };
