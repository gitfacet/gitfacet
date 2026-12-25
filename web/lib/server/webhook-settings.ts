import "server-only";
import type { OrgSession } from "@/lib/org";
import type { WebhookSettingsDeps } from "@/lib/webhook-settings";
import { auditRequest } from "./audit-request";
import { pgPool } from "./db";
import { ownsWorkspaceRepo } from "./pull-protection-settings";
import { currentSession } from "./session";
import { store } from "./store";
import { webhookDeps } from "./webhook-events";
import { createWebhook, deleteWebhook, getWebhook, listDeliveries, listWebhooks, redeliver, sendTestDelivery, updateWebhook } from "./webhooks";

/** For the browser routes: the caller is the session cookie's. */
export async function webhookSettingsDeps(req: Request): Promise<WebhookSettingsDeps> {
  return webhookSettingsDepsFor(req, await currentSession());
}

/** Same, for a caller the route has already identified. */
export function webhookSettingsDepsFor(req: Request, session: OrgSession | null): WebhookSettingsDeps {
  // Only called once the handler has checked the session's organization.
  const deps = (workspaceId: string) => webhookDeps({ id: workspaceId, orgId: session?.orgId ?? "" });
  return {
    session,
    appUrl: process.env.APP_URL,
    workspaceId: async (orgId) => (await store.getWorkspaceByOrg(orgId))?.id ?? null,
    ownsRepo: (orgId, repoId) => ownsWorkspaceRepo(pgPool, orgId, repoId),
    list: (workspaceId) => listWebhooks(pgPool, workspaceId),
    get: (workspaceId, id) => getWebhook(pgPool, workspaceId, id),
    create: (workspaceId, userId, input) => createWebhook(pgPool, deps(workspaceId).key(), workspaceId, userId, input),
    update: (workspaceId, id, userId, patch) => updateWebhook(pgPool, workspaceId, id, userId, patch),
    remove: (workspaceId, id) => deleteWebhook(pgPool, workspaceId, id),
    deliveries: (workspaceId, id) => listDeliveries(pgPool, workspaceId, id),
    test: (workspaceId, id) => sendTestDelivery(deps(workspaceId), workspaceId, id),
    redeliver: (workspaceId, id, rowId) => redeliver(deps(workspaceId), workspaceId, id, rowId),
    audit: (action, webhookId, metadata) => auditRequest(req, session, { action, resourceType: "webhook", resourceId: webhookId, metadata }),
  };
}
