// GET /api/org/invitations — any member: members and pending invitations of the active organization.
// POST /api/org/invitations — admin: { "emails": [...], "role": "org:member"|"org:admin", "notify"?: boolean }.
// `notify: false` creates the invitations without emailing them.
import { getTeam, inviteMembers } from "@/lib/team";
import { currentSession, teamClient } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";

export const dynamic = "force-dynamic";

export async function GET() {
  try {
    const r = await getTeam(await currentSession(), teamClient());
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/invitations GET:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export async function POST(req: Request) {
  try {
    const body = await req.json().catch(() => null);
    const r = await inviteMembers({ session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL }, body, teamClient());
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/invitations POST:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
