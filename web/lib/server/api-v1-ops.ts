import "server-only";
import { apiAnswer, apiError, apiJson, type ApiCaller } from "@/lib/api-v1-auth";
import { auditLog } from "@/lib/audit-log-access";
import type { ClientSecretStore } from "@/lib/client-credentials";
import type { Caller, Failure, IdentityReadDeps } from "@/lib/identities-save";
import type { ApiResult, OrgSession } from "@/lib/org";
import type { MachineOwnership } from "@/lib/service-accounts";
import type { WebhookSettingsDeps } from "@/lib/webhook-settings";
import { readApiBody, withApiCaller } from "./api-v1-auth";
import { listAuditEvents } from "./audit-log";
import { appUrl, issuerUrl } from "./auth";
import { pgPool } from "./db";
import { clientSecretStore, fail, readableRepo, serviceAccountOwnership } from "./repo-write";
import { store } from "./store";
import { userWorkspace } from "./user-workspaces";
import { webhookSettingsDepsFor } from "./webhook-settings";

// Webhooks, audit log and service-account secrets in the control-plane API. The rules are those of the
// browser routes (lib/webhook-settings.ts, lib/audit-log-access.ts, lib/client-credentials.ts); only
// the caller differs: the person the bearer token names, in the workspace the path names.

/** Runs `handler` for a member of the workspace. Anyone else gets the answer of a missing one. */
function withWorkspaceMember(req: Request, slug: string, handler: (session: OrgSession & { orgId: string }, caller: ApiCaller) => Promise<Response>): Promise<Response> {
  return withApiCaller(req, "api", async (caller) => {
    const workspace = await userWorkspace(caller.id, { slug });
    return workspace ? handler({ userId: caller.id, orgId: workspace.id, orgRole: workspace.role }, caller) : apiError(404, "not_found");
  });
}

/** Runs one of the handlers of lib/webhook-settings.ts, which let workspace admins only through. */
export function webhookRoute(req: Request, slug: string, handler: (req: Request, deps: WebhookSettingsDeps) => Promise<ApiResult>): Promise<Response> {
  return withWorkspaceMember(req, slug, async (session) => {
    // The Origin check protects cookie sessions. A bearer token needs none, so ours is passed.
    const origin = new URL(appUrl()).origin;
    const checked = new Request(req.url, {
      method: req.method,
      headers: { origin, "content-type": "application/json" },
      // An unusable body becomes `null`, which every handler refuses once it has checked the role.
      body: req.method === "POST" || req.method === "PATCH" ? JSON.stringify(await readApiBody(req)) : undefined,
    });
    // The original request, not `checked`: the audit log reads the caller's address from its headers.
    const deps = webhookSettingsDepsFor(req, session);
    const { body, status } = await handler(checked, { ...deps, appUrl: origin });
    return apiJson(body, status);
  });
}

export function auditLogRoute(req: Request, slug: string): Promise<Response> {
  return withWorkspaceMember(req, slug, async (session) =>
    apiAnswer(
      await auditLog(req, {
        session,
        workspaceId: async (orgId) => (await store.getWorkspaceByOrg(orgId))?.id ?? null,
        list: (workspaceId, query) => listAuditEvents(pgPool, workspaceId, query),
      }),
    ),
  );
}

export type ServiceAccountPath = { workspace: string; repoId: string; name: string };
type ServiceAccountAccess = { deps: IdentityReadDeps; ownership: MachineOwnership; secrets: ClientSecretStore; account: string; caller: Caller };

/**
 * Runs `handler` on a service account of a repository of the workspace. The functions of
 * lib/client-credentials.ts let its owner and the repository admins of the head through.
 */
export function serviceAccountRoute(req: Request, path: ServiceAccountPath, handler: (access: ServiceAccountAccess) => Promise<Response | Failure>): Promise<Response> {
  return withWorkspaceMember(req, path.workspace, async ({ orgId }, { id, email }) => {
    const target = await readableRepo(orgId, path.repoId);
    if (target instanceof Response) return apiAnswer(target);
    const out = await handler({
      deps: target.deps,
      ownership: serviceAccountOwnership(target.repo),
      secrets: clientSecretStore(target.repo),
      account: path.name,
      caller: { sub: id, emails: [email], iss: issuerUrl() },
    });
    if (out instanceof Response) return out;
    // A member who is not in the repository's directory gets the answer of a missing repository.
    return apiAnswer(out.error === "forbidden" ? fail(404, "not_found", "Not found") : fail(out.status, out.error, out.message));
  });
}
