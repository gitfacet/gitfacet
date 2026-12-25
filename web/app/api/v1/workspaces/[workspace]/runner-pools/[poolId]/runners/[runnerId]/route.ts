// DELETE revokes a runner of the pool. Workspace admins only.
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { workspaceRunnerPools } from "@/lib/server/api-v1-runner-pools";

export const dynamic = "force-dynamic";

export function DELETE(req: Request, { params }: { params: Promise<{ workspace: string; poolId: string; runnerId: string }> }) {
  return withApiCaller(req, "api", async (caller) => {
    const { workspace, poolId, runnerId } = await params;
    return workspaceRunnerPools(req, caller, workspace, { poolId, runnerId });
  });
}
