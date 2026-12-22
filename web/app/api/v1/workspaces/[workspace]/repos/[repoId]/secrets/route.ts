import { runnerErrorResponse } from "@/lib/server/ci-secrets";
import { secretHandlers } from "@/lib/server/ci-secret-handlers";
import { handleSecretsDelete, handleSecretsGet, handleSecretsPut } from "@/lib/ci-secrets-service";

export const dynamic = "force-dynamic";
type Ctx = { params: Promise<{ workspace: string; repoId: string }> };

export async function GET(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsGet(req, secretHandlers(req, workspace, repoId)).catch(runnerErrorResponse);
}
export async function PUT(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsPut(req, secretHandlers(req, workspace, repoId)).catch(runnerErrorResponse);
}
export async function DELETE(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsDelete(req, secretHandlers(req, workspace, repoId)).catch(runnerErrorResponse);
}
