// GET /api/org/workspace/webhooks/[id]/deliveries — admin: outcome of the latest attempts, without payloads.
// POST — admin: { "action": "test" } or { "action": "redeliver", "id": "<attempt id>" }.
import { webhookDeliveries } from "@/lib/webhook-settings";
import { jsonNoStore } from "@/lib/server/http";
import { webhookSettingsDeps } from "@/lib/server/webhook-settings";

export const dynamic = "force-dynamic";

async function handle(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  try {
    const r = await webhookDeliveries(req, id, await webhookSettingsDeps(req));
    return jsonNoStore(r.body, r.status);
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export { handle as GET, handle as POST };
