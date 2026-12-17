import "server-only";
import {
  createGitHubClient,
  createTokenProvider,
  InstallationTokenError,
  parsePrivateKey,
  type TokenProvider,
} from "@/lib/github-app";
import { ForbiddenError, UnavailableError } from "@/lib/errors";
import type { RepoRow, RepoToken } from "@/lib/repo-token";
import { syncInstallation as syncLogic } from "@/lib/github-sync";
import { githubApiUrl, githubWebUrl, requireEnv } from "./env";
import { store } from "./store";
import type { RepoRecord } from "@/lib/store";
import { storageTokens } from "./github-storage";
import {
  StorageForbiddenError,
  StorageRateLimitError,
  isOpaqueRepoName,
} from "@/lib/github-storage";
import { isValidRepo } from "@/lib/repo-token";
import { purgeGateway } from "@/lib/gateway-purge";

// GitHub client and token provider: one per process, in-memory cache only.
let provider: TokenProvider | null = null;
let client: ReturnType<typeof createGitHubClient> | null = null;

export function githubClient() {
  if (!client) {
    client = createGitHubClient({
      apiUrl: githubApiUrl(),
      webUrl: githubWebUrl(),
      clientId: process.env.GITHUB_APP_CLIENT_ID,
      clientSecret: process.env.GITHUB_APP_CLIENT_SECRET,
      fetch: (url, init) => fetch(url, init),
    });
  }
  return client;
}

export function tokens(): TokenProvider {
  if (!provider) {
    const appId = requireEnv("GITHUB_APP_ID");
    const rawKey = requireEnv("GITHUB_APP_PRIVATE_KEY");
    let key: ReturnType<typeof parsePrivateKey> | null = null;
    provider = createTokenProvider({
      appId,
      privateKey: () => (key ??= parsePrivateKey(rawKey)),
      client: githubClient(),
    });
  }
  return provider;
}

export async function syncInstallation(installationId: number) {
  const t = tokens();
  return syncLogic(installationId, {
    store,
    client: githubClient(),
    appJwt: () => t.appJwt(),
    metadataToken: (id) => t.metadataToken(id),
    forgetTokens: (id) => t.forgetInstallation(id),
    purgeTenant: (tenantId) => purgeGateway({ operation: "tenant_uninstall", tenant_id: tenantId }),
    purgeRepository: (tenantId, repo) => purgeGateway({ operation: "repository", tenant_id: tenantId, repo }),
  });
}

/** Repository token for the internal route, with error handling per the §4.4 table. */
export async function getRepoToken(
  row: RepoRow,
  opts: { refresh: boolean },
): Promise<RepoToken> {
  if (row.storageProvider === "managed_github") {
    const storageRepoName = row.upstreamRepo?.split("/")[1];
    if (
      !row.upstreamRepo ||
      !isValidRepo(row.upstreamRepo) ||
      !storageRepoName ||
      !isOpaqueRepoName(storageRepoName) ||
      !Number.isInteger(row.installationId) ||
      !Number.isInteger(row.githubRepoId)
    )
      throw new UnavailableError("managed storage");
    try {
      const t = await storageTokens().repoWriteToken(
        {
          installationId: row.installationId,
          storageRepoId: row.githubRepoId,
          storageRepoName: row.upstreamRepo.split("/")[1],
        },
        { refresh: opts.refresh },
      );
      return { token: t.token, expiresAt: t.expires_at ?? t.expiresAt! };
    } catch (err) {
      if (err instanceof ForbiddenError || err instanceof StorageForbiddenError)
        throw new ForbiddenError();
      if (err instanceof StorageRateLimitError)
        throw new UnavailableError("managed storage");
      throw new UnavailableError("managed storage");
    }
  }
  try {
    return await tokens().repoToken(
      {
        installationId: row.installationId,
        githubRepoId: row.githubRepoId,
        githubRepo: row.githubRepo,
      },
      opts,
    );
  } catch (err) {
    if (err instanceof InstallationTokenError) {
      if (err.failure === "gone") {
        // Installation deleted or repo removed: re-sync full state in the background.
        void syncInstallation(row.installationId).catch((e) =>
          console.error("sync after 404/422 failed", (e as Error).message),
        );
        throw new ForbiddenError();
      }
      if (err.failure === "suspended") {
        await store
          .updateInstallation(row.installationId, { status: "suspended" })
          .catch(() => undefined);
        tokens().forgetInstallation(row.installationId);
        throw new ForbiddenError();
      }
    }
    throw new UnavailableError("github");
  }
}

export async function readTokenForRepo(repo: RepoRecord): Promise<string> {
  if (repo.storageProvider === "managed_github") {
    const installationId = repo.storageInstallationId;
    const storageRepoId = repo.storageRepoId;
    const storageRepoName = repo.storageRepoName;
    if (
      repo.provisioningState !== "ready" ||
      !Number.isInteger(installationId) ||
      !Number.isInteger(storageRepoId) ||
      !repo.storageOrg ||
      !storageRepoName ||
      !isOpaqueRepoName(storageRepoName) ||
      `${repo.storageOrg}/${storageRepoName}`.length > 140
    )
      throw new UnavailableError("managed storage");
    try {
      return (
        await storageTokens().repoReadToken({
          installationId: installationId as number,
          storageRepoId: storageRepoId as number,
          storageRepoName,
        })
      ).token;
    } catch (error) {
      if (error instanceof StorageForbiddenError) throw new ForbiddenError();
      throw new UnavailableError("managed storage");
    }
  }
  if (!repo.installationId || !repo.githubRepoId) throw new ForbiddenError();
  try {
    return await tokens().readToken({
      installationId: repo.installationId,
      githubRepoId: repo.githubRepoId,
      githubRepo: repo.githubRepo,
    });
  } catch (err) {
    if (err instanceof InstallationTokenError && err.failure !== "unavailable")
      throw new ForbiddenError();
    throw new UnavailableError("github");
  }
}
export async function writeTokenForRepo(
  repo: RepoRecord,
): Promise<{ token: string; expiresAt: string }> {
  if (repo.storageProvider === "managed_github") {
    const installationId = repo.storageInstallationId;
    const storageRepoId = repo.storageRepoId;
    const storageRepoName = repo.storageRepoName;
    if (
      repo.provisioningState !== "ready" ||
      !Number.isInteger(installationId) ||
      !Number.isInteger(storageRepoId) ||
      !storageRepoName ||
      !isOpaqueRepoName(storageRepoName)
    )
      throw new UnavailableError("managed storage");
    try {
      const t = await storageTokens().repoWriteToken({
        installationId: installationId as number,
        storageRepoId: storageRepoId as number,
        storageRepoName,
      });
      return { token: t.token, expiresAt: t.expires_at ?? t.expiresAt! };
    } catch (error) {
      if (error instanceof StorageForbiddenError) throw new ForbiddenError();
      throw new UnavailableError("managed storage");
    }
  }
  if (!repo.installationId || !repo.githubRepoId) throw new ForbiddenError();
  try {
    return await tokens().repoToken({
      installationId: repo.installationId,
      githubRepoId: repo.githubRepoId,
      githubRepo: repo.githubRepo,
    });
  } catch (err) {
    if (err instanceof InstallationTokenError && err.failure !== "unavailable")
      throw new ForbiddenError();
    throw new UnavailableError("github");
  }
}
