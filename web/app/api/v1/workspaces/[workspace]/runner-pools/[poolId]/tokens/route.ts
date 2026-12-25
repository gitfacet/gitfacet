// POST { ephemeral_only? }: a registration token for one more runner, returned once. Workspace admins only.
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { workspaceRunnerPools } from "@/lib/server/api-v1-runner-pools";

export const dynamic = "force-dynamic";

export function POST(req: Request, { params }: { params: Promise<{ workspace: string; poolId: string }> }) {
  return withApiCaller(req, "api", async (caller) => {
    const { workspace, poolId } = await params;
    return workspaceRunnerPools(req, caller, workspace, { poolId, tokens: true });
  });
}
