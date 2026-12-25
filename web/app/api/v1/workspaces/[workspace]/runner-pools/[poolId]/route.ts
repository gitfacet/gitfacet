// Workspace admins only. GET returns the pool with its runners; PATCH { labels?, encryption_public_key_b64? }
// changes it (a new key deletes its stored secrets); DELETE disables it.
import { withApiCaller } from "@/lib/server/api-v1-auth";
import { workspaceRunnerPools } from "@/lib/server/api-v1-runner-pools";

export const dynamic = "force-dynamic";

function handle(req: Request, { params }: { params: Promise<{ workspace: string; poolId: string }> }) {
  return withApiCaller(req, "api", async (caller) => {
    const { workspace, poolId } = await params;
    return workspaceRunnerPools(req, caller, workspace, { poolId });
  });
}

export { handle as GET, handle as PATCH, handle as DELETE };
