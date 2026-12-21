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
