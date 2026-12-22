import { randomBytes } from "node:crypto";
import { createAppJwt, parsePrivateKey, type FetchLike } from "./github-app.ts";

const CROCKFORD = "0123456789abcdefghjkmnpqrstvwxyz";

/** Generates an opaque, non-tenant-identifying storage repository name. */
export function generateOpaqueRepoName(now = Date.now()): string {
  const bytes = randomBytes(10);
  let random = 0n;
  for (const byte of bytes) random = (random << 8n) | BigInt(byte);
  let value = ((BigInt(now) & ((1n << 48n) - 1n)) << 80n) | random;
  let output = "";
  for (let index = 0; index < 26; index += 1) {
    output = CROCKFORD[Number(value & 31n)] + output;
    value >>= 5n;
  }
  return `r-${output}`;
}

/** Returns true only for a generated opaque repository name. */
export function isOpaqueRepoName(value: unknown): value is string {
  return typeof value === "string" && /^r-[0-9a-hjkmnp-tv-z]{26}$/.test(value);
}

/** A retryable GitHub storage rate-limit response. */
export class StorageRateLimitError extends Error {
  retryAfterSec: number;

  constructor(retryAfterSec = 1) {
    super("storage rate limit");
    this.name = "StorageRateLimitError";
    this.retryAfterSec = Math.max(1, Math.ceil(retryAfterSec));
  }
}

/** Indicates that GitHub rejected the storage app credentials. */
export class StorageAppRejectedError extends Error {
  constructor() {
    super("storage app rejected");
    this.name = "StorageAppRejectedError";
  }
}

/** Indicates permanent access denial for a storage operation. */
export class StorageForbiddenError extends Error {
  constructor() {
    super("storage access forbidden");
    this.name = "StorageForbiddenError";
  }
}

/** Indicates invalid storage input or an invalid GitHub response. */
export class StorageValidationError extends Error {
  constructor() {
    super("storage validation failed");
    this.name = "StorageValidationError";
  }
}

/** Indicates that a storage repository already exists. */
export class StorageAlreadyExistsError extends Error {
  constructor() {
    super("storage repository already exists");
    this.name = "StorageAlreadyExistsError";
  }
}

type Job<T> = {
  run: () => Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
};

type QueueOptions = {
  concurrency?: number;
  minIntervalMs?: number;
  maxDepth?: number;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
};

/** Serializes mutations per installation and applies installation-local cooldowns. */
export class InstallationMutationQueue {
  private readonly queues = new Map<number, Job<unknown>[]>();
  private readonly active = new Map<number, number>();
  private readonly last = new Map<number, number>();
  private readonly blockedUntil = new Map<number, number>();
  private readonly opts: QueueOptions;

  constructor(opts: QueueOptions = {}) {
    this.opts = opts;
  }

  /** Returns the cooldown timestamp for one installation. */
  cooldownUntilMs(installationId: number): number {
    return this.blockedUntil.get(installationId) ?? 0;
  }

  /** Extends the cooldown for one installation. */
  blockFor(installationId: number, ms: number): void {
    const now = (this.opts.now ?? Date.now)();
    this.blockedUntil.set(
      installationId,
      Math.max(this.cooldownUntilMs(installationId), now + ms),
    );
  }

  /** Adds a mutation to the installation queue. */
  enqueue<T>(installationId: number, run: () => Promise<T>): Promise<T> {
    const queue = this.queues.get(installationId) ?? [];
    const depth = queue.length + (this.active.get(installationId) ?? 0);
    if (depth >= (this.opts.maxDepth ?? 64))
      return Promise.reject(new StorageRateLimitError(1));
    return new Promise<T>((resolve, reject) => {
      queue.push({ run, resolve: resolve as (value: unknown) => void, reject });
      this.queues.set(installationId, queue);
      void this.drain(installationId);
    });
  }

  /** Alias for enqueue used by storage clients. */
  run<T>(installationId: number, run: () => Promise<T>): Promise<T> {
    return this.enqueue(installationId, run);
  }

  private async drain(installationId: number): Promise<void> {
    const queue = this.queues.get(installationId);
    if (!queue) return;
    const limit = this.opts.concurrency ?? 1;
    while (queue.length > 0 && (this.active.get(installationId) ?? 0) < limit) {
      const job = queue.shift()!;
      this.active.set(
        installationId,
        (this.active.get(installationId) ?? 0) + 1,
      );
      void (async () => {
        try {
          const now = (this.opts.now ?? Date.now)();
          const previous = this.last.get(installationId);
          const intervalWait = previous == null ? 0 : previous + (this.opts.minIntervalMs ?? 1000) - now;
          const cooldownWait = this.cooldownUntilMs(installationId) - now;
          const wait = Math.max(0, intervalWait, cooldownWait);
          if (wait > 0)
            await (
              this.opts.sleep ??
              ((ms) => new Promise<void>((resolve) => setTimeout(resolve, ms)))
            )(wait);
          this.last.set(installationId, (this.opts.now ?? Date.now)());
          job.resolve(await job.run());
        } catch (error) {
          if (error instanceof StorageRateLimitError)
            this.blockFor(installationId, error.retryAfterSec * 1000);
          job.reject(error);
        } finally {
          this.active.set(
            installationId,
            Math.max(0, (this.active.get(installationId) ?? 1) - 1),
          );
          if (
            queue.length === 0 &&
            (this.active.get(installationId) ?? 0) === 0
          )
            this.queues.delete(installationId);
          void this.drain(installationId);
        }
      })();
    }
  }
}

type Token = { token: string; expires_at: string; expiresAt?: string };
export const STORAGE_TOKEN_MAX_AGE_MS = 45 * 60_000;
export const STORAGE_TOKEN_MIN_REMAINING_MS = 5 * 60_000;
export const STORAGE_TOKEN_CACHE_MAX = 2000;

type TokenRequestOptions = { refresh?: boolean };
export type StorageTokenProvider = {
  repoWriteToken(
    input: {
      installationId: number;
      storageRepoId?: number | null;
      storageRepoName: string;
    },
    opts?: TokenRequestOptions,
  ): Promise<Token>;
  repoReadToken(
    input: {
      installationId: number;
      storageRepoId?: number | null;
      storageRepoName: string;
    },
    opts?: TokenRequestOptions,
  ): Promise<Token>;
  repoAdminToken?(
    input: { installationId: number; storageRepoName: string },
  ): Promise<Token>;
  adminProvisionToken(installationId: number): Promise<Token>;
};

type TokenProviderInput = {
  appId: string;
  privateKey: string | (() => ReturnType<typeof parsePrivateKey>);
  apiUrl?: string;
  fetch?: FetchLike;
  now?: () => number;
  cacheMax?: number;
  timeoutMs?: number;
  validateRepoName?: (name: string) => boolean;
  readPermissions?: Record<string, string>;
  writePermissions?: Record<string, string>;
  repoAdminPermissions?: Record<string, string>;
  missingRepoError?: () => Error;
  client?: {
    createInstallationToken(
      jwt: string,
      id: number,
      body: { repositories?: string[]; permissions: Record<string, string> },
    ): Promise<Token>;
  };
};

function statusError(error: Error, status: number): Error & { status: number } {
  Object.assign(error, { status });
  return error as Error & { status: number };
}

async function responseText(response: Response): Promise<string> {
  return (
    await response
      .clone()
      .text()
      .catch(() => "")
  ).slice(0, 1000);
}

function isTimeoutOrNetwork(error: unknown): boolean {
  return (
    error instanceof TypeError ||
    (error instanceof Error &&
      (error.name === "AbortError" || error.name === "TimeoutError"))
  );
}

/** Creates an installation-token provider with bounded, single-flight LRU caching. */
export function createStorageTokenProvider(
  input: TokenProviderInput,
): StorageTokenProvider {
  const now = input.now ?? Date.now;
  const key =
    typeof input.privateKey === "function"
      ? input.privateKey
      : () => parsePrivateKey(input.privateKey as string);
  const fetcher = input.fetch ?? fetch;
  const api = (input.apiUrl ?? "https://api.github.com").replace(/\/$/, "");
  const timeoutMs = input.timeoutMs ?? 5000;
  const cacheMax = input.cacheMax ?? STORAGE_TOKEN_CACHE_MAX;
  const cache = new Map<
    string,
    { token: Token; storedMs: number; expiresMs: number }
  >();
  const inFlight = new Map<string, Promise<Token>>();

  async function mint(
    installationId: number,
    body: { repositories?: string[]; permissions: Record<string, string> },
  ): Promise<Token> {
    const jwt = createAppJwt(input.appId, key(), Math.floor(now() / 1000)).jwt;
    if (input.client) {
      const token = await input.client.createInstallationToken(
        jwt,
        installationId,
        body,
      );
      return {
        ...token,
        expires_at: token.expires_at ?? token.expiresAt!,
        expiresAt: token.expiresAt ?? token.expires_at,
      };
    }

    let response: Response;
    try {
      response = await fetcher(
        `${api}/app/installations/${installationId}/access_tokens`,
        {
          method: "POST",
          headers: {
            Accept: "application/vnd.github+json",
            Authorization: `Bearer ${jwt}`,
            "Content-Type": "application/json",
          },
          body: JSON.stringify(body),
          signal: AbortSignal.timeout(timeoutMs),
        },
      );
    } catch (error) {
      if (isTimeoutOrNetwork(error) || error instanceof Error)
        throw new Error("storage token service unavailable");
      throw error;
    }
    if (!response.ok) {
      const text = await responseText(response);
      const rate =
        response.status === 429 ||
        (response.status === 403 &&
          (response.headers.has("retry-after") ||
            response.headers.get("x-ratelimit-remaining") === "0" ||
            /rate limit|secondary rate limit|abuse detection/i.test(text)));
      if (rate)
        throw new StorageRateLimitError(retryDelayMs(response, now) / 1000);
      if (response.status === 401) throw new StorageAppRejectedError();
      if (response.status === 404) {
        if (
          input.missingRepoError &&
          body.repositories?.length &&
          /repository|repositories/i.test(text)
        ) {
          throw input.missingRepoError();
        }
        throw new StorageForbiddenError();
      }
      if (response.status === 403)
        throw new StorageForbiddenError();
      if (response.status === 422) {
        if (
          input.missingRepoError &&
          body.repositories?.length &&
          /repository.*(does not exist|not found)|at least one repository.*not|repositories.*not/i.test(
            text,
          )
        ) {
          throw input.missingRepoError();
        }
        throw new StorageValidationError();
      }
      if (response.status >= 500)
        throw statusError(
          new Error("storage token service unavailable"),
          response.status,
        );
      throw statusError(
        new Error("storage token request failed"),
        response.status,
      );
    }
    const parsed = (await response.json()) as Token;
    if (!parsed.token || !(parsed.expires_at ?? parsed.expiresAt))
      throw new StorageValidationError();
    return {
      ...parsed,
      expires_at: parsed.expires_at ?? parsed.expiresAt!,
      expiresAt: parsed.expiresAt ?? parsed.expires_at,
    };
  }

  async function get(
    kind: string,
    installationId: number,
    storageRepoName: string,
    permissions: Record<string, string>,
    opts: TokenRequestOptions = {},
  ): Promise<Token> {
    if (!(input.validateRepoName ?? isOpaqueRepoName)(storageRepoName)) throw new StorageValidationError();
    const cacheKey = `${kind}:${installationId}:${storageRepoName}:${JSON.stringify(permissions)}`;
    if (opts.refresh) {
      cache.delete(cacheKey);
      inFlight.delete(cacheKey);
    } else {
      const entry = cache.get(cacheKey);
      const current = now();
      if (
        entry &&
        current - entry.storedMs < STORAGE_TOKEN_MAX_AGE_MS &&
        entry.expiresMs - current > STORAGE_TOKEN_MIN_REMAINING_MS
      ) {
        cache.delete(cacheKey);
        cache.set(cacheKey, entry);
        return entry.token;
      }
      if (entry) cache.delete(cacheKey);
      const active = inFlight.get(cacheKey);
      if (active) return active;
    }

    const promise = mint(installationId, {
      repositories: [storageRepoName],
      permissions,
    })
      .then((token) => {
        const current = inFlight.get(cacheKey);
        if (current === promise) inFlight.delete(cacheKey);
        if (cacheMax > 0) {
          cache.set(cacheKey, {
            token,
            storedMs: now(),
            expiresMs: new Date(token.expires_at ?? token.expiresAt!).getTime(),
          });
          while (cache.size > cacheMax)
            cache.delete(cache.keys().next().value!);
        }
        return token;
      })
      .catch((error) => {
        if (inFlight.get(cacheKey) === promise) inFlight.delete(cacheKey);
        throw error;
      });
    inFlight.set(cacheKey, promise);
    return promise;
  }

  return {
    repoWriteToken: (target, opts) =>
      get(
        "write",
        target.installationId,
        target.storageRepoName,
        input.writePermissions ?? { contents: "write", metadata: "read" },
        opts,
      ),
    repoReadToken: (target, opts) =>
      get(
        "read",
        target.installationId,
        target.storageRepoName,
        input.readPermissions ?? { contents: "read", metadata: "read" },
        opts,
      ),
    repoAdminToken: (target) => get(
          "admin",
          target.installationId,
          target.storageRepoName,
          input.repoAdminPermissions ?? { administration: "write", metadata: "read" },
        ),
    adminProvisionToken: (installationId) =>
      mint(installationId, {
        permissions: { administration: "write", metadata: "read" },
      }),
  };
}

function retryDelayMs(
  response: Response,
  now: () => number,
  random = Math.random,
  attempt = 0,
): number {
  const retryAfter = response.headers.get("retry-after");
  if (retryAfter) {
    const seconds = Number(retryAfter);
    if (Number.isFinite(seconds)) return Math.max(0, seconds * 1000);
    const date = Date.parse(retryAfter);
    if (Number.isFinite(date)) return Math.max(0, date - now());
  }
  const reset = Number(response.headers.get("x-ratelimit-reset"));
  if (Number.isFinite(reset) && reset > 0)
    return Math.max(0, reset * 1000 - now());
  return 250 * 2 ** attempt * (0.5 + 0.5 * random());
}

function isRateLimitedResponse(response: Response, body: string): boolean {
  return (
    response.status === 429 ||
    (response.status === 403 &&
      (response.headers.has("retry-after") ||
        response.headers.get("x-ratelimit-remaining") === "0" ||
        /rate limit|secondary rate limit|abuse detection/i.test(body)))
  );
}

function errorStatus(error: unknown): number | undefined {
  return typeof error === "object" && error !== null && "status" in error
    ? Number((error as { status?: unknown }).status)
    : undefined;
}

/** Performs a GitHub request with bounded rate-limit and transient retries. */
export async function request(
  fetcher: FetchLike,
  url: string,
  init: RequestInit,
  options: {
    maxRetries?: number;
    now?: () => number;
    sleep?: (ms: number) => Promise<void>;
    random?: () => number;
    timeoutMs?: number;
    maxRetryWaitMs?: number;
  } = {},
): Promise<Response> {
  const maxRetries = options.maxRetries ?? 4;
  const now = options.now ?? Date.now;
  const sleep =
    options.sleep ??
    ((ms) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  const random = options.random ?? Math.random;
  const timeoutMs = options.timeoutMs ?? 5000;
  const maxRetryWaitMs = options.maxRetryWaitMs ?? 15_000;
  for (let attempt = 0; ; attempt += 1) {
    let response: Response;
    try {
      response = await fetcher(url, {
        ...init,
        signal: init.signal ?? AbortSignal.timeout(timeoutMs),
      });
    } catch (error) {
      if (attempt >= maxRetries) throw new Error("storage request unavailable");
      const wait = Math.min(
        maxRetryWaitMs,
        250 * 2 ** attempt * (0.5 + 0.5 * random()),
      );
      if (wait > maxRetryWaitMs) throw new Error("storage request unavailable");
      await sleep(wait);
      continue;
    }
    if (response.ok) return response;
    const body = await responseText(response);
    const rate = isRateLimitedResponse(response, body);
    const transient = rate || response.status >= 500;
    if (transient) {
      const wait = retryDelayMs(response, now, random, attempt);
      if (attempt >= maxRetries || wait > maxRetryWaitMs) {
        if (rate)
          throw new StorageRateLimitError(Math.max(1, Math.ceil(wait / 1000)));
        throw statusError(
          new Error("storage request unavailable"),
          response.status,
        );
      }
      await sleep(wait);
      continue;
    }
    if (response.status === 401)
      throw statusError(new StorageAppRejectedError(), response.status);
    if (response.status === 403)
      throw statusError(new StorageForbiddenError(), response.status);
    if (response.status === 404)
      throw statusError(new StorageForbiddenError(), response.status);
    if (response.status === 409)
      throw statusError(new Error("storage conflict"), response.status);
    if (response.status === 422) {
      if (/already[ _-]?exists|name .* exists/i.test(body))
        throw statusError(new StorageAlreadyExistsError(), response.status);
      throw statusError(new StorageValidationError(), response.status);
    }
    throw statusError(
      new Error(`storage github request failed (${response.status})`),
      response.status,
    );
  }
}

export type StorageRepo = {
  id: number;
  full_name: string;
  name: string;
  private: boolean;
  default_branch: string;
};

type StorageClientInput = {
  apiUrl?: string;
  fetch?: FetchLike;
  tokens: StorageTokenProvider;
  queue?: InstallationMutationQueue;
  maxRetries?: number;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
  random?: () => number;
  timeoutMs?: number;
  maxRetryWaitMs?: number;
};

/** Creates a GitHub storage repository client. */
export function createStorageClient(input: StorageClientInput) {
  const api = (input.apiUrl ?? "https://api.github.com").replace(/\/$/, "");
  const fetcher = input.fetch ?? fetch;
  const queue = input.queue ?? new InstallationMutationQueue();
  const requestOptions = {
    maxRetries: input.maxRetries ?? 4,
    now: input.now,
    sleep: input.sleep,
    random: input.random,
    timeoutMs: input.timeoutMs,
    maxRetryWaitMs: input.maxRetryWaitMs,
  };
  const headers = (token: string) => ({
    Accept: "application/vnd.github+json",
    Authorization: `token ${token}`,
    "Content-Type": "application/json",
    "X-GitHub-Api-Version": "2022-11-28",
  });
  const path = (org: string, repo: string) =>
    `${api}/repos/${encodeURIComponent(org)}/${encodeURIComponent(repo)}`;

  async function getRepo(target: {
    installationId: number;
    org: string;
    repoName: string;
  }): Promise<StorageRepo> {
    if (!isOpaqueRepoName(target.repoName)) throw new StorageValidationError();
    const token = await input.tokens.repoReadToken({
      installationId: target.installationId,
      storageRepoName: target.repoName,
    });
    const response = await request(
      fetcher,
      path(target.org, target.repoName),
      { headers: headers(token.token) },
      requestOptions,
    );
    const repo = (await response.json()) as StorageRepo;
    if (
      !repo.private ||
      repo.full_name.toLowerCase() !==
        `${target.org}/${target.repoName}`.toLowerCase()
    )
      throw new StorageValidationError();
    return repo;
  }

  async function createPrivateRepo(target: {
    installationId: number;
    org: string;
    repoName: string;
  }): Promise<StorageRepo & { recovered?: boolean }> {
    if (!isOpaqueRepoName(target.repoName)) throw new StorageValidationError();
    const token = await input.tokens.adminProvisionToken(target.installationId);
    try {
      const response = await queue.run(target.installationId, () =>
        request(
          fetcher,
          `${api}/orgs/${encodeURIComponent(target.org)}/repos`,
          {
            method: "POST",
            headers: headers(token.token),
            body: JSON.stringify({
              name: target.repoName,
              private: true,
              auto_init: false,
              has_issues: false,
              has_projects: false,
              has_wiki: false,
            }),
          },
          requestOptions,
        ),
      );
      const repo = (await response.json()) as StorageRepo;
      if (
        !repo.private ||
        repo.full_name.toLowerCase() !==
          `${target.org}/${target.repoName}`.toLowerCase()
      )
        throw new StorageValidationError();
      return repo;
    } catch (error) {
      if (error instanceof StorageAlreadyExistsError)
        return { ...(await getRepo(target)), recovered: true };
      throw error;
    }
  }

  async function head(
    target: { org: string; repoName: string; branch: string },
    token: string,
  ): Promise<string | null> {
    try {
      const response = await request(
        fetcher,
        `${path(target.org, target.repoName)}/git/ref/heads/${encodeURIComponent(target.branch)}`,
        { headers: headers(token) },
        requestOptions,
      );
      return (
        String(
          ((await response.json()) as { object?: { sha?: string } }).object
            ?.sha ?? "",
        ) || null
      );
    } catch (error) {
      const status = errorStatus(error);
      if (status === 404 || status === 409) return null;
      throw error;
    }
  }

  async function contentExists(
    url: string,
    header: Record<string, string>,
  ): Promise<boolean> {
    try {
      await request(fetcher, url, { headers: header }, requestOptions);
      return true;
    } catch (error) {
      if (errorStatus(error) === 404) return false;
      throw error;
    }
  }

  async function seedManagedRepoInitialCommit(target: {
    installationId: number;
    org: string;
    repoName: string;
    branch: string;
    files: Record<string, string>;
    commitMessage: string;
    author?: { name: string; email: string };
  }): Promise<void> {
    if (!isOpaqueRepoName(target.repoName)) throw new StorageValidationError();
    const token = await input.tokens.repoWriteToken({
      installationId: target.installationId,
      storageRepoName: target.repoName,
    });
    const base = path(target.org, target.repoName);
    const header = headers(token.token);
    let parent = await head(target, token.token);
    let readmeCreated = false;
    if (parent === null) {
      const readme =
        target.files["README.md"] ??
        "# Memory repository\n\nThis repository is ready for your team memory.\n";
      await queue.run(target.installationId, () =>
        request(
          fetcher,
          `${base}/contents/README.md`,
          {
            method: "PUT",
            headers: header,
            body: JSON.stringify({
              message: "Initialize workspace memory",
              content: Buffer.from(readme).toString("base64"),
              branch: target.branch,
            }),
          },
          requestOptions,
        ),
      );
      readmeCreated = true;
      parent = await head(target, token.token);
      if (!parent) throw new Error("storage repository branch was not created");
    }

    const identitiesUrl = `${base}/contents/.org/identities.yaml?ref=${encodeURIComponent(parent)}`;
    const permissionsUrl = `${base}/contents/.permissions?ref=${encodeURIComponent(parent)}`;
    const identitiesExist = await contentExists(identitiesUrl, header);
    const permissionsExist = await contentExists(permissionsUrl, header);
    if (identitiesExist && permissionsExist) return;

    const parentCommit = await request(
      fetcher,
      `${base}/git/commits/${encodeURIComponent(parent)}`,
      { headers: header },
      requestOptions,
    );
    const treeSha = String(
      ((await parentCommit.json()) as { tree?: { sha?: string } }).tree?.sha ??
        "",
    );
    if (!treeSha) throw new StorageValidationError();
    const readmeExists =
      readmeCreated ||
      (await contentExists(
        `${base}/contents/README.md?ref=${encodeURIComponent(parent)}`,
        header,
      ));
    const entries = Object.entries(target.files).filter(
      ([file]) => file !== "README.md" || !readmeExists,
    );
    const treeResponse = await queue.run(target.installationId, () =>
      request(
        fetcher,
        `${base}/git/trees`,
        {
          method: "POST",
          headers: header,
          body: JSON.stringify({
            base_tree: treeSha,
            tree: entries.map(([file, content]) => ({
              path: file,
              mode: "100644",
              type: "blob",
              content,
            })),
          }),
        },
        requestOptions,
      ),
    );
    const tree = String(
      ((await treeResponse.json()) as { sha?: string }).sha ?? "",
    );
    if (!tree) throw new StorageValidationError();
    const commitResponse = await queue.run(target.installationId, () =>
      request(
        fetcher,
        `${base}/git/commits`,
        {
          method: "POST",
          headers: header,
          body: JSON.stringify({
            message: target.commitMessage,
            tree,
            parents: [parent],
            ...(target.author ? { author: target.author } : {}),
          }),
        },
        requestOptions,
      ),
    );
    const commit = String(
      ((await commitResponse.json()) as { sha?: string }).sha ?? "",
    );
    if (!commit) throw new StorageValidationError();
    await queue.run(target.installationId, () =>
      request(
        fetcher,
        `${base}/git/refs/heads/${encodeURIComponent(target.branch)}`,
        {
          method: "PATCH",
          headers: header,
          body: JSON.stringify({ sha: commit, force: false }),
        },
        requestOptions,
      ),
    );
  }

  async function deletePrivateRepo(target: {
    installationId: number;
    org: string;
    repoName: string;
  }): Promise<boolean> {
    if (!isOpaqueRepoName(target.repoName)) throw new StorageValidationError();
    const token = input.tokens.repoAdminToken
      ? await input.tokens.repoAdminToken({
          installationId: target.installationId,
          storageRepoName: target.repoName,
        })
      : await input.tokens.adminProvisionToken(target.installationId);
    const response = await queue
      .run(target.installationId, () =>
        request(
          fetcher,
          path(target.org, target.repoName),
          { method: "DELETE", headers: headers(token.token) },
          requestOptions,
        ),
      )
      .catch((error) => {
        if (errorStatus(error) === 404) return null;
        throw error;
      });
    return response === null || response.status === 204 || response.status === 404;
  }

  return { createPrivateRepo, getRepo, seedManagedRepoInitialCommit, deletePrivateRepo };
}

/** Creates an in-memory backend for development and tests. */
export function createMockStorageBackend() {
  const repos = new Map<string, StorageRepo & { files: Map<string, string> }>();
  const tokens: StorageTokenProvider = {
    async repoWriteToken(target) {
      if (!isOpaqueRepoName(target.storageRepoName))
        throw new StorageValidationError();
      const expiry = new Date(Date.now() + 3_600_000).toISOString();
      return {
        token: `mock-write-${target.installationId}-${target.storageRepoName}`,
        expires_at: expiry,
        expiresAt: expiry,
      };
    },
    async repoReadToken(target) {
      if (!isOpaqueRepoName(target.storageRepoName))
        throw new StorageValidationError();
      const expiry = new Date(Date.now() + 3_600_000).toISOString();
      return {
        token: `mock-read-${target.installationId}-${target.storageRepoName}`,
        expires_at: expiry,
        expiresAt: expiry,
      };
    },
    async repoAdminToken(target) {
      if (!isOpaqueRepoName(target.storageRepoName))
        throw new StorageValidationError();
      const expiry = new Date(Date.now() + 3_600_000).toISOString();
      return {
        token: `mock-admin-repo-${target.installationId}-${target.storageRepoName}`,
        expires_at: expiry,
        expiresAt: expiry,
      };
    },
    async adminProvisionToken(installationId) {
      const expiry = new Date(Date.now() + 3_600_000).toISOString();
      return {
        token: `mock-admin-${installationId}`,
        expires_at: expiry,
        expiresAt: expiry,
      };
    },
  };
  return {
    tokens,
    async createPrivateRepo(target: {
      installationId: number;
      org: string;
      repoName: string;
    }) {
      if (!isOpaqueRepoName(target.repoName))
        throw new StorageValidationError();
      const key = `${target.org}/${target.repoName}`;
      const existing = repos.get(key);
      if (existing) return { ...existing, recovered: true };
      const repo = {
        id: Math.floor(Math.random() * 2 ** 31),
        full_name: key,
        name: target.repoName,
        private: true,
        default_branch: "main",
        files: new Map<string, string>(),
      };
      repos.set(key, repo);
      return repo;
    },
    async getRepo(target: {
      installationId: number;
      org: string;
      repoName: string;
    }) {
      const repo = repos.get(`${target.org}/${target.repoName}`);
      if (!repo) throw new Error("storage repository missing");
      return repo;
    },
    async deletePrivateRepo(target: {
      installationId: number;
      org: string;
      repoName: string;
    }) {
      if (!isOpaqueRepoName(target.repoName))
        throw new StorageValidationError();
      return repos.delete(`${target.org}/${target.repoName}`);
    },
    async seedManagedRepoInitialCommit(target: {
      installationId: number;
      org: string;
      repoName: string;
      branch: string;
      files: Record<string, string>;
    }) {
      const repo = repos.get(`${target.org}/${target.repoName}`);
      if (!repo) throw new Error("storage repository missing");
      for (const [file, content] of Object.entries(target.files))
        repo.files.set(file, content);
    },
    async readFile(target: { org: string; repoName: string; path: string }) {
      return (
        repos.get(`${target.org}/${target.repoName}`)?.files.get(target.path) ??
        null
      );
    },
    async writeFile(target: {
      org: string;
      repoName: string;
      path: string;
      content: string;
    }) {
      const repo = repos.get(`${target.org}/${target.repoName}`);
      if (!repo) throw new Error("storage repository missing");
      repo.files.set(target.path, target.content);
    },
  };
}
