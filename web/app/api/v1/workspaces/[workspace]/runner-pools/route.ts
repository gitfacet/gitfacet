// Workspace admins only; 404 for anyone outside the workspace. GET lists the runner pools with their
// runners; POST { name, labels, encryption_public_key_b64?, ephemeral_only? } creates one and returns
// its first registration token, once.
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { workspaceRunnerPools } from "@/lib/server/api-v1-runner-pools";

export const dynamic = "force-dynamic";

function handle(req: Request, { params }: { params: Promise<{ workspace: string }> }) {
  return withApiCaller(req, "api", async (caller) => workspaceRunnerPools(req, caller, (await params).workspace));
}

export { handle as GET, handle as POST };
