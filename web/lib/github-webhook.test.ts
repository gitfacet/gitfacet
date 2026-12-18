// GitHub webhook (§4.3.7): signature, anti-replay, event table.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { handleWebhook, MAX_WEBHOOK_BYTES, verifySignature, type WebhookDeps } from "./github-webhook.ts";
import { syncInstallation } from "./github-sync.ts";
import { memoryStore } from "./testing/memory-store.ts";

const SECRET = "webhook-secret-for-tests";
const enc = new TextEncoder();
const sign = (b: Uint8Array) => `sha256=${createHmac("sha256", SECRET).update(b).digest("hex")}`;
let n = 0;

async function setup() {
  const store = memoryStore();
  const ws = await store.upsertWorkspace("org_acme", "acme", "Acme");
  await store.linkInstallation(ws, {
    installationId: 7, accountId: 1, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected",
    htmlUrl: "x", installedByUserId: "user_a", installedByGithubId: 1, installedByGithubLogin: "a",
  });
  await store.upsertRepo((await store.getInstallation(7))!, { githubRepoId: 42, githubRepo: "acme/docs", defaultBranch: "main", private: true }, true);
  store.state.writes = 0;
  const synced: number[] = [];
  const forgotten: number[] = [];
  const deps: WebhookDeps = { store, syncInstallation: async (id) => void synced.push(id), forgetTokens: (id) => void forgotten.push(id), log: () => {} };
  return { store, deps, synced, forgotten };
}

function delivery(event: string, payload: object, opts: { sig?: string | null; id?: string } = {}) {
  const raw = enc.encode(JSON.stringify(payload));
  return { raw, signature: opts.sig === undefined ? sign(raw) : opts.sig, delivery: opts.id ?? `d-${++n}`, event };
}

test("signature: valid accepted; missing, malformed, wrong, or 1-byte tampered body -> 401", async () => {
  const s = await setup();
  const d = delivery("ping", { zen: "x" });
  assert.equal(verifySignature(d.raw, d.signature, SECRET), true);
  assert.equal(await handleWebhook(d, SECRET, s.deps), 200);
  for (const sig of [null, "sha256=zz", "sha1=" + "0".repeat(40), "sha256=" + "0".repeat(64), sign(d.raw).toUpperCase()]) {
    assert.equal(await handleWebhook({ ...delivery("ping", { zen: "x" }), signature: sig }, SECRET, s.deps), 401, String(sig));
  }
  const tampered = new Uint8Array(d.raw);
  tampered[3] ^= 1;
  assert.equal(await handleWebhook({ ...d, raw: tampered, delivery: "other" }, SECRET, s.deps), 401);
});

test("missing secret -> 503; body too large -> 413", async () => {
  const s = await setup();
  assert.equal(await handleWebhook(delivery("ping", {}), undefined, s.deps), 503);
  const big = new Uint8Array(MAX_WEBHOOK_BYTES + 1);
  assert.equal(await handleWebhook({ raw: big, signature: sign(big), delivery: "big", event: "ping" }, SECRET, s.deps), 413);
});

test("same delivery received twice -> handled once", async () => {
  const s = await setup();
  const d = delivery("installation_repositories", { action: "added", installation: { id: 7 } }, { id: "same-id" });
  assert.equal(await handleWebhook(d, SECRET, s.deps), 200);
  assert.equal(await handleWebhook(d, SECRET, s.deps), 200);
  assert.deepEqual(s.synced, [7]);
});

test("event table", async () => {
  const cases: [string, string, (s: Awaited<ReturnType<typeof setup>>) => void][] = [
    ["installation", "created", (s) => assert.deepEqual(s.synced, [7])],
    ["installation", "deleted", (s) => {
      assert.equal(s.store.state.installations[0].status, "deleted");
      assert.equal(s.store.state.repos.length, 0);
      assert.deepEqual(s.forgotten, [7]);
    }],
    ["installation", "suspend", (s) => {
      assert.equal(s.store.state.installations[0].status, "suspended");
      assert.deepEqual(s.forgotten, [7]);
      assert.deepEqual(s.synced, []);
    }],
    ["installation", "unsuspend", (s) => {
      assert.equal(s.store.state.installations[0].status, "active");
      assert.deepEqual(s.synced, [7]);
    }],
    ["installation_repositories", "added", (s) => assert.deepEqual(s.synced, [7])],
    ["installation_repositories", "removed", (s) => assert.deepEqual(s.synced, [7])],
    ["repository", "renamed", (s) => assert.deepEqual(s.synced, [7])],
    ["repository", "transferred", (s) => assert.deepEqual(s.synced, [7])],
    ["repository", "deleted", (s) => assert.deepEqual(s.synced, [7])],
    ["repository", "edited", (s) => assert.deepEqual(s.synced, [7])],
    ["installation_target", "renamed", (s) => assert.deepEqual(s.synced, [7])],
    ["push", "", (s) => {
      assert.deepEqual(s.synced, []);
      assert.equal(s.store.state.writes, 0);
    }],
  ];
  for (const [event, action, check] of cases) {
    const s = await setup();
    assert.equal(await handleWebhook(delivery(event, { action, installation: { id: 7 } }), SECRET, s.deps), 200, `${event}.${action}`);
    check(s);
  }
});

test("unknown installation -> 200 with no writes", async () => {
  const s = await setup();
  for (const [event, action] of [["installation", "deleted"], ["installation", "created"], ["installation_repositories", "added"]]) {
    assert.equal(await handleWebhook(delivery(event, { action, installation: { id: 999 } }), SECRET, s.deps), 200);
  }
  assert.equal(s.store.state.writes, 0);
  assert.deepEqual(s.synced, []);
  assert.equal(s.store.state.installations.length, 1);
});

test("adding a repository to a backup installation refreshes its status without discovering origins", async () => {
  const { store, deps } = await setup();
  store.state.installations[0].backupOnly = true;
  store.state.repos = [];
  const calls: string[] = [];
  deps.syncInstallation = (id) => syncInstallation(id, {
    store, appJwt: () => "app", forgetTokens: deps.forgetTokens,
    metadataToken: async () => { calls.push("token"); return "metadata"; },
    client: {
      async getInstallation() {
        calls.push("status");
        return { id, account: { id: 1, login: "acme", type: "Organization" }, repository_selection: "selected",
          html_url: "https://github.com/acme", suspended_at: null };
      },
      async listInstallationRepos() {
        calls.push("repositories");
        return [{ id: 85, full_name: "acme/extra", name: "extra", default_branch: "main", private: true }];
      },
    },
  });
  const event = delivery("installation_repositories", { installation: { id: 7 }, action: "added" });
  assert.equal(await handleWebhook(event, SECRET, deps), 200);
  assert.deepEqual(calls, ["status"]);
  assert.ok(store.state.installations[0].lastSyncedAt);
  assert.deepEqual(store.state.repos, []);
});
