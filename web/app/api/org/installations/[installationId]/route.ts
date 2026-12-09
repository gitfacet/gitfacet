// DELETE /api/org/installations/[installationId] — administrateur : détache l'installation de l'organisation.
import { detachOrgInstallation } from "@/lib/org";
import { currentSession } from "@/lib/server/clerk";
import { tokens } from "@/lib/server/github-token";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function DELETE(req: Request, ctx: { params: Promise<{ installationId: string }> }) {
  const { installationId } = await ctx.params;
  try {
    const r = await detachOrgInstallation(
      { session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL, store },
      installationId,
      (id) => {
        try {
          tokens().forgetInstallation(id);
        } catch {
          /* fournisseur non configuré */
        }
      },
    );
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/installations DELETE:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
