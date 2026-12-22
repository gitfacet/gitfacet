import test from "node:test";
import assert from "node:assert/strict";
import { clampReconcileDeletes, clampReconcileWork, MAX_RECONCILE_WORK, orphanNameDigest, reconcileRunnerSecrets, type OrphanRow } from "./ci-reconcile.ts";

test("orphan reconciliation respects grace period and re-declaration", async () => {
  const rows = new Map<string, OrphanRow>();
  const deleted: string[] = [];
  const backend = {
    async listSecrets() { return ["OLD", "RESTORED"]; },
    async deleteSecret(_target: { repoName: string }, name: string) { deleted.push(name); },
    async getOrphan(repo: string, digest: string) { return rows.get(`${repo}:${digest}`) || null; },
    async recordOrphan(row: OrphanRow) { rows.set(`${row.runnerRepo}:${row.nameDigest}`, row); },
    async clearOrphan(repo: string, digest: string) { rows.delete(`${repo}:${digest}`); },
  };
  const now = 1_000_000;
  rows.set(`ci-x:${orphanNameDigest("ci-x", "OLD")}`, { runnerRepo: "ci-x", nameDigest: orphanNameDigest("ci-x", "OLD"), firstOrphanedAt: now - 8 * 86400000 });
  rows.set(`ci-x:${orphanNameDigest("ci-x", "RESTORED")}`, { runnerRepo: "ci-x", nameDigest: orphanNameDigest("ci-x", "RESTORED"), firstOrphanedAt: now - 8 * 86400000 });
  assert.deepEqual(await reconcileRunnerSecrets(backend, { org: "acme", installationId: 1, repoName: "ci-x" }, ["RESTORED"], { now }), { inspected: 2, recorded: 0, deleted: 1, cleared: 1, remaining: 1, truncated: false });
  assert.deepEqual(deleted, ["OLD"]);
});

test("bounded reconciliation reports truncation and keeps remaining secrets", async () => {
  const deleted: string[] = [];
  const backend = {
    async listSecrets() { return ["A", "B", "C"]; },
    async deleteSecret(_target: { repoName: string }, name: string) { deleted.push(name); },
    async getOrphan() { return { runnerRepo: "ci-x", nameDigest: "d", firstOrphanedAt: 0 }; },
    async recordOrphan() {},
    async clearOrphan() {},
  };
  const result = await reconcileRunnerSecrets(backend, { org: "acme", installationId: 1, repoName: "ci-x" }, [], { now: 8 * 86400000, maxWork: 1 });
  assert.equal(result.truncated, true);
  assert.equal(result.remaining, 2);
  assert.deepEqual(deleted, ["A"]);
});

test("reconciliation clamps work and delete limits to MAX_RECONCILE_WORK", async () => {
  assert.equal(clampReconcileWork(100_000), MAX_RECONCILE_WORK);
  assert.equal(clampReconcileWork(0), 1);
  assert.equal(clampReconcileWork(Number.POSITIVE_INFINITY), 100);
  assert.equal(clampReconcileDeletes(100_000, MAX_RECONCILE_WORK), MAX_RECONCILE_WORK);

  const many = Array.from({ length: MAX_RECONCILE_WORK + 50 }, (_, i) => `SECRET_${i}`);
  const deleted: string[] = [];
  const backend = {
    async listSecrets() { return many; },
    async deleteSecret(_target: { repoName: string }, name: string) { deleted.push(name); },
    async getOrphan() { return { runnerRepo: "ci-x", nameDigest: "d", firstOrphanedAt: 0 }; },
    async recordOrphan() {},
    async clearOrphan() {},
  };
  const result = await reconcileRunnerSecrets(backend, { org: "acme", installationId: 1, repoName: "ci-x" }, [], { now: 8 * 86400000, maxWork: 100_000, maxDeletes: 100_000 });
  assert.equal(result.inspected, MAX_RECONCILE_WORK);
  assert.equal(result.deleted, MAX_RECONCILE_WORK);
  assert.equal(result.truncated, true);
  assert.equal(result.remaining, 50);
  assert.equal(deleted.length, MAX_RECONCILE_WORK);
});

test("folder admin sweeps obsolete secrets only after complete signed runner decisions", async () => {
  const { sweepKnownRunners } = await import("./server/ci-sweep.ts");
  process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.test";
  process.env.INTERNAL_API_SECRET = "x".repeat(32);
  const old = "ci-" + "a".repeat(24), current = "gfct-ci-" + "b".repeat(24);
  const request = {
    repoPath: "ws/repo", branch: "main", caller: { iss: "https://issuer", sub: "user_1", emails: ["me@test"] },
    workspaceId: "ws", repoId: "repo", names: [old, current],
  };
  const deleted: string[] = [];
  let listed = 0;
  const sweep = (response: Response) => sweepKnownRunners(request, async (repoName, declared, historical) => {
    assert.equal(historical, repoName === old);
    await reconcileRunnerSecrets({
      async listSecrets() { listed++; return ["KEY"]; },
      async deleteSecret(target, name) { deleted.push(target.repoName + "/" + name); },
      async getOrphan(runnerRepo, nameDigest) { return { runnerRepo, nameDigest, firstOrphanedAt: 0 }; },
      async recordOrphan() { assert.fail(); },
      async clearOrphan() {},
    }, { org: "acme", installationId: 7, repoName }, declared, { now: 8 * 86400000 });
  }, async (_url, init) => {
    assert.ok(new Headers(init?.headers).get("x-gitfacet-signature"));
    return response;
  });
  const upstream_head = "a".repeat(40);
  await assert.rejects(() => sweep(Response.json({ upstream_head, declarations: { [old]: null } })));
  await assert.rejects(() => sweep(new Response(null, { status: 503 })));
  assert.equal(listed, 0);
  assert.deepEqual(deleted, []);
  await sweep(Response.json({ upstream_head, declarations: { [old]: null, [current]: ["KEY"] } }));
  assert.equal(listed, 2);
  assert.deepEqual(deleted, [old + "/KEY"]);
});

test("partial runner answers skip hidden and absent names while sweeping the administered folder", async () => {
  const { sweepKnownRunners } = await import("./server/ci-sweep.ts");
  process.env.GITACL_GATEWAY_INTERNAL_URL = "https://gateway.test";
  process.env.INTERNAL_API_SECRET = "x".repeat(32);
  const own = "ci-" + "a".repeat(24), hidden = "ci-" + "b".repeat(24), missing = "ci-" + "c".repeat(24);
  const request = {
    repoPath: "ws/repo", branch: "main", caller: { iss: "https://issuer", sub: "user_dave", emails: ["dave@test"] },
    workspaceId: "ws", repoId: "repo", names: [hidden, own, missing],
  };
  const deleted: string[] = [];
  await sweepKnownRunners(request, async (repoName, declared, historical) => {
    assert.equal(repoName, own);
    assert.equal(historical, false);
    await reconcileRunnerSecrets({
      async listSecrets() { return ["OBSOLETE", "KEEP"]; },
      async deleteSecret(_, name) { deleted.push(name); },
      async getOrphan(runnerRepo, nameDigest) { return { runnerRepo, nameDigest, firstOrphanedAt: 0 }; },
      async recordOrphan() { assert.fail(); },
      async clearOrphan() {},
    }, { org: "acme", installationId: 7, repoName }, declared, { now: 8 * 86400000 });
  }, async () => Response.json({
    upstream_head: "a".repeat(40), declarations: { [hidden]: "skip", [own]: ["KEEP"], [missing]: "skip" },
  }));
  assert.deepEqual(deleted, ["OBSOLETE"]);
});
