// Reading the audit log: workspace admins of the active organization only.
import { auditCsv, auditQuerySchema, type AuditQuery } from "./audit-log.ts";
import { isAdmin, type OrgSession } from "./org.ts";
import type { AuditPage } from "./server/audit-log.ts";

export type AuditLogDeps = {
  session: OrgSession | null;
  workspaceId: (orgId: string) => Promise<string | null>;
  list: (workspaceId: string, query: Omit<AuditQuery, "format">) => Promise<AuditPage>;
};

const NO_STORE = { "Cache-Control": "private, no-store" };
const json = (body: unknown, status = 200) => Response.json(body, { status, headers: NO_STORE });

export async function auditLog(req: Request, deps: AuditLogDeps): Promise<Response> {
  if (!deps.session?.orgId) return json({ error: "forbidden" }, 403);
  if (!isAdmin(deps.session)) return json({ error: "not_admin" }, 403);
  const params = [...new URL(req.url).searchParams].filter(([, value]) => value !== "");
  const parsed = auditQuerySchema.safeParse(Object.fromEntries(params));
  if (!parsed.success) return json({ error: "invalid_request" }, 400);
  const workspaceId = await deps.workspaceId(deps.session.orgId);
  if (!workspaceId) return json({ error: "not_found" }, 404);
  const { format, ...query } = parsed.data;
  const page = await deps.list(workspaceId, query);
  if (format === "json") return json({ events: page.events, next_cursor: page.nextCursor });
  return new Response(auditCsv(page.events), {
    headers: {
      ...NO_STORE,
      "Content-Type": "text/csv; charset=utf-8",
      "Content-Disposition": 'attachment; filename="gitfacet-audit-log.csv"',
      "X-Content-Type-Options": "nosniff",
      ...(page.nextCursor ? { "X-GitFacet-Next-Cursor": page.nextCursor } : {}),
    },
  });
}
