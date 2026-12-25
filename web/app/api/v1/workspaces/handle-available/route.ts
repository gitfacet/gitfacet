// GET /api/v1/workspaces/handle-available?slug=: whether a new workspace could take this handle.
import { apiJson } from "@/lib/api-v1-auth";
import { mayCreateWorkspace } from "@/lib/enrollment";
import { handleOrgHandleAvailableRequest } from "@/lib/org-handle";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { updateWorkspace } from "@/lib/server/api-v1-workspaces";
import { hasOrganizationSlug } from "@/lib/server/auth";
import { hasPendingEnrollment, isPlatformAdminUser } from "@/lib/server/enrollment";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "onboarding", async (caller) => {
    const answer = await handleOrgHandleAvailableRequest(req, {
      currentSession: async () => caller,
      canCreateWorkspace: async () =>
        mayCreateWorkspace({ emailVerified: true, platformAdmin: await isPlatformAdminUser(caller.id, true), pendingEnrollment: await hasPendingEnrollment(caller.email) }),
      store,
      hasOrganizationSlug,
    });
    return apiJson(await answer.json(), answer.status);
  });
}

/** "handle-available" is also a legal handle: this path is then that workspace's (../[workspace]). */
export function PATCH(req: Request) {
  return withApiCaller(req, "api", (caller) => updateWorkspace(req, caller, "handle-available"));
}
