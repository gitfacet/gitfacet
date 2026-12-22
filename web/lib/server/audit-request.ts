import "server-only";
import { hashAuditIp, type AuditEventInput } from "@/lib/audit-log";
import { clientIP } from "@/lib/client-ip";
import { recordAuditEvent } from "./audit-log";
import { pgPool, query } from "./db";

type OrgEvent = Pick<AuditEventInput, "action" | "resourceType" | "resourceId" | "metadata">;

/** Records what a signed-in person did to an organization's workspace. Never throws. */
export async function auditOrgAction(orgId: string, userId: string, ip: string, event: OrgEvent): Promise<void> {
  try {
    const { rows: [workspace] } = await query<{ id: string }>("SELECT id FROM workspaces WHERE org_id=$1", [orgId]);
    if (!workspace) return;
    await recordAuditEvent(pgPool, { ...event, workspaceId: workspace.id, actorId: userId, actorType: "user", ipHash: hashAuditIp(ip, process.env.BETTER_AUTH_SECRET) });
  } catch {
    console.error("audit: event not recorded", { action: event.action });
  }
}

/** Same, for a route handler: the actor is the session's user, in their active organization. */
export async function auditRequest(req: Request, session: { userId: string; orgId: string | null } | null, event: OrgEvent): Promise<void> {
  if (session?.orgId) await auditOrgAction(session.orgId, session.userId, clientIP(req.headers), event);
}
