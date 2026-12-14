// PATCH /api/org/repos/[id] — administrateur : { "enabled": true|false }.
import { patchRepo } from "@/lib/org";
import { currentSession } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function PATCH(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  try {
    const body = await req.json().catch(() => null);
    const r = await patchRepo({ session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL, store }, id, body);
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/repos PATCH:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
