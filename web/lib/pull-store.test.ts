import test from "node:test";
import assert from "node:assert/strict";
import pg from "pg";
import { readFile } from "node:fs/promises";
import { claimInternalNonce } from "./internal-api.ts";
import { pullService } from "./pulls.ts";
import { pullStore } from "./pull-store.ts";

test(
  "repository allocation, foreign keys, revision races and recovery",
  { skip: !process.env.PULL_TEST_DATABASE },
  async (t) => {
    const pool = new pg.Pool({ connectionString: process.env.PULL_TEST_DATABASE });
    const schema = "pr_" + crypto.randomUUID().replaceAll("-", "");
    await pool.query("CREATE SCHEMA " + schema);
    const local = new pg.Pool({
      connectionString: process.env.PULL_TEST_DATABASE,
      options: "-c search_path=" + schema,
    });
    t.after(async () => {
      await local.end();
      await pool.query("DROP SCHEMA " + schema + " CASCADE");
      await pool.end();
    });
    const workspace = crypto.randomUUID(),
      a = crypto.randomUUID(),
      b = crypto.randomUUID();
    await local.query("CREATE TABLE workspace_repos(id uuid,workspace_id uuid,primary key(id,workspace_id))");
    await local.query("INSERT INTO workspace_repos VALUES ($1,$3),($2,$3)", [a, b, workspace]);
    await local.query(await readFile(new URL("../db/migrations/0010_web_rate_limits.sql", import.meta.url), "utf8"));
    for (const name of ["0011_pull_requests", "0016_pull_merge_protections", "0019_pr_parity_and_rulesets"])
      await local.query(await readFile(new URL(`../db/migrations/${name}.sql`, import.meta.url), "utf8"));
    const db = {
      query: local.query.bind(local),
      withTransaction: async (fn) => {
        const c = await local.connect();
        try {
          await c.query("BEGIN");
          const r = await fn(c);
          await c.query("COMMIT");
          return r;
        } catch (e) {
          await c.query("ROLLBACK");
          throw e;
        } finally {
          c.release();
        }
      },
    };
    const one = pullStore(db, workspace, a),
      two = pullStore(db, workspace, b);
    const actor = { sub: "alice", iss: "issuer" },
      data = { source: "topic", target: "main", title: "test", description: "", opener: "bob" };
    const snap = {
      evidence: { base: "a", head: "b", target: "c", images: { a: ["docs/a"] } },
      patch: [],
      writable: true,
    };
    await t.test("replicas atomically claim each endpoint nonce once", async () => {
      const headers = {
        "x-gitfacet-timestamp": String(Math.floor(Date.now() / 1000)),
        "x-gitfacet-nonce": crypto.randomUUID(),
      };
      const claim = (path: string) =>
        claimInternalNonce(db, "fixture", new Request("https://web.test" + path, { method: "POST", headers }));
      const path = "/api/internal/pulls";
      assert.equal(await claim(path), true);
      assert.equal(await claim(path), false);
      const concurrent = await Promise.all(Array.from({ length: 6 }, () => claim("/api/internal/check-runs/" + a)));
      assert.equal(concurrent.filter(Boolean).length, 1);
      const { rows } = await local.query("SELECT hits FROM web_rate_limits");
      assert.deepEqual(rows, [{ hits: 2 }, { hits: 2 }]);
      await local.query("UPDATE web_rate_limits SET expires_at = now()");
      assert.equal(await claim(path), true);
    });
    await t.test("concurrent first creations respect the repository cap without consuming numbers", async () => {
      const repo = crypto.randomUUID();
      await local.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repo, workspace]);
      const capped = pullStore(db, workspace, repo, { maxPulls: 1 });
      const limit = { status: 409, message: "limit_exceeded" };
      const disabled = pullStore(db, workspace, repo, { maxPulls: 0 });
      await assert.rejects(disabled.create(actor, data, snap), limit);
      const results = await Promise.allSettled(Array.from({ length: 6 }, () => capped.create(actor, data, snap)));
      assert.equal(results.filter((r) => r.status === "fulfilled").length, 1);
      for (const result of results) {
        if (result.status === "rejected") {
          assert.equal(result.reason.status, limit.status);
          assert.equal(result.reason.message, limit.message);
        }
      }
      await assert.rejects(capped.create(actor, data, snap), limit);
      const { rows } = await local.query("SELECT last_number FROM pull_counters WHERE repo_id=$1", [repo]);
      assert.deepEqual(rows, [{ last_number: 1 }]);
      assert.equal((await capped.candidates()).length, 1);
    });
    await t.test("the repository cap counts active pulls and releases closed or merged history", async () => {
      const repo = crypto.randomUUID();
      await local.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repo, workspace]);
      const capped = pullStore(db, workspace, repo, { maxPulls: 2, maxClosedPulls: 2 });
      const limit = { status: 409, message: "limit_exceeded" };
      const create = (source: string) => capped.create(actor, { ...data, source }, snap);

      const first = await create("active-1");
      const second = await create("active-2");
      await assert.rejects(create("blocked-1"), limit);

      await capped.close({ ...(await capped.candidates()).find((p) => p.number === first.number)! });
      const third = await create("after-close");
      assert.equal(third.number, 3);

      const secondPull = (await capped.candidates()).find((p) => p.number === second.number)!;
      await capped.claim(secondPull, actor.sub, crypto.randomUUID(), "merge", "merged-tip");
      assert.equal((await capped.candidates()).find((p) => p.number === second.number)?.state, "pending");
      await assert.rejects(create("blocked-pending"), limit);

      await capped.finish(secondPull, "merged-tip", "merged");
      const fourth = await create("after-merge");
      assert.equal(fourth.number, 4);

      const thirdPull = (await capped.candidates()).find((p) => p.number === third.number)!;
      await capped.claim(thirdPull, actor.sub, crypto.randomUUID(), "merge", "refused-tip");
      assert.equal((await capped.candidates()).find((p) => p.number === third.number)?.state, "pending");
      await assert.rejects(create("blocked-pending-refusal"), limit);

      await capped.finish(thirdPull, "refused-tip", "refused");
      assert.equal((await capped.candidates()).find((p) => p.number === third.number)?.state, "open");
      await assert.rejects(create("blocked-open-after-refusal"), limit);

      await capped.close(thirdPull);
      const fifth = await create("after-close-again");
      assert.equal(fifth.number, 5);
      const { rows } = await local.query(
        "SELECT count(*)::int AS n, count(*) FILTER (WHERE state IN ('open','pending'))::int AS active, array_agg(number ORDER BY number) AS numbers FROM pull_requests WHERE workspace_id=$1 AND repo_id=$2",
        [workspace, repo],
      );
      assert.deepEqual(rows, [{ n: 4, active: 2, numbers: [2, 3, 4, 5] }]);
      const { rows: counterRows } = await local.query("SELECT last_number FROM pull_counters WHERE repo_id=$1", [repo]);
      assert.deepEqual(counterRows, [{ last_number: 5 }]);
    });
    await t.test("a revision cap hides only the PR that cannot advance", async () => {
      const repo = crypto.randomUUID();
      await local.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repo, workspace]);
      const capped = pullStore(db, workspace, repo, { maxRevisions: 2 });
      const other = await capped.create(actor, data, snap);
      const full = await capped.create(actor, { ...data, source: "full" }, snap);
      const [p] = await capped.candidates();
      const revision = await capped.advance(p, snap);
      assert.ok(revision);
      const changed = { ...snap, patch: [{ path: "docs/a", diff: "+new" }] };
      const run = pullService(capped, { ...actor, emails: [] }, "main", async (items) => items.map(() => changed));
      const page = await run(undefined, { action: "list" });
      assert.equal(page.total, 1);
      assert.equal(page.items[0].number, other.number);
      assert.notEqual(page.items[0].revision, other.revision);
      const [hidden, visible] = await capped.candidates();
      assert.equal(hidden.number, full.number);
      assert.equal(hidden.revision, revision);
      assert.equal(hidden.history.length, 2);
      assert.equal(visible.history.length, 2);
    });
    await assert.rejects(one.create(actor, { ...data, title: "" }, snap));
    const created = await Promise.all(Array.from({ length: 6 }, () => one.create(actor, data, snap)));
    assert.deepEqual(created.map((r) => r.number).sort(), [1, 2, 3, 4, 5, 6]);
    assert.equal((await two.create(actor, data, snap)).number, 1);
    const [p, q] = await one.candidates();
    assert.equal(p.opener, "alice");
    await assert.rejects(
      two.record(p, { producer: "ci", key: "job", inputs: snap.evidence, name: "check", state: "queued" }),
    );
    await one.advance(q, snap);
    await assert.rejects(one.feedback(q, "alice", { body: "late" }));
    await one.feedback(p, "alice", { body: "test" });
    assert.equal((await one.detail(p)).feedback.length, 1);
    const claim = () => one.claim(p, "alice", crypto.randomUUID(), "merge", "tip");
    const results = await Promise.allSettled([claim(), one.close(p), claim()]);
    assert.equal(results.filter((r) => r.status === "fulfilled").length, 1);
    if ((await one.candidates())[0].state === "pending") await one.finish(p, "tip", "merged");
    await assert.rejects(one.feedback(p, "alice", { body: "closed" }));
    const run = {
      producer: "ci",
      key: "job",
      inputs: snap.evidence,
      name: "check",
      state: "completed",
      conclusion: "success",
    };
    await one.record(p, run);
    await one.record(p, run);
    await assert.rejects(one.record(p, { ...run, conclusion: "failure" }));
    assert.equal((await one.runs(p)).length, 1);
    await t.test("authorized pagination excludes hidden text and stale revisions", async () => {
      await Promise.all(Array.from({ length: 31 }, () => one.create(actor, data, snap)));
      const candidates = await one.candidates();
      const page = await one.list(candidates.slice(0, 31), { q: "test" });
      assert.equal(page.total, 31);
      assert.equal(page.items.length, 30);
      const older = await one.list(candidates.slice(0, 31), { q: "test", before: page.before });
      assert.equal(older.items.length, 1);
      assert.equal(older.before, null);
      assert.equal(older.items[0].number, candidates[30].number);
      assert.equal((await one.list([q], { q: "test" })).total, 0);
      assert.equal((await one.list([], { q: "test" })).total, 0);
    });
    await t.test("a lost response blocks retries until reconciliation, including after a restart", async () => {
      const [row] = await two.candidates();
      let writes = 0,
        confirmed = false;
      const service = () =>
        pullService(two, { ...actor, emails: [] }, "main", async (items) =>
          items.map((item) => {
            if (item.publish) {
              writes++;
              throw new Error("connection lost");
            }
            if (item.strategy) return { intended: "tip" };
            if (item.frozen) return { merged: confirmed };
            return snap;
          }),
        );
      const merge = { action: "merge", revision: row.revision, strategy: "merge", operation: crypto.randomUUID() };
      await assert.rejects(service()(1, merge), /merge_outcome_unknown/);
      await assert.rejects(service()(1, merge), /revision_conflict/);
      assert.equal((await service()(1, { action: "view" })).state, "pending");
      confirmed = true;
      assert.equal((await service()(1, { action: "view" })).state, "merged");
      await assert.rejects(service()(1, { ...merge, operation: crypto.randomUUID() }), /revision_conflict/);
      assert.equal(writes, 1);
    });
    await local.query("DELETE FROM workspace_repos WHERE id=$1", [a]);
    assert.equal((await one.candidates()).length, 0);
    assert.equal((await two.candidates()).length, 1);
  },
);

test("pullStore enforces active-only cap and prunes closed history FIFO", async () => {
  const rows: { number: number; state: "open" | "pending" | "closed" | "merged"; revision: string }[] = [];
  let lastNumber = 0;
  const query = async (sql: string, params: unknown[] = []) => {
    const normalized = sql.replace(/\s+/g, " ").trim();
    if (normalized.startsWith("SELECT last_number FROM pull_counters")) {
      return { rows: lastNumber ? [{ last_number: lastNumber }] : [], rowCount: lastNumber ? 1 : 0 };
    }
    if (normalized.startsWith("SELECT 1 FROM workspace_repos")) return { rows: [{ "?column?": 1 }], rowCount: 1 };
    if (normalized.includes("SELECT count(*)::int AS n FROM pull_requests") && normalized.includes("state IN ('open', 'pending')")) {
      const n = rows.filter((r) => r.state === "open" || r.state === "pending").length;
      return { rows: [{ n }], rowCount: 1 };
    }
    if (normalized.startsWith("WITH allocated AS")) {
      lastNumber += 1;
      const revision = crypto.randomUUID();
      rows.push({ number: lastNumber, state: "open", revision });
      return { rows: [{ number: lastNumber, revision }], rowCount: 1 };
    }
    if (normalized.startsWith("INSERT INTO pull_revisions")) return { rows: [], rowCount: 1 };
    if (normalized.startsWith("SELECT 1 FROM pull_requests WHERE") && normalized.includes("state='open' FOR UPDATE")) {
      const ok = rows.some((r) => r.number === params[2] && r.revision === params[3] && r.state === "open");
      return { rows: ok ? [{ "?column?": 1 }] : [], rowCount: ok ? 1 : 0 };
    }
    if (normalized.startsWith("UPDATE pull_requests SET state='closed'")) {
      const row = rows.find((r) => r.number === params[2]);
      if (row) row.state = "closed";
      return { rows: row ? [{ state: "closed" }] : [], rowCount: row ? 1 : 0 };
    }
    if (normalized.startsWith("UPDATE pull_attempts SET outcome=$6")) return { rows: [], rowCount: 1 };
    if (normalized.startsWith("UPDATE pull_requests SET state=$4")) {
      const row = rows.find((r) => r.number === params[2] && r.state === "pending");
      if (row) row.state = params[3] as "merged" | "open";
      return { rows: [], rowCount: row ? 1 : 0 };
    }
    if (normalized.startsWith("DELETE FROM pull_requests") && normalized.includes("OFFSET $3 LIMIT $5")) {
      const offset = Number(params[2]);
      const keep = params[3] as number | null;
      const limit = Number(params[4]);
      assert.ok(limit > 0 && limit <= 64);
      const closed = rows
        .filter((r) => (r.state === "closed" || r.state === "merged") && (keep === null || r.number !== keep))
        .sort((a, b) => b.number - a.number);
      const doomed = new Set(closed.slice(offset, offset + limit).map((r) => r.number));
      for (let i = rows.length - 1; i >= 0; i--) if (doomed.has(rows[i].number)) rows.splice(i, 1);
      return { rows: [], rowCount: doomed.size };
    }
    throw new Error(`unexpected SQL: ${normalized}`);
  };
  const db = { query: query as never, withTransaction: async <T>(fn: (tx: never) => Promise<T>) => fn({ query } as never) };
  const store = pullStore(db, "ws", "repo", { maxPulls: 2, maxClosedPulls: 2 });
  const actor = { sub: "alice", iss: "iss" };
  const data = { source: "feat", target: "main", title: "PR", description: "" };
  const snap = { evidence: { base: "a", head: "b", target: "c", images: { a: ["f"] } }, patch: [], writable: true };

  const p1 = await store.create(actor, data, snap);
  const p2 = await store.create(actor, data, snap);
  await assert.rejects(store.create(actor, data, snap), { status: 409, message: "limit_exceeded" });

  // Keep PR #1 open while higher-numbered PRs #2 and #3 close/merge.
  await store.close({ number: p2.number, revision: p2.revision } as never);
  const p3 = await store.create(actor, data, snap);
  assert.equal(p3.number, 3);

  rows.find((r) => r.number === p3.number)!.state = "pending";
  await assert.rejects(store.create(actor, data, snap), { status: 409, message: "limit_exceeded" });
  await store.finish({ number: p3.number, revision: p3.revision } as never, "tip", "merged");
  const p4 = await store.create(actor, data, snap);
  assert.equal(p4.number, 4);

  // Merging long-lived PR #1 must keep PR #1 visible instead of pruning it immediately.
  rows.find((r) => r.number === p1.number)!.state = "pending";
  await store.finish({ number: p1.number, revision: p1.revision } as never, "tip", "merged");
  assert.deepEqual(
    rows.map((r) => `${r.number}:${r.state}`),
    ["1:merged", "3:merged", "4:open"],
  );

  // Closing PR #4 keeps PR #4 intact and retains at most 2 closed/merged rows.
  await store.close({ number: p4.number, revision: p4.revision } as never);
  assert.deepEqual(
    rows.map((r) => `${r.number}:${r.state}`),
    ["3:merged", "4:closed"],
  );

  const p5 = await store.create(actor, data, snap);
  assert.equal(p5.number, 5);
  assert.equal(lastNumber, 5);
  assert.deepEqual(
    rows.map((r) => `${r.number}:${r.state}`),
    ["3:merged", "4:closed", "5:open"],
  );
});
