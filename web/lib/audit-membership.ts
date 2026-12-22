// Audit events for team changes, read from Better Auth's own answers. Observing the endpoints
// themselves covers the app's team page and any direct call to /api/auth/organization/*.
import { createAuthMiddleware, getSessionFromCtx } from "better-auth/api";
import { AUTH_IP_HEADER } from "./client-ip.ts";

const ACTIONS: Record<string, { action: string; resourceType: "invitation" | "member" }> = {
  "/organization/invite-member": { action: "invitation.created", resourceType: "invitation" },
  "/organization/cancel-invitation": { action: "invitation.revoked", resourceType: "invitation" },
  "/organization/accept-invitation": { action: "member.joined", resourceType: "member" },
  "/organization/update-member-role": { action: "member.role_changed", resourceType: "member" },
  "/organization/remove-member": { action: "member.removed", resourceType: "member" },
  "/organization/leave": { action: "member.left", resourceType: "member" },
};

const isMembershipPath = (path: string | undefined) => !!path && Object.hasOwn(ACTIONS, path);

const record = (value: unknown) => (value && typeof value === "object" && !Array.isArray(value) && !(value instanceof Error) ? (value as Record<string, unknown>) : null);

/**
 * The event for a successful call, or `null` (refused call, other endpoint). Members are named by
 * user id and an invitation by its own id: the log cannot be edited, so no email goes into it.
 */
export function membershipAuditEvent(path: string, returned: unknown) {
  const entry = Object.hasOwn(ACTIONS, path) ? ACTIONS[path] : undefined;
  const body = record(returned);
  if (!entry || !body) return null;
  const row = entry.resourceType === "member" ? record(body.member) ?? body : body;
  const id = entry.resourceType === "member" ? row.userId : row.id;
  if (typeof id !== "string" || typeof row.organizationId !== "string") return null;
  return {
    orgId: row.organizationId,
    event: { ...entry, resourceId: id, metadata: typeof row.role === "string" ? { role: row.role } : {} },
  };
}

type MembershipEvent = NonNullable<ReturnType<typeof membershipAuditEvent>>["event"];

/** Better Auth plugin: hands every successful team change to `write`, with the person who made it. */
export function membershipAudit(write: (orgId: string, userId: string, ip: string, event: MembershipEvent) => Promise<void>) {
  return {
    id: "membership-audit",
    hooks: {
      after: [
        {
          matcher: (context: { path?: string }) => isMembershipPath(context.path),
          handler: createAuthMiddleware(async (ctx) => {
            const change = membershipAuditEvent(ctx.path, ctx.context.returned);
            const session = change && (await getSessionFromCtx(ctx).catch(() => null));
            if (change && session) await write(change.orgId, session.user.id, ctx.headers?.get(AUTH_IP_HEADER) ?? "unknown", change.event);
          }),
        },
      ],
    },
  };
}
