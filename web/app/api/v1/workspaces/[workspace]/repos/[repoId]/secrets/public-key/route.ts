import { runnerErrorResponse, contextForSecret, declaredSecrets, ciRunnerClient } from "@/lib/server/ci-secrets";
import { recordCiRunnerRepo } from "@/lib/server/ci-runners";
import { handleSecretsPublicKey, type SecretContext, type SecretServiceDeps } from "@/lib/ci-secrets-service";
export const dynamic = "force-dynamic";
export async function GET(req: Request, ctx: { params: Promise<{ workspace: string; repoId: string }> }) {
  const { repoId } = await ctx.params;
  const raw = await contextForSecret(req, repoId, new URL(req.url).searchParams.get("folder")).catch(runnerErrorResponse);
  if (raw instanceof Response) return raw;
  const context = raw ? ({ ...raw, names: declaredSecrets(raw.model, raw.folder), repoId } as SecretContext) : null;
  const client = () => ciRunnerClient();
  const deps: SecretServiceDeps = {
    authorize: async () => context,
    runner: {
      provision: async (c) => { const x = c as any; await client().provisionRunner(x.target, false, c.names); await recordCiRunnerRepo(x.repo.id, x.target); },
      publicKey: async (c) => client().publicKey((c as any).target),
      list: async () => [], put: async () => {}, remove: async () => {},
    }, commit: async () => {},
  };
  return handleSecretsPublicKey(req, context, deps);
}
