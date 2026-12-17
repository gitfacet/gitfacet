import test from "node:test";
import assert from "node:assert/strict";
import {
  generateOpaqueRepoName,
  isOpaqueRepoName,
  createMockStorageBackend,
  InstallationMutationQueue,
  StorageRateLimitError,
  StorageForbiddenError,
  request,
  createStorageTokenProvider,
  createStorageClient,
  StorageValidationError,
} from "./github-storage.ts";
test("opaque storage names are lowercase Crockford ULIDs", () => {
  const name = generateOpaqueRepoName();
  assert.equal(name.length, 28);
  assert.equal(isOpaqueRepoName(name), true);
  assert.equal(isOpaqueRepoName("r-settings"), false);
});
test("mock storage creation and initial commit are idempotent", async () => {
  const b = createMockStorageBackend();
  const input = {
    installationId: 1,
    org: "storage",
    repoName: generateOpaqueRepoName(),
  };
  const first = await b.createPrivateRepo(input);
  const second = await b.createPrivateRepo(input);
  assert.equal(second.recovered, true);
  await b.seedManagedRepoInitialCommit({
    ...input,
    branch: "main",
    files: { ".permissions": "version: 2\n" },
  });
  assert.equal(
    await b.readFile({ ...input, path: ".permissions" }),
    "version: 2\n",
  );
  assert.equal(first.private, true);
});

test("mutation queue keeps cooldowns isolated by installation", async () => {
  let now = 0;
  const waits: number[] = [];
  const queue = new InstallationMutationQueue({
    now: () => now,
    minIntervalMs: 0,
    sleep: async (ms) => {
      waits.push(ms);
      now += ms;
    },
  });
  queue.blockFor(1, 1000);
  await queue.run(2, async () => "two");
  assert.equal(queue.cooldownUntilMs(1), 1000);
  assert.equal(waits.length, 0);
  await assert.rejects(
    () =>
      queue.run(1, async () => {
        throw new StorageRateLimitError(2);
      }),
    StorageRateLimitError,
  );
  assert.equal(queue.cooldownUntilMs(1), 3000);
});

test("mutation queue rejects saturation with a rate-limit error", async () => {
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  const queue = new InstallationMutationQueue({ maxDepth: 1 });
  const first = queue.run(1, () => pending);
  await assert.rejects(
    () => queue.run(1, async () => undefined),
    StorageRateLimitError,
  );
  release();
  await first;
});

test("request retries rate limits and transient responses with injectable timing", async () => {
  let calls = 0;
  const sleeps: number[] = [];
  const response = (status: number, headers: Record<string, string> = {}) =>
    new Response(JSON.stringify({ message: "secondary rate limit" }), {
      status,
      headers,
    });
  const result = await request(
    async () => {
      calls += 1;
      return calls === 1
        ? response(429, { "retry-after": "2" })
        : new Response("ok", { status: 200 });
    },
    "https://example.test",
    {},
    {
      maxRetries: 2,
      sleep: async (ms) => sleeps.push(ms),
      now: () => 1_000_000,
    },
  );
  assert.equal(result.status, 200);
  assert.deepEqual(sleeps, [2000]);
});

test("request distinguishes permanent and rate-limited forbidden responses", async () => {
  await assert.rejects(
    () =>
      request(
        async () => new Response("suspended", { status: 403 }),
        "https://example.test",
        {},
        { maxRetries: 2, sleep: async () => undefined },
      ),
    StorageForbiddenError,
  );
  await assert.rejects(
    () =>
      request(
        async () =>
          new Response("rate limit", {
            status: 403,
            headers: { "x-ratelimit-remaining": "0" },
          }),
        "https://example.test",
        {},
        { maxRetries: 0, sleep: async () => undefined },
      ),
    StorageRateLimitError,
  );
});

test("request fails fast when the rate-limit wait exceeds its bound", async () => {
  await assert.rejects(
    () =>
      request(
        async () =>
          new Response("rate limit", {
            status: 429,
            headers: { "retry-after": "60" },
          }),
        "https://example.test",
        {},
        { maxRetries: 5, maxRetryWaitMs: 100, sleep: async () => undefined },
      ),
    (error: unknown) =>
      error instanceof StorageRateLimitError && error.retryAfterSec === 60,
  );
});

test("storage token provider validates opaque names, coalesces, refreshes, and does not cache failures", async () => {
  const { generateKeyPairSync } = await import("node:crypto");
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  let mints = 0;
  const provider = createStorageTokenProvider({
    appId: "app",
    privateKey: () => privateKey,
    now: () => 1_000_000,
    client: {
      async createInstallationToken() {
        mints += 1;
        if (mints === 3) throw new Error("mint failed");
        return {
          token: `token-${mints}`,
          expires_at: new Date(1_000_000 + 3_600_000).toISOString(),
        };
      },
    },
  });
  const name = generateOpaqueRepoName(1);
  await assert.rejects(
    () =>
      provider.repoReadToken({
        installationId: 1,
        storageRepoName: "r-invalid",
      }),
    StorageValidationError,
  );
  const [a, b] = await Promise.all([
    provider.repoReadToken({ installationId: 1, storageRepoName: name }),
    provider.repoReadToken({ installationId: 1, storageRepoName: name }),
  ]);
  assert.equal(a.token, b.token);
  assert.equal(mints, 1);
  const refreshed = await provider.repoReadToken(
    { installationId: 1, storageRepoName: name },
    { refresh: true },
  );
  assert.equal(refreshed.token, "token-2");
  await assert.rejects(() =>
    provider.repoReadToken({
      installationId: 1,
      storageRepoName: generateOpaqueRepoName(2),
    }),
  );
  await provider.repoReadToken({
    installationId: 1,
    storageRepoName: generateOpaqueRepoName(3),
  });
  assert.equal(mints, 4);
  const admin = await provider.adminProvisionToken(1);
  assert.equal(admin.token, "token-5");
});

test("seed uses the parent tree SHA and commits directory files atomically", async () => {
  const name = generateOpaqueRepoName(1);
  const calls: { url: string; init?: RequestInit }[] = [];
  const responses = [
    new Response("missing", { status: 404 }),
    new Response("{}", { status: 201 }),
    new Response(JSON.stringify({ object: { sha: "parent-sha" } }), {
      status: 200,
    }),
    new Response("missing", { status: 404 }),
    new Response("missing", { status: 404 }),
    new Response(JSON.stringify({ tree: { sha: "parent-tree-sha" } }), {
      status: 200,
    }),
    new Response(JSON.stringify({ sha: "new-tree" }), { status: 201 }),
    new Response(JSON.stringify({ sha: "new-commit" }), { status: 201 }),
    new Response("", { status: 200 }),
  ];
  const client = createStorageClient({
    tokens: {
      async repoWriteToken() {
        return {
          token: "write",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
      async repoReadToken() {
        return {
          token: "read",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
      async adminProvisionToken() {
        return {
          token: "admin",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
    },
    fetch: async (url, init) => {
      calls.push({ url, init });
      return responses.shift() ?? new Response("unexpected", { status: 500 });
    },
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    maxRetries: 0,
  });
  await client.seedManagedRepoInitialCommit({
    installationId: 1,
    org: "storage",
    repoName: name,
    branch: "main",
    files: {
      ".org/identities.yaml": "identities",
      ".permissions": "permissions",
      "README.md": "readme",
    },
    commitMessage: "Initialize",
    author: { name: "admin", email: "admin@example.com" },
  });
  const treeCall = calls.find((call) => call.url.endsWith("/git/trees"));
  assert.ok(treeCall);
  const treeBody = JSON.parse(String(treeCall.init?.body));
  assert.equal(treeBody.base_tree, "parent-tree-sha");
  assert.deepEqual(
    treeBody.tree.map((entry: { path: string }) => entry.path).sort(),
    [".org/identities.yaml", ".permissions"],
  );
  const commitCall = calls.find((call) => call.url.endsWith("/git/commits"));
  assert.deepEqual(JSON.parse(String(commitCall?.init?.body)).parents, [
    "parent-sha",
  ]);
});

test("createPrivateRepo requests a private non-initialized repository and recovers existing repositories", async () => {
  const name = generateOpaqueRepoName(2);
  const bodies: unknown[] = [];
  let calls = 0;
  const client = createStorageClient({
    tokens: {
      async repoWriteToken() {
        return {
          token: "write",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
      async repoReadToken() {
        return {
          token: "read",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
      async adminProvisionToken() {
        return {
          token: "admin",
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
    },
    fetch: async (_url, init) => {
      calls += 1;
      if (init?.body) bodies.push(JSON.parse(String(init.body)));
      if (calls === 1)
        return new Response(
          JSON.stringify({ message: "name already exists on this account" }),
          { status: 422 },
        );
      return new Response(
        JSON.stringify({
          id: 44,
          full_name: `storage/${name}`,
          name,
          private: true,
          default_branch: "main",
        }),
        { status: 200 },
      );
    },
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    maxRetries: 0,
  });
  const result = await client.createPrivateRepo({
    installationId: 1,
    org: "storage",
    repoName: name,
  });
  assert.equal(result.recovered, true);
  assert.equal(result.private, true);
  assert.equal(result.full_name, `storage/${name}`);
  assert.deepEqual(bodies[0], {
    name,
    private: true,
    auto_init: false,
    has_issues: false,
    has_projects: false,
    has_wiki: false,
  });
});

test("deletePrivateRepo validates opaque names, queues mutations, handles 204/404/403, and falls back to adminProvisionToken", async () => {
  const opaque = generateOpaqueRepoName(3);
  const waits: number[] = [];
  let now = 0;
  const queue = new InstallationMutationQueue({
    now: () => now,
    minIntervalMs: 250,
    sleep: async (ms) => {
      waits.push(ms);
      now += ms;
    },
  });

  let tokenCalls = 0;
  let fetchCalls = 0;
  const calls: { url: string; method?: string; auth?: string | null }[] = [];
  let nextStatus = 204;

  const client = createStorageClient({
    tokens: {
      async repoWriteToken() {
        return { token: "w", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
      async repoReadToken() {
        return { token: "r", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
      async repoAdminToken({ storageRepoName }) {
        tokenCalls++;
        return {
          token: `repo-admin-${storageRepoName}`,
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        };
      },
      async adminProvisionToken() {
        tokenCalls++;
        return { token: "prov-admin", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
    },
    fetch: async (url, init) => {
      fetchCalls++;
      const headers = new Headers(init?.headers);
      calls.push({ url, method: init?.method, auth: headers.get("authorization") });
      if (nextStatus === 429) {
        return new Response("rate limited", { status: 429, headers: { "retry-after": "2" } });
      }
      return new Response(null, { status: nextStatus });
    },
    queue,
    maxRetries: 0,
  });

  await assert.rejects(
    () => client.deletePrivateRepo({ installationId: 10, org: "storage", repoName: "not-opaque" }),
    StorageValidationError,
  );
  assert.equal(tokenCalls, 0);
  assert.equal(fetchCalls, 0);

  assert.equal(await client.deletePrivateRepo({ installationId: 10, org: "storage", repoName: opaque }), true);
  assert.equal(calls.at(-1)?.method, "DELETE");
  assert.equal(calls.at(-1)?.url, `https://api.github.com/repos/storage/${opaque}`);
  assert.equal(calls.at(-1)?.auth, `token repo-admin-${opaque}`);

  nextStatus = 404;
  assert.equal(await client.deletePrivateRepo({ installationId: 10, org: "storage", repoName: opaque }), true);
  assert.deepEqual(waits, [250], "second mutation through deletePrivateRepo respects installation queue spacing");

  nextStatus = 429;
  await assert.rejects(
    () => client.deletePrivateRepo({ installationId: 10, org: "storage", repoName: opaque }),
    StorageRateLimitError,
  );
  assert.equal(queue.cooldownUntilMs(10), 2500);

  nextStatus = 200;
  await queue.run(10, async () => "after-cooldown");
  assert.equal(waits.at(-1), 2000);

  nextStatus = 403;
  await assert.rejects(
    () => client.deletePrivateRepo({ installationId: 11, org: "storage", repoName: opaque }),
    StorageForbiddenError,
  );

  // Fallback to adminProvisionToken when repoAdminToken is omitted.
  const fallbackCalls: string[] = [];
  const fallbackClient = createStorageClient({
    tokens: {
      async repoWriteToken() {
        return { token: "w", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
      async repoReadToken() {
        return { token: "r", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
      async adminProvisionToken() {
        return { token: "prov-fallback", expires_at: new Date(Date.now() + 3_600_000).toISOString() };
      },
    },
    fetch: async (_url, init) => {
      fallbackCalls.push(new Headers(init?.headers).get("authorization") ?? "");
      return new Response(null, { status: 204 });
    },
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    maxRetries: 0,
  });
  assert.equal(await fallbackClient.deletePrivateRepo({ installationId: 12, org: "storage", repoName: opaque }), true);
  assert.deepEqual(fallbackCalls, ["token prov-fallback"]);
});
