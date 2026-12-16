// PATCH /api/org/members/[userId] — admin: makes a member of the active organization an admin or a member.
import { changeMemberRole } from "@/lib/team";
import { currentSession, teamClient } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function PATCH(req: Request, ctx: { params: Promise<{ userId: string }> }) {
  const { userId } = await ctx.params;
  const body = await req.json().catch(() => null);
  try {
    const r = await changeMemberRole({ session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL }, userId, body, teamClient());
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/members PATCH:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
