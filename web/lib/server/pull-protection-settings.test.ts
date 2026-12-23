import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PGlite } from "@electric-sql/pglite";
import { DEFAULT_PROTECTED_PATH_PATTERNS, pullService } from "../pulls.ts";
import { pullStore, type Evidence, type PullDb } from "../pull-store.ts";
import { syncCiCheckRun } from "./ci-check-runs.ts";
import { deleteMergeProtection, listMergeProtections, loadMergeProtection, saveMergeProtection } from "./pull-protection-settings.ts";

const workspaceId = "00000000-0000-4000-8000-000000000001";
const repoId = "00000000-0000-4000-8000-000000000002";
const noRepositoryRules = {
  requiredApprovals: 0,
  requireResolvedThreads: false,
  requiredChecks: [] as string[],
  requirePullRequestOnDefaultBranch: false,
};
async function migrate(pg: PGlite) {
  await pg.exec("CREATE TABLE workspace_repos (id uuid, workspace_id uuid, PRIMARY KEY(id,workspace_id))");
  for (const name of ["0011_pull_requests", "0016_pull_merge_protections", "0019_pr_parity_and_rulesets"])
    await pg.exec(readFileSync(new URL(`../../db/migrations/${name}.sql`, import.meta.url), "utf8"));
}

test("pull protection rows persist, default to absent, and fail closed when malformed", async (t) => {
  const pg = new PGlite();
  t.after(() => pg.close());
  await migrate(pg);
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repoId, workspaceId]);
  const seenWrites: unknown[][] = [];
  const db = {
    query: (sql: string, values: unknown[] = []) => {
      if (sql.includes("INSERT INTO pull_merge_protections")) seenWrites.push(values);
      return pg.query(sql, values);
    },
  };
  assert.equal(await loadMergeProtection(db, workspaceId, repoId), null);
  const policy = { enabled: true, protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS], requireThirdPartyApproval: true, requireGreenCi: true };
  await assert.rejects(
    saveMergeProtection(db, workspaceId, repoId, { ...policy, protectedPaths: [] }, "user-1"),
    { status: 400, message: "invalid_request" },
  );
  await saveMergeProtection(db, workspaceId, repoId, policy, "user-1");
  assert.equal(typeof seenWrites[0]?.[3], "string");
  assert.deepEqual(JSON.parse(seenWrites[0][3] as string), policy.protectedPaths);
  assert.deepEqual(await loadMergeProtection(db, workspaceId, repoId), { ...policy, ...noRepositoryRules });
  const ruleset = {
    ...policy,
    protectedPaths: [],
    requiredApprovals: 2,
    requireResolvedThreads: true,
    requiredChecks: ["build", "lint/web"],
    requirePullRequestOnDefaultBranch: true,
  };
  await saveMergeProtection(db, workspaceId, repoId, ruleset, "user-1");
  assert.deepEqual(await loadMergeProtection(db, workspaceId, repoId), ruleset);
  assert.deepEqual(await listMergeProtections(db, workspaceId), [{ repoId, policy: ruleset }]);
  await pg.query("UPDATE pull_merge_protections SET required_checks='[\"bad name\"]'::jsonb");
  await assert.rejects(loadMergeProtection(db, workspaceId, repoId), { status: 500, message: "merge_protection_invalid" });
  await saveMergeProtection(db, workspaceId, repoId, policy, "user-1");
  await pg.query("UPDATE pull_merge_protections SET protected_paths='[\"\"]'::jsonb WHERE workspace_id=$1 AND repo_id=$2", [workspaceId, repoId]);
  await assert.rejects(loadMergeProtection(db, workspaceId, repoId), { status: 500, message: "merge_protection_invalid" });
  await pg.query("UPDATE pull_merge_protections SET protected_paths='[]'::jsonb, enabled=true WHERE workspace_id=$1 AND repo_id=$2", [workspaceId, repoId]);
  await assert.rejects(loadMergeProtection(db, workspaceId, repoId), { status: 500, message: "merge_protection_invalid" });
  await deleteMergeProtection(db, workspaceId, repoId);
  assert.equal(await loadMergeProtection(db, workspaceId, repoId), null);
});

test("saved protection blocks an unapproved or untested merge and accepts compatible attested CI", async (t) => {
  const pg = new PGlite();
  t.after(() => pg.close());
  await migrate(pg);
  await pg.query("INSERT INTO workspace_repos VALUES ($1,$2)", [repoId, workspaceId]);
  const db = {
    async query(sql: string, values: unknown[] = []) {
      const result = await pg.query(sql, values);
      return { rows: result.rows, rowCount: result.rows.length || result.affectedRows };
    },
    async withTransaction(fn: (tx: PullDb) => Promise<unknown>) {
      await pg.exec("BEGIN");
      try {
        const out = await fn(db as PullDb);
        await pg.exec("COMMIT");
        return out;
      } catch (error) {
        await pg.exec("ROLLBACK");
        throw error;
      }
    },
  } as PullDb;
  const store = pullStore(db, workspaceId, repoId);
  const actor = { iss: "issuer", sub: "alice", emails: [] };
  const evidence: Evidence = { base: "0".repeat(39) + "1", head: "0".repeat(39) + "2", target: "0".repeat(39) + "3", images: { ["0".repeat(39) + "1"]: [".github/workflows/ci.yml"] } };
  const snapshot = { evidence, patch: [{ path: ".github/workflows/ci.yml", diff: "+protected" }], writable: true };
  await store.create(actor, { source: "topic", target: "main", title: "Protect policy", description: "" }, snapshot);
  await saveMergeProtection(db, workspaceId, repoId, { enabled: true, protectedPaths: [...DEFAULT_PROTECTED_PATH_PATTERNS], requireThirdPartyApproval: true, requireGreenCi: true }, actor.sub);
  const compare = async (items: unknown[]) => items.map((item) => {
    const value = item as { publish?: string; strategy?: string };
    if (value.publish) return { outcome: "merged" };
    if (value.strategy) return { intended: "0".repeat(40) };
    return { evidence, patch: [], writable: true, merged: false };
  });
  const service = pullService(store, actor, "main", compare, undefined, async () => loadMergeProtection(db, workspaceId, repoId));
  let [pull] = await store.candidates();
  const merge = () => service(1, { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() });
  await assert.rejects(merge(), { status: 409, message: "protected_path_approval_required" });
  await store.feedback(pull, "bob", { body: "Approved", opinion: "approve" });
  [pull] = await store.candidates();
  await assert.rejects(merge(), { status: 409, message: "protected_path_ci_required" });
  await syncCiCheckRun(db, {
    workspace_id: workspaceId,
    repo_id: repoId,
    pr_number: 1,
    job_id: "job-compatible",
    job_name: "Protected paths",
    head_sha: evidence.head,
    workflow_dir: ".github/workflows",
    secrets_from: null,
    log_scope_folders: [],
    status: "completed",
    conclusion: "success",
  });
  assert.equal((await pg.query("SELECT enabled, protected_paths FROM pull_merge_protections WHERE workspace_id=$1 AND repo_id=$2", [workspaceId, repoId])).rows.length, 1);
  assert.deepEqual(await service(1, { action: "merge", revision: pull.revision, strategy: "merge", operation: randomUUID() }), { state: "merged" });
});
