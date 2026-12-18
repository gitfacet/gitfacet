import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import pg from "pg";
import {
  buildArtifactsGitRemoteUrl, deleteArtifactsRepo, listArtifactsTokens, mintArtifactsWriteToken,
} from "./cloudflare-artifacts.ts";
import { encryptSyncToken } from "./facet-sync-crypto.ts";
import { callSyncGateway, syncFacet } from "./facet-sync.ts";
import { claimTarget, configureTarget, listTargets, scheduleTarget, syncBinding, syncLease, type SyncJob } from "./facet-sync-store.ts";

process.env.FACET_SYNC_ENCRYPTION_KEY = "ab".repeat(32);
const target = { account_id: "a".repeat(32), namespace: "default", repo_prefix: "ci", machine_id: "mch_ci", service_account_name: "agent-ci" };
const apiToken = "private-api-key";
const write = "private-write-token?expires=123";
const secret = "s".repeat(40);
const cfg = { accountId: target.account_id, namespace: target.namespace, apiToken };
const snapshot = { filter_hash: "b".repeat(64), facet_tip: "c".repeat(40), main_head: "d".repeat(40) };
const ok = (result: unknown) => Response.json({ success: true, result });
function job(): SyncJob {
  return {
    ...target, id: "target", lease_id: "lease", repo_id: "repo", workspace_id: "ws", repo: "acme/brain",
    authorized: true, delete_requested: false, encrypted_api_token: encryptSyncToken(apiToken, syncBinding(target)),
    generation: 1, active_remote_repo: "ci-g1", active_remote_id: "id-ci-g1", pending_generation: null,
    pending_filter_hash: null, pending_remote_id: null, retiring_remote_repo: null, retiring_remote_id: null,
    last_filter_hash: "a".repeat(64), last_facet_tip: "e".repeat(40),
  };
}

test("Artifacts client enforces TTL, pagination, destination validation and safe errors", async () => {
  assert.equal(buildArtifactsGitRemoteUrl(cfg.accountId, "default", "ci-g1"), `https://${cfg.accountId}.artifacts.cloudflare.net/git/default/ci-g1.git`);
  assert.throws(() => buildArtifactsGitRemoteUrl("x@evil", "default", "ci-g1"));
  assert.throws(() => buildArtifactsGitRemoteUrl(cfg.accountId, "..", "ci-g1"));
  for (const [ttl, expected] of [[10, 60], [7200, 3600]]) {
    await mintArtifactsWriteToken({ ...cfg, fetch: async (url, init) => {
      assert.equal(url, `https://api.cloudflare.com/client/v4/accounts/${cfg.accountId}/artifacts/namespaces/default/tokens`);
      assert.deepEqual(JSON.parse(String(init?.body)), { repo: "ci-g1", scope: "write", ttl: expected });
      assert.equal(init?.redirect, "error");
      return ok({ id: "t", scope: "write", plaintext: write });
    } }, "ci-g1", ttl);
  }
  const tokens = await listArtifactsTokens({ ...cfg, fetch: async (url) => {
    const page = new URL(String(url)).searchParams.get("page");
    return Response.json({ success: true, result: [{ id: page }], result_info: { total_pages: 2 } });
  } }, "ci-g1");
  assert.deepEqual(tokens, [{ id: "1" }, { id: "2" }]);
  for (const status of [202, 404]) await deleteArtifactsRepo({ ...cfg, fetch: async () => new Response(null, { status }) }, "ci-g1");
  for (const fetch of [async () => { throw new Error(apiToken); }, async () => new Response(write, { status: 500 }), async () => ok({ plaintext: write })]) {
    await assert.rejects(mintArtifactsWriteToken({ ...cfg, fetch }, "ci-g1", 60), (err) => !String(err).includes(apiToken) && !String(err).includes(write));
  }
});

test("signed push binds the path, machine and exact body and refuses redirects", async () => {
  Object.assign(process.env, { INTERNAL_API_SECRET: secret, APP_URL: "https://app.test", GITACL_GATEWAY_INTERNAL_URL: "https://gateway.test" });
  await callSyncGateway(job(), { operation: "push", token: write }, async (url, init) => {
    assert.equal(url, "https://gateway.test/internal/facet-push");
    assert.equal(init?.redirect, "error");
    const headers = new Headers(init?.headers);
    const body = String(init?.body);
    assert.equal(JSON.parse(body).machine_id, "mch_ci");
    assert.ok(!body.includes(apiToken));
    const hash = createHash("sha256").update(body).digest("hex");
    const canonical = ["POST", "/internal/facet-push", headers.get("x-gitfacet-timestamp"), headers.get("x-gitfacet-nonce"), hash].join("\n");
    assert.equal(headers.get("x-gitfacet-signature"), "sha256=" + createHmac("sha256", secret).update(canonical).digest("hex"));
    return Response.json({});
  });
});

function provider(events: string[]): typeof fetch {
  return async (url, init) => {
    const path = String(url).split("/default/")[1];
    const method = init?.method;
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer " + apiToken);
    if (path === "repos") {
      const { name, default_branch } = JSON.parse(String(init?.body));
      assert.equal(default_branch, "main");
      events.push("create " + name);
      return ok({ id: "id-" + name, name, token: "implicit" });
    }
    if (path === "tokens") {
      events.push("mint " + JSON.parse(String(init?.body)).repo);
      return ok({ id: "short", plaintext: write, scope: "write" });
    }
    if (method === "DELETE") {
      events.push("delete " + path);
      return new Response(null, { status: 202 });
    }
    const name = path.split("/")[1];
    if (path.includes("/tokens?")) return ok([{ id: "read" }, { id: "implicit" }]);
    return ok({ id: "id-" + name, name });
  };
}

function fixture(action: string, fail = false) {
  const events: string[] = [];
  const record = async (label: string) => { events.push(label); return 1; };
  const lease = {
    live: async () => {}, authorized: async () => {}, reserve: async () => 2, clearPending: () => record("cleared"),
    stage: () => record("staged"), clearRetiring: () => record("retired"),
    activate: (_: unknown, generation: number, name: string) => record(`switch ${generation} ${name}`),
    finish: async (status: string) => { events.push(status); }, fail: (reason: string) => record(reason),
  };
  const gateway = async (input: object) => {
    const request = input as Record<string, string>;
    if (request.operation === "inspect") return { action, snapshot };
    assert.equal(request.token, write);
    events.push("push");
    if (fail) throw new Error(write);
    return { pushed: snapshot.facet_tip };
  };
  return { events, gateway, lease, fetch: provider(events) };
}

test("rotation closes old tokens before export and repeats cleanup after atomic activation", async () => {
  const deps = fixture("rotate");
  await syncFacet(job(), deps);
  assert.deepEqual(deps.events, [
    "delete tokens/read?repo=ci-g1", "delete tokens/implicit?repo=ci-g1", "create ci-g2", "staged",
    "delete tokens/read?repo=ci-g2", "delete tokens/implicit?repo=ci-g2", "mint ci-g2", "push",
    "delete tokens/short?repo=ci-g2", "switch 2 ci-g2", "delete tokens/read?repo=ci-g1",
    "delete tokens/implicit?repo=ci-g1", "delete repos/ci-g1", "retired", "ready",
  ]);
});

test("same filter advances or does nothing, failed pushes never switch, missing machine retires without export", async () => {
  const same = { ...job(), last_filter_hash: snapshot.filter_hash };
  let deps = fixture("push");
  await syncFacet(same, deps);
  assert.deepEqual(deps.events, ["mint ci-g1", "push", "delete tokens/short?repo=ci-g1", "switch 1 ci-g1", "ready"]);
  deps = fixture("noop");
  await syncFacet({ ...same, last_facet_tip: snapshot.facet_tip }, deps);
  assert.deepEqual(deps.events, ["switch 1 ci-g1", "ready"]);
  deps = fixture("rotate", true);
  await syncFacet(job(), deps);
  assert.deepEqual(deps.events.slice(-2), ["delete tokens/short?repo=ci-g2", "unavailable"]);
  assert.ok(!deps.events.some((event) => event.startsWith("switch")));
  deps = fixture("push");
  await syncFacet({ ...same, authorized: false }, deps);
  assert.deepEqual(deps.events, ["delete tokens/read?repo=ci-g1", "delete tokens/implicit?repo=ci-g1", "delete repos/ci-g1", "revoked"]);
});

test("PostgreSQL claims, fencing, backoff, recovery and deletion", { skip: !process.env.FACET_SYNC_TEST_DATABASE_URL }, async () => {
  const db = new pg.Client({ connectionString: process.env.FACET_SYNC_TEST_DATABASE_URL });
  await db.connect();
  try {
    await db.query("BEGIN");
    await db.query(`INSERT INTO organization(id,name,slug,"createdAt") VALUES ('org_synctest','Sync test','sync-test',now())`);
    const ws = (await db.query("INSERT INTO workspaces(org_id,slug,name) VALUES ('org_synctest','sync-test','Sync test') RETURNING id")).rows[0].id;
    const repo = (await db.query("INSERT INTO workspace_repos(workspace_id,github_repo) VALUES ($1,'sync-test/repo') RETURNING id", [ws])).rows[0].id;
    await db.query("INSERT INTO workspace_service_accounts(machine_id,workspace_id,repo_id) VALUES ('mch_ci',$1,$2)", [ws,repo]);
    const id = (await configureTarget(db, repo, target, apiToken))!;
    assert.ok(id);
    assert.equal(await configureTarget(db, repo, target, apiToken), id);
    const first = (await claimTarget(db, id))!;
    assert.equal(first.repo, "sync-test/gh/sync-test/repo");
    assert.equal(await claimTarget(db, id), null);
    assert.equal(await scheduleTarget(db, repo, id, true), false);
    await db.query("UPDATE facet_sync_targets SET lease_until = now() - interval '1 second' WHERE id = $1", [id]);
    const retry = (await claimTarget(db, id))!;
    await assert.rejects(syncLease(db, first).reserve(), /expired/);
    await syncFacet(retry, { ...fixture("push", true), lease: syncLease(db, retry) });
    assert.equal(await claimTarget(db, id), null);
    const failed = (await listTargets(db, repo))[0];
    assert.equal(failed.retry_count, 1);
    assert.equal(failed.active_remote_repo, null);
    assert.equal(failed.last_error, "unavailable");
    assert.equal(await scheduleTarget(db, repo, id, false), true);
    const resumed = (await claimTarget(db, id))!;
    assert.equal(resumed.pending_generation, 1);
    await syncFacet(resumed, { ...fixture("push"), lease: syncLease(db, resumed) });
    const ready = (await listTargets(db, repo))[0];
    assert.equal(ready.active_remote_repo, "ci-g1");
    assert.equal(ready.status, "ready");
    assert.ok(!("encrypted_api_token" in ready));
    // Fail deletion after the switch. Recovery keeps the new pointer and retries
    // old-generation cleanup without creating or pushing a third generation.
    assert.equal(await scheduleTarget(db, repo, id, false), true);
    const rotating = (await claimTarget(db, id))!;
    const changed = { ...snapshot, filter_hash: "f".repeat(64) };
    const rotated = fixture("rotate");
    await syncFacet(rotating, {
      lease: syncLease(db, rotating),
      gateway: async (op) => "token" in op ? { pushed: changed.facet_tip } : { action: "rotate", snapshot: changed },
      fetch: async (url, init) => init?.method === "DELETE" && String(url).endsWith("/repos/ci-g1") ?
        new Response(null, { status: 503 }) : rotated.fetch(url, init),
    });
    const switched = (await listTargets(db, repo))[0];
    assert.equal(switched.active_remote_repo, "ci-g2");
    assert.equal(switched.last_error, "cleanup");
    assert.equal(await scheduleTarget(db, repo, id, false), true);
    const recovering = (await claimTarget(db, id))!;
    assert.equal(recovering.retiring_remote_repo, "ci-g1");
    const cleanup = fixture("noop");
    await syncFacet(recovering, {
      fetch: cleanup.fetch, lease: syncLease(db, recovering), gateway: async () => ({ action: "noop", snapshot: changed }),
    });
    assert.ok(cleanup.events.includes("delete repos/ci-g1"));
    assert.ok(!cleanup.events.some((event) => /create|mint/.test(event)));
    assert.equal((await listTargets(db, repo))[0].status, "ready");
    assert.equal(await scheduleTarget(db, repo, id, true), true);
    const removed = (await claimTarget(db, id))!;
    await syncFacet(removed, { ...fixture("push"), lease: syncLease(db, removed) });
    assert.deepEqual(await listTargets(db, repo), []);
  } finally {
    await db.query("ROLLBACK");
    await db.end();
  }
});
