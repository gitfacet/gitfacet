// DELETE /api/org/installations/[installationId] — admin: detach installation from the organization.
import { detachOrgInstallation, getOrgInstallationImpact } from "@/lib/org";
import { currentSession } from "@/lib/server/session";
import { tokens } from "@/lib/server/github-token";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";
import { purgeGateway } from "@/lib/gateway-purge";

export const dynamic = "force-dynamic";

export async function GET(_req: Request, ctx: { params: Promise<{ installationId: string }> }) {
  const { installationId } = await ctx.params;
  try {
    const r = await getOrgInstallationImpact(await currentSession(), installationId, store);
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/installations GET:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}

export async function DELETE(req: Request, ctx: { params: Promise<{ installationId: string }> }) {
  const { installationId } = await ctx.params;
  try {
    const r = await detachOrgInstallation(
      {
        session: await currentSession(),
        origin: req.headers.get("origin"),
        appUrl: process.env.APP_URL,
        store,
        purgeTenant: (tenantId) => purgeGateway({ operation: "tenant_uninstall", tenant_id: tenantId }),
      },
      installationId,
      (id) => {
        try {
          tokens().forgetInstallation(id);
        } catch {
          /* provider not configured */
        }
      },
    );
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/installations DELETE:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
