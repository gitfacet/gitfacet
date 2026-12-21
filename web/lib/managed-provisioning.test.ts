import test from "node:test";
import assert from "node:assert/strict";
import { memoryStore } from "./testing/memory-store.ts";
import {
  handleProvisionRepoRequest,
  provisionWorkspaceManagedRepo,
} from "./managed-provisioning.ts";
test("managed provisioning coalesces and returns the persisted row", async () => {
  const store = memoryStore();
  const ws = await store.upsertWorkspace("org_test", "acme", "Acme");
  let creates = 0;
  const storage = {
    async createPrivateRepo(x: any) {
      creates++;
      return {
        id: 9,
        full_name: `${x.org}/${x.repoName}`,
        name: x.repoName,
        private: true,
        default_branch: "main",
      };
    },
    async getRepo() {
      throw new Error("unexpected");
    },
    async seedManagedRepoInitialCommit() {},
  };
  const deps = {
    store,
    config: {
      shards: [
        { org: "storage", installationId: 1, weight: 1, acceptNew: true },
      ],
    },
    storage,
    identity: { sub: "user_test", emails: ["admin@example.com"] },
    issuerUrl: "https://example.test/api/auth",
  };
  const [a, b] = await Promise.all([
    provisionWorkspaceManagedRepo(deps, { workspaceId: ws.id }),
    provisionWorkspaceManagedRepo(deps, { workspaceId: ws.id }),
  ]);
  assert.equal(a.id, b.id);
  assert.equal(creates, 1);
  assert.equal(a.provisioningState, "ready");
});

test("ready repositories short-circuit without calling storage", async () => {
  const store = memoryStore();
  const ws = await store.upsertWorkspace("org_ready", "ready", "Ready");
  let calls = 0;
  const storage = {
    async createPrivateRepo(x: any) {
      calls += 1;
      return {
        id: 11,
        full_name: `${x.org}/${x.repoName}`,
        name: x.repoName,
        private: true,
        default_branch: "main",
      };
    },
    async getRepo() {
      throw new Error("unused");
    },
    async seedManagedRepoInitialCommit() {},
  };
  const deps = {
    store,
    config: {
      shards: [
        { org: "storage", installationId: 7, weight: 1, acceptNew: true },
      ],
    },
    storage,
    identity: { sub: "user_ready", emails: ["ready@example.com"] },
    issuerUrl: "https://example.test/issuer",
  };
  const first = await provisionWorkspaceManagedRepo(deps, {
    workspaceId: ws.id,
  });
  assert.equal(first.provisioningState, "ready");
  const second = await provisionWorkspaceManagedRepo(deps, {
    workspaceId: ws.id,
  });
  assert.equal(second.id, first.id);
  assert.equal(calls, 1);
});

test("failed retries reuse pinned shard metadata even when the shard stops accepting work", async () => {
  const store = memoryStore();
  const ws = await store.upsertWorkspace("org_retry", "retry", "Retry");
  let attempts = 0;
  const storage = {
    async createPrivateRepo(x: any) {
      attempts += 1;
      if (attempts === 1) throw new Error("tenant=secret should not persist");
      return {
        id: 12,
        full_name: `${x.org}/${x.repoName}`,
        name: x.repoName,
        private: true,
        default_branch: "main",
      };
    },
    async getRepo() {
      throw new Error("unused");
    },
    async seedManagedRepoInitialCommit() {},
  };
  const firstDeps = {
    store,
    config: {
      shards: [
        { org: "pinned", installationId: 8, weight: 1, acceptNew: true },
      ],
    },
    storage,
    identity: { sub: "user_retry", emails: ["retry@example.com"] },
    issuerUrl: "https://example.test/issuer",
  };
  await assert.rejects(() =>
    provisionWorkspaceManagedRepo(firstDeps, { workspaceId: ws.id }),
  );
  const failed = await store.getManagedRepo(ws.id, "workspace");
  assert.equal(failed?.provisioningState, "failed");
  const second = await provisionWorkspaceManagedRepo(
    {
      ...firstDeps,
      config: {
        shards: [
          { org: "pinned", installationId: 8, weight: 1, acceptNew: false },
        ],
      },
    },
    { workspaceId: ws.id },
  );
  assert.equal(second.provisioningState, "ready");
  assert.equal(second.storageOrg, failed?.storageOrg);
  assert.equal(second.storageRepoName, failed?.storageRepoName);
  assert.equal(second.provisioningError, null);
});

test("provisioning errors are sanitized", async () => {
  const store = memoryStore();
  const ws = await store.upsertWorkspace(
    "org_secret",
    "secret",
    "Secret Organization",
  );
  const storage = {
    async createPrivateRepo() {
      throw new Error(
        "token=private org=customer r-0123456789abcdefghjkmnpqrs",
      );
    },
    async getRepo() {
      throw new Error("unused");
    },
    async seedManagedRepoInitialCommit() {},
  };
  const deps = {
    store,
    config: {
      shards: [
        { org: "storage", installationId: 9, weight: 1, acceptNew: true },
      ],
    },
    storage,
    identity: { sub: "user_secret", emails: ["secret@example.com"] },
    issuerUrl: "https://example.test/issuer",
  };
  await assert.rejects(() =>
    provisionWorkspaceManagedRepo(deps, { workspaceId: ws.id }),
  );
  const failed = await store.getManagedRepo(ws.id, "workspace");
  assert.equal(failed?.provisioningError, "storage operation unavailable");
  assert.doesNotMatch(
    failed?.provisioningError ?? "",
    /token|customer|r-0123456789/,
  );
});

test("provision request enforces origin and administrator checks", async () => {
  const store = memoryStore();
  const base = {
    store,
    config: {
      mode: "mock" as const,
      shards: [
        { org: "storage", installationId: 10, weight: 1, acceptNew: true },
      ],
    },
    storage: {
      async createPrivateRepo(x: any) {
        return {
          id: 20,
          full_name: `${x.org}/${x.repoName}`,
          name: x.repoName,
          private: true,
          default_branch: "main",
        };
      },
      async getRepo() {
        throw new Error("unused");
      },
      async seedManagedRepoInitialCommit() {},
    },
    currentSession: async () => ({
      userId: "user_admin",
      orgId: "org_request",
      orgRole: "org:admin",
    }),
    currentIdentity: async () => ({
      sub: "user_admin",
      emails: ["admin@example.com"],
    }),
    getOrg: async () => ({ slug: "Acme", name: "Acme" }),
    isOrgAdmin: async () => true,
    issuerUrl: "https://example.test/issuer",
    appUrl: "https://app.example.test",
  };
  const foreign = await handleProvisionRepoRequest(
    new Request("https://app.example.test/api/org/repos/provision", {
      method: "POST",
      headers: {
        origin: "https://evil.example.test",
        "content-type": "application/json",
      },
      body: "{}",
    }),
    base,
  );
  assert.equal(foreign.status, 403);
  const missingOrigin = await handleProvisionRepoRequest(
    new Request("https://app.example.test/api/org/repos/provision", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: "{}",
    }),
    base,
  );
  assert.equal(missingOrigin.status, 403);
  assert.equal(
    (await handleProvisionRepoRequest(
      new Request("https://app.example.test/api/org/repos/provision", {
        method: "POST",
        headers: { origin: "https://app.example.test", "content-type": "application/json" },
        body: "{}",
      }),
      { ...base, appUrl: undefined },
    )).status,
    403,
  );
  assert.equal(
    (await handleProvisionRepoRequest(
      new Request("https://app.example.test/api/org/repos/provision", {
        method: "POST",
        headers: { origin: "https://app.example.test", "content-type": "application/json" },
        body: "{}",
      }),
      { ...base, appUrl: "" },
    )).status,
    403,
  );
  const ok = await handleProvisionRepoRequest(
    new Request("https://app.example.test/api/org/repos/provision", {
      method: "POST",
      headers: {
        origin: "https://app.example.test",
        "content-type": "application/json",
      },
      body: JSON.stringify({ repoSlug: "team-memory" }),
    }),
    base,
  );
  assert.equal(ok.status, 200);
  const body = (await ok.json()) as { repo: Record<string, unknown> };
  assert.equal(body.repo.publicName, "acme/team-memory");
  assert.equal("storageOrg" in body.repo, false);
  assert.equal("storageRepoName" in body.repo, false);
  assert.equal("storageInstallationId" in body.repo, false);
  assert.equal("storageRepoId" in body.repo, false);
  assert.equal("githubRepo" in body.repo, false);
});
