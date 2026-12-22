import "server-only";
import { checkOrigin } from "../org";
import type { SecretContext, SecretServiceDeps } from "../ci-secrets-service";
import { contextForSecret, declarationCommitAs, declaredSecrets, visibleSecretFolders } from "./ci-secrets";
import { ciRunnerClient, putFlySecret, recordCiRunnerRepo, runnerBackend } from "./ci-runners";
import { reconcileRepositoryCiSecrets } from "./ci-reconcile";
import { currentSession } from "./session";

type Authorized = NonNullable<Awaited<ReturnType<typeof contextForSecret>>>;

export function secretHandlers(req: Request, workspace: string, repoId: string, cli?: { orgId: string; ctx: Authorized }): SecretServiceDeps {
  // Both entry points resolve a live human folder admin before a provider call.
  const authorized = (c: SecretContext) => c as SecretContext & Authorized;
  return {
    async authorize(folder) {
      const ctx = cli ? cli.ctx : await contextForSecret(req, repoId, folder);
      if (!ctx || ctx.folder !== folder) return null;
      return { ...ctx, mode: ctx.target.provider === "github_byo" ? "sealed_box" : "fly_vault",
        repoId: ctx.repo.id, names: declaredSecrets(ctx.model, folder) };
    },
    folders: () => visibleSecretFolders(repoId),
    runner: {
      async provision(c) {
        const { target } = authorized(c);
        await runnerBackend(target).provision(false, c.names);
        await recordCiRunnerRepo(c.repoId, target);
      },
      publicKey: c => ciRunnerClient().publicKey(authorized(c).target),
      list: c => runnerBackend(authorized(c).target).list(),
      put: (c, name, encrypted, keyId) => ciRunnerClient().putSecret(authorized(c).target, name, encrypted, keyId),
      putFly: (c, name, value) => putFlySecret(authorized(c).target, name, value, c.repoId),
      remove: (c, name) => runnerBackend(authorized(c).target).remove(name),
    },
    async commit(c, names) {
      const orgId = cli?.orgId ?? (await currentSession())?.orgId;
      if (!orgId) throw new Error("Missing session");
      await declarationCommitAs(orgId, authorized(c), names);
    },
    async reconcile(c) { await reconcileRepositoryCiSecrets(workspace, c.repoId, authorized(c).caller); },
    checkOrigin: request => !request.headers.has("origin") || checkOrigin(request.headers.get("origin"), process.env.APP_URL),
  };
}
