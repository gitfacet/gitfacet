// POST /api/org/installations/[installationId]/sync — administrateur : resynchronise depuis GitHub.
import { syncOrgInstallation } from "@/lib/org";
import { currentSession } from "@/lib/server/session";
import { syncInstallation } from "@/lib/server/github-token";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function POST(req: Request, ctx: { params: Promise<{ installationId: string }> }) {
  const { installationId } = await ctx.params;
  try {
    const r = await syncOrgInstallation(
      { session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL, store },
      installationId,
      syncInstallation,
    );
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/installations sync:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
