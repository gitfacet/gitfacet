// DELETE /api/org/invitations/[id] — admin: revokes a pending invitation of the active organization.
import { revokeInvitation } from "@/lib/team";
import { currentSession, teamClient } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function DELETE(req: Request, ctx: { params: Promise<{ id: string }> }) {
  const { id } = await ctx.params;
  try {
    const r = await revokeInvitation({ session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL }, id, teamClient());
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/invitations DELETE:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
