// GET /api/org/workspace/audit-log — admin: security events of the active workspace, newest first.
// Filters: action, actor_id, resource_type, from, to; pages: cursor, limit; ?format=json|csv.
import { auditLog } from "@/lib/audit-log-access";
import { listAuditEvents } from "@/lib/server/audit-log";
import { pgPool } from "@/lib/server/db";
import { jsonNoStore } from "@/lib/server/http";
import { currentSession } from "@/lib/server/session";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export async function GET(req: Request) {
  try {
    return await auditLog(req, {
      session: await currentSession(),
      workspaceId: async (orgId) => (await store.getWorkspaceByOrg(orgId))?.id ?? null,
      list: (workspaceId, query) => listAuditEvents(pgPool, workspaceId, query),
    });
  } catch {
    return jsonNoStore({ error: "unavailable" }, 503);
  }
}
