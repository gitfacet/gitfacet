// GET /api/v1/admin/pending-users: verified accounts waiting for approval, newest first. GitFacet admins only.
import { apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { pendingUserJson } from "@/lib/server/api-v1-views";
import { listPendingAccounts } from "@/lib/server/enrollment";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "platform-admin", async () => apiJson({ users: (await listPendingAccounts()).map(pendingUserJson) }));
}
