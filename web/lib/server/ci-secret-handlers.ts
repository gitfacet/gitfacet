import "server-only";
import { checkOrigin } from "../org";
import type { SecretContext, SecretServiceDeps } from "../ci-secrets-service";
import { contextForSecret, declarationCommitAs, declaredSecrets, visibleSecretFolders } from "./ci-secrets";
import { ciRunnerClient, putFlySecret, recordCiRunnerRepo, runnerBackend } from "./ci-runners";
import { reconcileRepositoryCiSecrets } from "./ci-reconcile";
import { currentSession } from "./session";
import { deletePoolSecret, getPool, listPoolSecrets, putPoolSecret } from "./ci-runner-pools";
import { query } from "./db";
import { StaleCiPublicKeyError } from "../ci-secret-policy";

type Authorized = NonNullable<Awaited<ReturnType<typeof contextForSecret>>>;

export function secretHandlers(req: Request, workspace: string, repoId: string, cli?: { orgId: string; ctx: Authorized }): SecretServiceDeps {
  // Both entry points resolve a live human folder admin before a provider call.
  const authorized = (c: SecretContext) => c as SecretContext & Authorized;
  // Set when the folder's secrets belong to an external pool: ciphertext only, kept here.
  const pool = (c: SecretContext) => {
    const { target, repo, folder } = authorized(c);
    return target.poolId ? { workspaceId: repo.workspaceId, poolId: target.poolId, repoId: repo.id, folder } : null;
  };
  return {
    async authorize(folder) {
      const ctx = cli ? cli.ctx : await contextForSecret(req, repoId, folder);
      if (!ctx || ctx.folder !== folder) return null;
      return { ...ctx, mode: ctx.target.provider === "github_byo" || ctx.target.poolId ? "sealed_box" : "fly_vault",
        reservedNames: !!ctx.target.poolId,
        repoId: ctx.repo.id, names: declaredSecrets(ctx.model, folder) };
    },
    folders: () => visibleSecretFolders(repoId),
    runner: {
      async provision(c) {
        const { target } = authorized(c);
        if (target.poolId) return;
        await runnerBackend(target).provision(false, c.names);
        await recordCiRunnerRepo(c.repoId, target);
      },
      async publicKey(c) {
        const s = pool(c);
        if (!s) return ciRunnerClient().publicKey(authorized(c).target);
        const current = await getPool({ query }, s.workspaceId, s.poolId);
        if (!current?.encryption_key_id || !current.encryption_public_key_b64) throw new Error("Runner pool key missing");
        return { key_id: current.encryption_key_id, public_key: current.encryption_public_key_b64 };
      },
      async list(c) {
        const s = pool(c);
        return s ? listPoolSecrets({ query }, s) : runnerBackend(authorized(c).target).list();
      },
      async put(c, name, encrypted, keyId) {
        const s = pool(c);
        if (!s) return ciRunnerClient().putSecret(authorized(c).target, name, encrypted, keyId);
        if (!await putPoolSecret({ query }, s, name, encrypted, keyId)) throw new StaleCiPublicKeyError();
      },
      putFly: (c, name, value) => putFlySecret(authorized(c).target, name, value, c.repoId),
      async remove(c, name) {
        const s = pool(c);
        return s ? deletePoolSecret({ query }, s, name) : runnerBackend(authorized(c).target).remove(name);
      },
    },
    async commit(c, names) {
      const orgId = cli?.orgId ?? (await currentSession())?.orgId;
      if (!orgId) throw new Error("Missing session");
      await declarationCommitAs(orgId, authorized(c), names);
    },
    async reconcile(c) { await reconcileRepositoryCiSecrets(workspace, c.repoId); },
    checkOrigin: request => !request.headers.has("origin") || checkOrigin(request.headers.get("origin"), process.env.APP_URL),
  };
}
