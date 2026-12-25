// POST /api/v1/invitations/<id>/reject. Someone else's invitation answers 404.
import { apiError, apiJson } from "@/lib/api-v1-auth";
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { rejectReceivedInvitation } from "@/lib/server/received-invitations";

export const dynamic = "force-dynamic";

export function POST(req: Request, { params }: { params: Promise<{ id: string }> }) {
  return withApiCaller(req, "onboarding", async ({ email }) =>
    (await rejectReceivedInvitation(email, (await params).id)) ? apiJson({ rejected: true }) : apiError(404, "not_found"),
  );
}
