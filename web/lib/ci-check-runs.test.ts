import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { pullStore, type Evidence, type PullDb } from "./pull-store.ts";
import { pullService } from "./pulls.ts";
import { ciEvidence, syncCiCheckRun } from "./server/ci-check-runs.ts";

const oid = (i: number) => i.toString(16).padStart(40, "0");
const evidence: Evidence = { base: oid(1), head: oid(2), target: oid(3), images: { [oid(1)]: ["app/source"], [oid(3)]: ["app/test"] } };
const run = {
  workspace_id: randomUUID(), repo_id: randomUUID(), pr_number: 1, job_id: "job", job_name: "deploy",
  head_sha: evidence.head, workflow_dir: "app", log_scope_folders: ["", "app", "private"], status: "queued" as const,
};

test("CI evidence preserves every frontier, includes root and fails closed at manifest limits", () => {
  const inputs = ciEvidence(run, evidence)!;
  for (const [at, paths] of Object.entries(evidence.images)) {
    assert.deepEqual(inputs.images[at], [...paths, ".permissions", "app/.permissions", "app/.gitfacet/ci.yaml", "private/.permissions"].sort());
  }
  assert.equal(ciEvidence(run, { ...evidence, head: oid(9) }), null);
  const images = (n: number, m: number) => Object.fromEntries(Array.from({ length: n }, (_, i) =>
    [oid(i), Array.from({ length: m }, (_, j) => `app/${j}`)]));
  for (const value of [{}, images(129, 1), images(1, 512), images(8, 510), images(128, 30)]) {
    const current = { ...run, workflow_dir: "x".repeat(2000) };
    assert.equal(ciEvidence(current, { ...evidence, images: value }), null);
  }
});

test("stored GitFacet CI checks follow the matching PR revision and require all scope images", async (t) => {
  const pg = new PGlite();
  t.after(() => pg.close());
  await pg.exec("CREATE TABLE workspace_repos (id uuid, workspace_id uuid, PRIMARY KEY(id,workspace_id))");
  for (const migration of ["0011_pull_requests", "0016_pull_merge_protections", "0019_pr_parity_and_rulesets"]) await pg.exec(readFileSync(new URL("../db/migrations/" + migration + ".sql", import.meta.url), "utf8"));
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [run.repo_id, run.workspace_id]);
  const db = {
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
    async withTransaction(fn: (tx: PullDb) => Promise<unknown>) {
      await pg.exec("BEGIN");
      const result = await fn(db);
      await pg.exec("COMMIT");
      return result;
    },
  } as PullDb;
  const store = pullStore(db, run.workspace_id, run.repo_id);
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const snapshot = { evidence, patch: [{ path: "app/source", diff: "" }], writable: true };
  await store.create(actor, { source: "topic", target: "main", title: "Test", description: "" }, snapshot);
  const [first] = await store.candidates();
  const current = await store.advance(first, snapshot);
  const service = (sub: string) => pullService(store, { ...actor, sub }, "main", async items =>
    items.map((item) => {
      const { history, frozen } = item as { history: Evidence[]; frozen: boolean };
      if (sub === "bob" && history.some(e => Object.values(e.images).flat().includes("private/.permissions"))) return null;
      return frozen ? { merged: false } : { ...snapshot, patch: [] };
    }));
  for (const outcome of ["success", "failure"]) {
    await pg.exec("DELETE FROM check_runs");
    for (const status of ["queued", "running", "completed"] as const) {
      const conclusion = status === "completed" ? outcome : undefined;
      await syncCiCheckRun(db, { ...run, status, conclusion });
      const { rows } = await pg.query("SELECT producer, revision FROM check_runs");
      assert.deepEqual(rows, [{ producer: "gitfacet-ci", revision: current }]);
      for (const action of ["checks", "view"]) {
        for (const sub of ["alice", "bob"]) {
          const result = await service(sub)(1, { action });
          const checks = action === "view" ? result.checks : result;
          assert.deepEqual(checks.map(({ name, state, conclusion }) => ({ name, state, conclusion })),
            sub === "alice" ? [{ name: "deploy", state: status, conclusion: conclusion ?? null }] : []);
        }
      }
    }
  }
  await pg.exec("DELETE FROM check_runs");
  await syncCiCheckRun(db, { ...run, status: "skipped", conclusion: null });
  const [skipped] = (await pg.query("SELECT state, conclusion, inputs FROM check_runs")).rows as { state: string; conclusion: string; inputs: Evidence }[];
  assert.deepEqual({ state: skipped.state, conclusion: skipped.conclusion }, { state: "completed", conclusion: "skipped" });
  assert.ok(skipped.inputs.images[oid(1)].includes("app/.gitfacet/ci.yaml"));
  const [p] = await store.candidates();
  const next = await store.advance(p, { ...snapshot, evidence: { ...evidence, head: oid(4) } });
  await syncCiCheckRun(db, { ...run, job_id: "late", status: "completed", conclusion: "success" });
  await syncCiCheckRun(db, { ...run, job_id: "unknown", head_sha: oid(99) });
  assert.equal((await pg.query("SELECT * FROM check_runs WHERE revision=$1 OR run_key='unknown'", [next])).rows.length, 0);
  assert.equal((await pg.query("SELECT * FROM check_runs WHERE run_key='late'")).rows.length, 1);
  assert.deepEqual(await service("alice")(1, { action: "checks" }), []);
});
