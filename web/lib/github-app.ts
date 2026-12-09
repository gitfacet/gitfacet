// GitHub App `GitFacet` : jeton d'application (JWT RS256), client REST et jetons d'installation.
// Aucune bibliothèque : node:crypto et fetch injecté. Aucun jeton n'est écrit en base, sur disque
// ni au journal.
import { createPrivateKey, createSign, type KeyObject } from "node:crypto";
import { ForbiddenError, UnavailableError } from "./errors.ts";

export type FetchLike = (url: string, init?: RequestInit) => Promise<Response>;

// ---------------------------------------------------------------------------
// Clé privée et jeton d'application
// ---------------------------------------------------------------------------

/** Accepte une clé PEM (vrais retours à la ligne ou `\n` littéraux) ou la même clé encodée en base64. */
export function parsePrivateKey(raw: string): KeyObject {
  let text = raw.trim();
  if (!text.includes("-----BEGIN")) {
    text = Buffer.from(text, "base64").toString("utf8").trim();
  }
  text = text.replace(/\\n/g, "\n");
  if (!text.includes("-----BEGIN")) throw new Error("GITHUB_APP_PRIVATE_KEY illisible (ni PEM ni base64 de PEM)");
  return createPrivateKey({ key: text, format: "pem" });
}

const b64url = (v: string | Buffer) => Buffer.from(v).toString("base64url");

/** JWT RS256 : iat = maintenant − 60 s, exp = maintenant + 540 s (10 minutes au plus en tout). */
export function createAppJwt(appId: string, key: KeyObject, nowSec: number): { jwt: string; exp: number } {
  const header = b64url(JSON.stringify({ alg: "RS256", typ: "JWT" }));
  const exp = nowSec + 540;
  const payload = b64url(JSON.stringify({ iat: nowSec - 60, exp, iss: appId }));
  const signer = createSign("RSA-SHA256");
  signer.update(`${header}.${payload}`);
  return { jwt: `${header}.${payload}.${b64url(signer.sign(key))}`, exp };
}

// ---------------------------------------------------------------------------
// Client REST
// ---------------------------------------------------------------------------

export class GitHubHttpError extends Error {
  status: number;
  constructor(status: number, what: string) {
    super(`GitHub ${what} : ${status}`);
    this.name = "GitHubHttpError";
    this.status = status;
  }
}

export type GhInstallation = {
  id: number;
  account: { id: number; login: string; type: string } | null;
  repository_selection: "all" | "selected";
  html_url: string;
  suspended_at: string | null;
};

export type GhRepo = {
  id: number;
  full_name: string;
  name: string;
  private: boolean;
  default_branch: string;
};

export type GitHubConfig = {
  apiUrl: string;
  webUrl: string;
  clientId?: string;
  clientSecret?: string;
  fetch: FetchLike;
  timeoutMs?: number;
};

function nextLink(link: string | null): string | null {
  if (!link) return null;
  for (const part of link.split(",")) {
    const m = part.match(/<([^>]+)>\s*;\s*rel="next"/);
    if (m) return m[1];
  }
  return null;
}

export function createGitHubClient(cfg: GitHubConfig) {
  const api = cfg.apiUrl.replace(/\/+$/, "");
  const web = cfg.webUrl.replace(/\/+$/, "");
  const timeout = cfg.timeoutMs ?? 5000;

  async function call(url: string, init: RequestInit, what: string): Promise<Response> {
    let res: Response;
    try {
      res = await cfg.fetch(url, { ...init, signal: AbortSignal.timeout(timeout), cache: "no-store" });
    } catch {
      throw new GitHubHttpError(0, `${what} (réseau ou délai dépassé)`);
    }
    return res;
  }

  const headers = (auth?: string): Record<string, string> => ({
    Accept: "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "gitfacet-web",
    ...(auth ? { Authorization: auth } : {}),
  });

  async function getJson<T>(path: string, auth: string, what: string): Promise<T> {
    const res = await call(`${api}${path}`, { headers: headers(auth) }, what);
    if (!res.ok) throw new GitHubHttpError(res.status, what);
    return (await res.json()) as T;
  }

  /** Suit les liens `rel="next"` jusqu'à la dernière page. */
  async function paginate<T>(path: string, auth: string, key: string, what: string, maxPages = 50): Promise<T[]> {
    const out: T[] = [];
    let url: string | null = `${api}${path}`;
    for (let i = 0; url && i < maxPages; i++) {
      const res: Response = await call(url, { headers: headers(auth) }, what);
      if (!res.ok) throw new GitHubHttpError(res.status, what);
      const body = (await res.json()) as Record<string, T[]>;
      out.push(...(body[key] ?? []));
      const next = nextLink(res.headers.get("link"));
      // Le lien suivant doit rester sur la même API.
      url = next && next.startsWith(`${api}/`) ? next : null;
    }
    return out;
  }

  return {
    /** Échange le `code` OAuth contre un jeton utilisateur (gardé en mémoire le temps de la requête). */
    async exchangeCode(code: string): Promise<string> {
      if (!cfg.clientId || !cfg.clientSecret) throw new UnavailableError("GITHUB_APP_CLIENT_ID/SECRET absents");
      const res = await call(
        `${web}/login/oauth/access_token`,
        {
          method: "POST",
          headers: { Accept: "application/json", "Content-Type": "application/json", "User-Agent": "gitfacet-web" },
          body: JSON.stringify({ client_id: cfg.clientId, client_secret: cfg.clientSecret, code }),
        },
        "échange du code",
      );
      if (!res.ok) throw new GitHubHttpError(res.status, "échange du code");
      const body = (await res.json()) as { access_token?: string };
      if (!body.access_token) throw new GitHubHttpError(400, "échange du code (refusé)");
      return body.access_token;
    },

    async getUser(userToken: string): Promise<{ id: number; login: string }> {
      return getJson(`/user`, `Bearer ${userToken}`, "utilisateur");
    },

    async listUserInstallations(userToken: string): Promise<GhInstallation[]> {
      return paginate<GhInstallation>(`/user/installations?per_page=100`, `Bearer ${userToken}`, "installations", "installations de l'utilisateur");
    },

    /** Appartenance de l'utilisateur à une organisation GitHub ; `null` si aucune (403/404). */
    async getOrgMembership(userToken: string, login: string): Promise<{ state: string; role: string } | null> {
      const res = await call(
        `${api}/user/memberships/orgs/${encodeURIComponent(login)}`,
        { headers: headers(`Bearer ${userToken}`) },
        "appartenance",
      );
      if (res.status === 404 || res.status === 403) return null;
      if (!res.ok) throw new GitHubHttpError(res.status, "appartenance");
      return (await res.json()) as { state: string; role: string };
    },

    /** Révoque le jeton utilisateur, au mieux. */
    async revokeUserToken(userToken: string): Promise<void> {
      if (!cfg.clientId || !cfg.clientSecret) return;
      const basic = Buffer.from(`${cfg.clientId}:${cfg.clientSecret}`).toString("base64");
      await call(
        `${api}/applications/${encodeURIComponent(cfg.clientId)}/token`,
        { method: "DELETE", headers: { ...headers(`Basic ${basic}`), "Content-Type": "application/json" }, body: JSON.stringify({ access_token: userToken }) },
        "révocation",
      ).catch(() => undefined);
    },

    /** `null` si l'installation n'existe plus (404). */
    async getInstallation(appJwt: string, installationId: number): Promise<GhInstallation | null> {
      const res = await call(`${api}/app/installations/${installationId}`, { headers: headers(`Bearer ${appJwt}`) }, "installation");
      if (res.status === 404) return null;
      if (!res.ok) throw new GitHubHttpError(res.status, "installation");
      return (await res.json()) as GhInstallation;
    },

    async listInstallationRepos(installationToken: string): Promise<GhRepo[]> {
      return paginate<GhRepo>(`/installation/repositories?per_page=100`, `token ${installationToken}`, "repositories", "dépôts de l'installation");
    },

    async createInstallationToken(
      appJwt: string,
      installationId: number,
      body: { repositories?: string[]; permissions: Record<string, string> },
    ): Promise<{ token: string; expires_at: string }> {
      const res = await call(
        `${api}/app/installations/${installationId}/access_tokens`,
        { method: "POST", headers: { ...headers(`Bearer ${appJwt}`), "Content-Type": "application/json" }, body: JSON.stringify(body) },
        "jeton d'installation",
      );
      if (res.status !== 201 && res.status !== 200) throw new GitHubHttpError(res.status, "jeton d'installation");
      return (await res.json()) as { token: string; expires_at: string };
    },
  };
}

export type GitHubClient = ReturnType<typeof createGitHubClient>;

// ---------------------------------------------------------------------------
// Jetons d'installation et cache
// ---------------------------------------------------------------------------

export const TOKEN_MAX_AGE_MS = 50 * 60_000;
export const TOKEN_MIN_REMAINING_MS = 10 * 60_000;
export const TOKEN_CACHE_MAX = 1000;

type CacheEntry = { token: string; expiresAt: string; expiresMs: number; storedMs: number };

export type TokenProviderDeps = {
  appId: string;
  /** Lue à la première utilisation : une clé absente ne fait échouer que les routes qui en ont besoin. */
  privateKey: () => KeyObject;
  client: Pick<GitHubClient, "createInstallationToken" | "getInstallation" | "listInstallationRepos">;
  now?: () => number;
  log?: (msg: string) => void;
};

/** Réaction attendue de l'appelant selon la table des erreurs du §4.4. */
export type TokenFailure = "gone" | "suspended" | "app_rejected" | "unavailable";

export class InstallationTokenError extends Error {
  failure: TokenFailure;
  status: number;
  constructor(failure: TokenFailure, status: number) {
    super(`jeton d'installation : ${failure} (${status})`);
    this.name = failure === "unavailable" || failure === "app_rejected" ? "UnavailableError" : "ForbiddenError";
    this.failure = failure;
    this.status = status;
  }
}

function classify(status: number): TokenFailure {
  if (status === 404 || status === 422) return "gone";
  if (status === 403) return "suspended";
  if (status === 401) return "app_rejected";
  return "unavailable";
}

export function createTokenProvider(deps: TokenProviderDeps) {
  const now = deps.now ?? Date.now;
  const log = deps.log ?? ((m: string) => console.error(m));
  let app: { jwt: string; exp: number } | null = null;
  const cache = new Map<string, CacheEntry>();
  const inflight = new Map<string, Promise<CacheEntry>>();

  /** Jeton d'application réutilisé jusqu'à 60 s avant son échéance. */
  function appJwt(): string {
    const nowSec = Math.floor(now() / 1000);
    if (!app || app.exp - 60 <= nowSec) app = createAppJwt(deps.appId, deps.privateKey(), nowSec);
    return app.jwt;
  }

  function fresh(e: CacheEntry | undefined): e is CacheEntry {
    if (!e) return false;
    const t = now();
    return e.expiresMs - t > TOKEN_MIN_REMAINING_MS && t - e.storedMs < TOKEN_MAX_AGE_MS;
  }

  function put(key: string, e: CacheEntry) {
    cache.delete(key);
    cache.set(key, e);
    while (cache.size > TOKEN_CACHE_MAX) cache.delete(cache.keys().next().value as string);
  }

  async function issue(
    key: string,
    installationId: number,
    body: { repositories?: string[]; permissions: Record<string, string> },
    refresh: boolean,
    store = true,
  ): Promise<CacheEntry> {
    if (!store) {
      // Pas de cache ni de partage : appel direct.
    } else if (!refresh) {
      const hit = cache.get(key);
      if (fresh(hit)) return hit;
      const pending = inflight.get(key);
      if (pending) return pending;
    } else {
      cache.delete(key);
    }
    const p = (async () => {
      try {
        const res = await deps.client.createInstallationToken(appJwt(), installationId, body);
        const expiresMs = Date.parse(res.expires_at);
        if (!res.token || !Number.isFinite(expiresMs)) throw new InstallationTokenError("unavailable", 502);
        const entry = { token: res.token, expiresAt: res.expires_at, expiresMs, storedMs: now() };
        if (store) put(key, entry);
        return entry;
      } catch (err) {
        if (err instanceof InstallationTokenError) throw err;
        const status = err instanceof GitHubHttpError ? err.status : 0;
        const failure = classify(status);
        if (failure === "app_rejected") log(`github: jeton d'application refusé (clé ou horloge), installation ${installationId}`);
        throw new InstallationTokenError(failure, status);
      } finally {
        if (store) inflight.delete(key);
      }
    })();
    if (store) inflight.set(key, p);
    return p;
  }

  return {
    appJwt,

    /** Jeton `contents: write` + `metadata: read` limité à un seul dépôt. */
    async repoToken(
      target: { installationId: number; githubRepoId: number; githubRepo: string },
      opts: { refresh?: boolean } = {},
    ): Promise<{ token: string; expiresAt: string }> {
      const repoName = target.githubRepo.split("/")[1];
      const e = await issue(
        `w:${target.installationId}:${target.githubRepoId}`,
        target.installationId,
        { repositories: [repoName], permissions: { contents: "write", metadata: "read" } },
        opts.refresh ?? false,
      );
      return { token: e.token, expiresAt: e.expiresAt };
    },

    /** Jeton `contents: read` limité à un dépôt, pour l'explorateur des droits. */
    async readToken(target: { installationId: number; githubRepoId: number; githubRepo: string }): Promise<string> {
      const repoName = target.githubRepo.split("/")[1];
      const e = await issue(
        `r:${target.installationId}:${target.githubRepoId}`,
        target.installationId,
        { repositories: [repoName], permissions: { contents: "read", metadata: "read" } },
        false,
      );
      return e.token;
    },

    /** Jeton `metadata: read` sur toute l'installation, pour la synchronisation. Jamais mis en cache. */
    async metadataToken(installationId: number): Promise<string> {
      const e = await issue(`m:${installationId}`, installationId, { permissions: { metadata: "read" } }, true, false);
      return e.token;
    },

    /** Oublie tous les jetons en cache d'une installation. */
    forgetInstallation(installationId: number): void {
      for (const key of [...cache.keys()]) {
        if (key.split(":")[1] === String(installationId)) cache.delete(key);
      }
    },

    cacheSize: () => cache.size,
  };
}

export type TokenProvider = ReturnType<typeof createTokenProvider>;
