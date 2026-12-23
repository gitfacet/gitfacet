// GitHub App `GitFacet`: app token (RS256 JWT), REST client, and installation tokens.
// Zero external dependencies: node:crypto and injected fetch. No token is ever written to the
// database, disk, or logs.
import { createPrivateKey, createSign, type KeyObject } from "node:crypto";
import { ForbiddenError, UnavailableError } from "./errors.ts";

export type FetchLike = (url: string, init?: RequestInit) => Promise<Response>;

// ---------------------------------------------------------------------------
// Private key and app token
// ---------------------------------------------------------------------------

/** Accepts a PEM key (real newlines or literal `\n`) or the same key encoded in base64. */
export function parsePrivateKey(raw: string): KeyObject {
  let text = raw.trim();
  if (!text.includes("-----BEGIN")) {
    text = Buffer.from(text, "base64").toString("utf8").trim();
  }
  text = text.replace(/\\n/g, "\n");
  if (!text.includes("-----BEGIN")) throw new Error("unreadable GITHUB_APP_PRIVATE_KEY (neither PEM nor base64 PEM)");
  return createPrivateKey({ key: text, format: "pem" });
}

const b64url = (v: string | Buffer) => Buffer.from(v).toString("base64url");

/** RS256 JWT: iat = now - 60 s, exp = now + 540 s (10 minutes total at most). */
export function createAppJwt(appId: string, key: KeyObject, nowSec: number): { jwt: string; exp: number } {
  const header = b64url(JSON.stringify({ alg: "RS256", typ: "JWT" }));
  const exp = nowSec + 540;
  const payload = b64url(JSON.stringify({ iat: nowSec - 60, exp, iss: appId }));
  const signer = createSign("RSA-SHA256");
  signer.update(`${header}.${payload}`);
  return { jwt: `${header}.${payload}.${b64url(signer.sign(key))}`, exp };
}

// ---------------------------------------------------------------------------
// REST client
// ---------------------------------------------------------------------------

export class GitHubHttpError extends Error {
  status: number;
  constructor(status: number, what: string) {
    super(`GitHub ${what}: ${status}`);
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
  archived?: boolean;
  /** In kilobytes: 0 for an empty repository, and for some very small ones. */
  size?: number;
};

/** What a person, not the App, may do on a repository. */
export type RepoAccess = { id: number; push: boolean; admin: boolean; branchProtected: boolean };

/** Branch rules that stop a direct push. */
const PUSH_RULES = new Set(["pull_request", "update", "required_status_checks", "required_deployments", "merge_queue", "workflows", "code_scanning", "code_quality"]);

export type GitHubConfig = {
  apiUrl: string;
  webUrl: string;
  clientId?: string;
  clientSecret?: string;
  fetch: FetchLike;
  timeoutMs?: number;
  /** Diagnostics; never receives a token. Defaults to `console.warn`. */
  log?: (msg: string) => void;
};

export type OrgMembership = { state: string; role: string };

/** The App itself may not make the call: a permission is missing on the App or not yet accepted. */
export const APP_PERMISSIONS = "app_permissions";

/** GitHub's message when the App's permissions don't cover an endpoint. */
const MISSING_PERMISSION = /resource not accessible by integration/i;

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
  const log = cfg.log ?? ((msg: string) => console.warn(`github: ${msg}`));

  async function call(url: string, init: RequestInit, what: string): Promise<Response> {
    let res: Response;
    try {
      res = await cfg.fetch(url, { ...init, signal: AbortSignal.timeout(timeout), cache: "no-store" });
    } catch {
      throw new GitHubHttpError(0, `${what} (network or timeout)`);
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

  /** Follows `rel="next"` links until the last page. */
  async function paginate<T>(path: string, auth: string, key: string, what: string, maxPages = 50): Promise<T[]> {
    const out: T[] = [];
    let url: string | null = `${api}${path}`;
    for (let i = 0; url && i < maxPages; i++) {
      const res: Response = await call(url, { headers: headers(auth) }, what);
      if (!res.ok) throw new GitHubHttpError(res.status, what);
      const body = (await res.json()) as Record<string, T[]>;
      out.push(...(body[key] ?? []));
      const next = nextLink(res.headers.get("link"));
      // The next link must stay on the same API origin.
      url = next && next.startsWith(`${api}/`) ? next : null;
    }
    return out;
  }

  return {
    /** Exchanges the OAuth `code` for a user token (kept in memory for this request only). */
    async exchangeCode(code: string): Promise<string> {
      if (!cfg.clientId || !cfg.clientSecret) throw new UnavailableError("GITHUB_APP_CLIENT_ID/SECRET missing");
      const res = await call(
        `${web}/login/oauth/access_token`,
        {
          method: "POST",
          headers: { Accept: "application/json", "Content-Type": "application/json", "User-Agent": "gitfacet-web" },
          body: JSON.stringify({ client_id: cfg.clientId, client_secret: cfg.clientSecret, code }),
        },
        "code exchange",
      );
      if (!res.ok) throw new GitHubHttpError(res.status, "code exchange");
      const body = (await res.json()) as { access_token?: string };
      if (!body.access_token) throw new GitHubHttpError(400, "code exchange (refused)");
      return body.access_token;
    },

    async getUser(userToken: string): Promise<{ id: number; login: string }> {
      return getJson(`/user`, `Bearer ${userToken}`, "user");
    },

    async listUserInstallations(userToken: string): Promise<GhInstallation[]> {
      return paginate<GhInstallation>(`/user/installations?per_page=100`, `Bearer ${userToken}`, "installations", "user installations");
    },

    /**
     * User's membership in a GitHub organization; `null` if none (404, or a 403 other than a missing
     * App permission). `APP_PERMISSIONS` when GitHub refuses the call because the App lacks the
     * organization permission `Members: read`: that says nothing about the person's role.
     */
    async getOrgMembership(userToken: string, login: string): Promise<OrgMembership | null | typeof APP_PERMISSIONS> {
      const res = await call(
        `${api}/user/memberships/orgs/${encodeURIComponent(login)}`,
        { headers: headers(`Bearer ${userToken}`) },
        "membership",
      );
      if (res.status === 404) return null;
      if (res.status === 403) {
        const message = ((await res.json().catch(() => null)) as { message?: unknown } | null)?.message;
        const text = typeof message === "string" ? message.slice(0, 200) : "";
        if (MISSING_PERMISSION.test(text)) {
          log(
            `membership check for GitHub organization ${login} refused (403 "${text}"): the GitHub App lacks the ` +
              `organization permission "Members: read", or the organization hasn't accepted it yet`,
          );
          return APP_PERMISSIONS;
        }
        log(`membership check for GitHub organization ${login} refused (403 "${text}"): treated as not a member`);
        return null;
      }
      if (!res.ok) throw new GitHubHttpError(res.status, "membership");
      return (await res.json()) as OrgMembership;
    },

    /** The user's own rights on a repository and its branch; `null` if they can't see it. */
    async getRepoAccess(userToken: string, githubRepo: string, branch: string): Promise<RepoAccess | null> {
      const auth = `Bearer ${userToken}`;
      const repo = `${api}/repos/${githubRepo.split("/").map(encodeURIComponent).join("/")}`;
      const res = await call(repo, { headers: headers(auth) }, "repository access");
      if (res.status === 404 || res.status === 403) return null;
      if (!res.ok) throw new GitHubHttpError(res.status, "repository access");
      const body = (await res.json()) as { id: number; archived?: boolean; permissions?: { push?: boolean; admin?: boolean } };
      const access = { id: body.id, push: body.permissions?.push === true && !body.archived, admin: body.permissions?.admin === true, branchProtected: false };
      if (!access.push || access.admin) return access;

      const name = encodeURIComponent(branch);
      const [b, rules] = await Promise.all([
        call(`${repo}/branches/${name}`, { headers: headers(auth) }, "branch"),
        call(`${repo}/rules/branches/${name}?per_page=100`, { headers: headers(auth) }, "branch rules"),
      ]);
      // 404: the repository has no commits yet.
      if (b.status !== 404) {
        if (!b.ok) throw new GitHubHttpError(b.status, "branch");
        access.branchProtected = ((await b.json()) as { protected?: boolean }).protected === true;
      }
      // 403 and 404: rulesets don't exist on this plan or server.
      if (rules.ok) access.branchProtected ||= ((await rules.json()) as { type: string }[]).some((r) => PUSH_RULES.has(r.type));
      else if (rules.status !== 403 && rules.status !== 404) throw new GitHubHttpError(rules.status, "branch rules");
      return access;
    },

    /** Best-effort revocation of the user token. */
    async revokeUserToken(userToken: string): Promise<void> {
      if (!cfg.clientId || !cfg.clientSecret) return;
      const basic = Buffer.from(`${cfg.clientId}:${cfg.clientSecret}`).toString("base64");
      await call(
        `${api}/applications/${encodeURIComponent(cfg.clientId)}/token`,
        { method: "DELETE", headers: { ...headers(`Basic ${basic}`), "Content-Type": "application/json" }, body: JSON.stringify({ access_token: userToken }) },
        "revocation",
      ).catch(() => undefined);
    },

    /** `null` if the installation no longer exists (404). */
    async getInstallation(appJwt: string, installationId: number): Promise<GhInstallation | null> {
      const res = await call(`${api}/app/installations/${installationId}`, { headers: headers(`Bearer ${appJwt}`) }, "installation");
      if (res.status === 404) return null;
      if (!res.ok) throw new GitHubHttpError(res.status, "installation");
      return (await res.json()) as GhInstallation;
    },

    async listInstallationRepos(installationToken: string): Promise<GhRepo[]> {
      return paginate<GhRepo>(`/installation/repositories?per_page=100`, `token ${installationToken}`, "repositories", "installation repositories");
    },

    async createInstallationToken(
      appJwt: string,
      installationId: number,
      body: { repositories?: string[]; repository_ids?: number[]; permissions: Record<string, string> },
    ): Promise<{ token: string; expires_at: string }> {
      const res = await call(
        `${api}/app/installations/${installationId}/access_tokens`,
        { method: "POST", headers: { ...headers(`Bearer ${appJwt}`), "Content-Type": "application/json" }, body: JSON.stringify(body) },
        "installation token",
      );
      if (res.status !== 201 && res.status !== 200) throw new GitHubHttpError(res.status, "installation token");
      return (await res.json()) as { token: string; expires_at: string };
    },
  };
}

export type GitHubClient = ReturnType<typeof createGitHubClient>;

// ---------------------------------------------------------------------------
// Installation tokens and cache
// ---------------------------------------------------------------------------

export const TOKEN_MAX_AGE_MS = 50 * 60_000;
export const TOKEN_MIN_REMAINING_MS = 10 * 60_000;
export const TOKEN_CACHE_MAX = 1000;

type CacheEntry = { token: string; expiresAt: string; expiresMs: number; storedMs: number };

export type TokenProviderDeps = {
  appId: string;
  /** Loaded lazily on first use: a missing key only fails routes that need it. */
  privateKey: () => KeyObject;
  client: Pick<GitHubClient, "createInstallationToken" | "getInstallation" | "listInstallationRepos">;
  now?: () => number;
  log?: (msg: string) => void;
};

/** Expected caller behavior per the error table in §4.4. */
export type TokenFailure = "gone" | "suspended" | "app_rejected" | "unavailable";

export class InstallationTokenError extends Error {
  failure: TokenFailure;
  status: number;
  constructor(failure: TokenFailure, status: number) {
    super(`installation token: ${failure} (${status})`);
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

  /** App token reused until 60 s before expiry. */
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
      // No caching or deduplication: direct call.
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
        if (failure === "app_rejected") log(`github: app token rejected (key or clock), installation ${installationId}`);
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

    /** `contents: write` + `metadata: read` token scoped to a single repository. */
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

    /** `contents: read` token scoped to a single repository, for the permissions explorer. */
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

    /** `metadata: read` token across the whole installation, for sync. Never cached. */
    async metadataToken(installationId: number): Promise<string> {
      const e = await issue(`m:${installationId}`, installationId, { permissions: { metadata: "read" } }, true, false);
      return e.token;
    },

    /** Evicts all cached tokens for an installation. */
    forgetInstallation(installationId: number): void {
      for (const key of [...cache.keys()]) {
        if (key.split(":")[1] === String(installationId)) cache.delete(key);
      }
    },

    cacheSize: () => cache.size,
  };
}

export type TokenProvider = ReturnType<typeof createTokenProvider>;
