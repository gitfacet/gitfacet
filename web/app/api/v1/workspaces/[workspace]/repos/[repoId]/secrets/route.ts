import { checkOrigin } from "@/lib/org";
import { runnerErrorResponse, contextForSecret, declaredSecrets, declarationCommit, ciRunnerClient, visibleSecretFolders } from "@/lib/server/ci-secrets";
import { recordCiRunnerRepo } from "@/lib/server/ci-runners";
import { reconcileRepositoryCiSecrets } from "@/lib/server/ci-reconcile";
import { handleSecretsDelete, handleSecretsGet, handleSecretsPut, type SecretContext, type SecretServiceDeps } from "@/lib/ci-secrets-service";

export const dynamic = "force-dynamic";
type Ctx = { params: Promise<{ workspace: string; repoId: string }> };

async function dependencies(request: Request, workspace: string, repoId: string): Promise<SecretServiceDeps> {
  const authorize = async (folder: string) => {
    const context = await contextForSecret(request, repoId, folder);
    if (!context) return null;
    return { ...context, names: declaredSecrets(context.model, context.folder), repoId } as SecretContext;
  };
  const client = () => ciRunnerClient();
  return {
    authorize,
    folders: () => visibleSecretFolders(repoId),
    runner: {
      provision: async (context) => { const c = context as any; await client().provisionRunner(c.target, false, context.names); await recordCiRunnerRepo(c.repo.id, c.target); },
      publicKey: async (context) => client().publicKey((context as any).target),
      list: async (context) => client().listSecrets((context as any).target),
      put: async (context, name, encrypted, keyId) => client().putSecret((context as any).target, name, encrypted, keyId),
      remove: async (context, name) => client().deleteSecret((context as any).target, name),
    },
    commit: async (context, names) => { const c = context as any; await declarationCommit(repoId, c, names); },
    reconcile: async (context) => { const c = context as any; await reconcileRepositoryCiSecrets(workspace, c.repo.id); },
    checkOrigin: (req) => !req.headers.has("origin") || checkOrigin(req.headers.get("origin"), process.env.APP_URL),
  };
}

export async function GET(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsGet(req, await dependencies(req, workspace, repoId)).catch(runnerErrorResponse);
}
export async function PUT(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsPut(req, await dependencies(req, workspace, repoId)).catch(runnerErrorResponse);
}
export async function DELETE(req: Request, ctx: Ctx) {
  const { workspace, repoId } = await ctx.params;
  return handleSecretsDelete(req, await dependencies(req, workspace, repoId)).catch(runnerErrorResponse);
}
