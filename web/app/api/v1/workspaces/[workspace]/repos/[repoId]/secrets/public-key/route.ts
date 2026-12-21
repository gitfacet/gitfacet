import { runnerErrorResponse } from "@/lib/server/ci-secrets";
import { secretHandlers } from "@/lib/server/ci-secret-handlers";
import { handleSecretsPublicKey } from "@/lib/ci-secrets-service";

export const dynamic = "force-dynamic";
export async function GET(req: Request, ctx: { params: Promise<{ workspace: string; repoId: string }> }) {
  const { workspace, repoId } = await ctx.params;
  const deps = secretHandlers(req, workspace, repoId);
  const context = await deps.authorize(new URL(req.url).searchParams.get("folder") ?? "").catch(runnerErrorResponse);
  if (context instanceof Response) return context;
  return handleSecretsPublicKey(req, context, deps);
}
