// GET /api/v1/invitations: pending invitations sent to the caller's verified email.
import { apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { invitationJson } from "@/lib/server/api-v1-views";
import { listReceivedInvitations } from "@/lib/server/received-invitations";

export const dynamic = "force-dynamic";

export function GET(req: Request) {
  return withApiCaller(req, "onboarding", async ({ email }) => apiJson({ invitations: (await listReceivedInvitations(email)).map(invitationJson) }));
}
