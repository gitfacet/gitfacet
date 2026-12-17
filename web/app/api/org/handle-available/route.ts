import { handleOrgHandleAvailableRequest } from "@/lib/org-handle";
import { canCreateWorkspace } from "@/lib/server/admin";
import { currentSession } from "@/lib/server/session";
import { hasOrganizationSlug } from "@/lib/server/auth";
import { store } from "@/lib/server/store";

export const dynamic = "force-dynamic";

export function GET(req: Request): Promise<Response> {
  return handleOrgHandleAvailableRequest(req, {
    currentSession,
    canCreateWorkspace,
    store,
    hasOrganizationSlug,
  });
}
