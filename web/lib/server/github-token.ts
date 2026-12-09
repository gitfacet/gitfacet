import "server-only";
import { createGitHubClient, createTokenProvider, InstallationTokenError, parsePrivateKey, type TokenProvider } from "@/lib/github-app";
import { ForbiddenError, UnavailableError } from "@/lib/errors";
import type { RepoRow, RepoToken } from "@/lib/repo-token";
import { syncInstallation as syncLogic } from "@/lib/github-sync";
import { githubApiUrl, githubWebUrl, requireEnv } from "./env";
import { store } from "./store";

// Client GitHub et fournisseur de jetons : un par processus, cache en mémoire vive seulement.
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
  });
}

/** Jeton du dépôt pour la route interne, avec les réactions de la table des erreurs du §4.4. */
export async function getRepoToken(row: RepoRow, opts: { refresh: boolean }): Promise<RepoToken> {
  try {
    return await tokens().repoToken(
      { installationId: row.installationId, githubRepoId: row.githubRepoId, githubRepo: row.githubRepo },
      opts,
    );
  } catch (err) {
    if (err instanceof InstallationTokenError) {
      if (err.failure === "gone") {
        // Installation disparue ou dépôt retiré : on relit l'état complet, sans attendre.
        void syncInstallation(row.installationId).catch((e) => console.error("sync après 404/422 en échec", (e as Error).message));
        throw new ForbiddenError();
      }
      if (err.failure === "suspended") {
        await store.updateInstallation(row.installationId, { status: "suspended" }).catch(() => undefined);
        tokens().forgetInstallation(row.installationId);
        throw new ForbiddenError();
      }
    }
    throw new UnavailableError("github");
  }
}
