// PATCH /api/org/workspace — admin: { "slug"?: string, "name"?: string } for the active organization's workspace.
import { updateWorkspaceSettings } from "@/lib/workspace-settings";
import { currentSession, orgNamer } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function PATCH(req: Request) {
  try {
    const body = await req.json().catch(() => null);
    const r = await updateWorkspaceSettings(
      { session: await currentSession(), origin: req.headers.get("origin"), appUrl: process.env.APP_URL },
      body,
      store,
      orgNamer(),
    );
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/workspace PATCH:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
