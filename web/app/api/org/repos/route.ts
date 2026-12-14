// GET /api/org/repos — active organization member: installations and repositories.
import { listOrgRepos } from "@/lib/org";
import { currentSession } from "@/lib/server/session";
import { jsonNoStore } from "@/lib/server/http";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function GET() {
  try {
    const r = await listOrgRepos(await currentSession(), store);
    return jsonNoStore(r.body, r.status);
  } catch (err) {
    console.error("org/repos:", (err as Error).message);
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
