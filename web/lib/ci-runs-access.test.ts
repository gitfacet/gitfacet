import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { canReadCiRun, CiRunNotFound, getCiRun, getCiRunLogs, listCiRuns } from "./ci-runs-service.ts";
import { directoryName } from "./acl.ts";
import { buildModel } from "./model.ts";
import type { CiRun } from "./ci-dispatch.ts";

async function makeModel(opts: { bobReadsApp?: boolean; bobReadsWf?: boolean } = {}) {
  const files: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n",
    ".org/identities.yaml": [
      "version: 3",
      "identities:",
      "  alice:",
      "    type: user",
      "    sub: user_alice",
      "  bob:",
      "    type: user",
      "    sub: user_bob",
    ].join("\n"),
    "app/.permissions": `version: 2\ninherit: false\ngrants:\n  alice: admin\n${opts.bobReadsApp === false ? "" : "  bob: read\n"}`,
    "ops/.permissions": `version: 2\ninherit: false\ngrants:\n  alice: admin\n${opts.bobReadsWf === false ? "" : "  bob: read\n"}`,
    "rh/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n",
  };
  return buildModel(
    Object.keys(files).map((path) => ({ path, type: "file" as const })),
    async (path) => files[path],
  );
}

const makeRun = (overrides: Partial<CiRun>): CiRun => ({
  job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX",
  workspace_id: "w",
  repo_id: "r",
  trigger_event: "push:main",
  ref: "main",
  head_sha: "a".repeat(40),
  job_name: "build",
  workflow_dir: "ops",
  workflow_digest: "f".repeat(64),
  secrets_from: "app",
  trigger_identity: "alice",
  branch_pushers: [],
  agent_identity: "agent-ci",
  runner_provider: "github_byo",
  runner_repo: "ci-0123456789abcdef01234567",
  runner_org: "customer-ci",
  runner_installation_id: 1,
  log_scope_folders: ["app"],
  status: "completed",
  conclusion: "success",
  github_run_id: 42,
  claim_deadline: new Date(600_000),
  timeout_minutes: 10,
  ci_minutes_reserved: 0,
  ci_minutes_used: 2,
  created_at: new Date(0),
  started_at: new Date(1000),
  finished_at: new Date(2000),
  ...overrides,
});

test("GET ci/runs?sha omits hidden runs, requires workflow_dir and log_scope_folders read+, and revokes logs with zero GitHub calls", async () => {
  const model = await makeModel();
  const bob = directoryName(model.org, "user_bob", [], "");
  assert.equal(bob, "bob");

  const appRun = makeRun({ job_id: "01AR3NDEKTSV4RRFFQ69G5FAV1", workflow_dir: "ops", log_scope_folders: ["app"], job_name: "app-build" });
  const rhRun = makeRun({ job_id: "01AR3NDEKTSV4RRFFQ69G5FAV2", workflow_dir: "rh", log_scope_folders: ["rh"], job_name: "payroll-secret" });

  let githubLogCalls = 0;
  const deps = {
    loadMain: async () => model,
    list: async () => [appRun, rhRun],
    get: async (id: string) => [appRun, rhRun].find((r) => r.job_id === id) ?? null,
    logs: async () => {
      githubLogCalls += 1;
      return new TextEncoder().encode("build ok");
    },
  };

  // Listing omits rh/ run completely without leaking its name or folder
  const visible = await listCiRuns(deps, bob!, appRun.head_sha);
  assert.equal(visible.length, 1);
  assert.equal(visible[0].job_id, appRun.job_id);
  const serialized = JSON.stringify(visible);
  assert.doesNotMatch(serialized, /payroll-secret|rh|runner_repo|ci-0123456789abcdef01234567|secrets_from|log_scope_folders|callback_token/);

  // Authorized caller fetches single run and logs on demand
  assert.equal((await getCiRun(deps, bob!, appRun.job_id)).job_id, appRun.job_id);
  assert.equal(new TextDecoder().decode(await getCiRunLogs(deps, bob!, appRun.job_id)), "build ok");
  assert.equal(githubLogCalls, 1);

  // Hidden run returns opaque 404 with ZERO GitHub calls
  await assert.rejects(() => getCiRun(deps, bob!, rhRun.job_id), CiRunNotFound);
  await assert.rejects(() => getCiRunLogs(deps, bob!, rhRun.job_id), CiRunNotFound);
  // An external pool's log follows the same rights, and exists once a runner took the job.
  let poolLogReads = 0;
  const logs = async () => { poolLogReads += 1; return new TextEncoder().encode("build ok"); };
  const poolLogs = (run: CiRun, change: Partial<CiRun> = {}) => getCiRunLogs({ ...deps, logs, get: async () =>
    ({ ...run, runner_provider: "pool", runner_id: "runner", github_run_id: undefined, runner_machine_id: undefined, ...change }) }, bob!, run.job_id);
  assert.equal(new TextDecoder().decode(await poolLogs(appRun)), "build ok");
  await assert.rejects(() => poolLogs(rhRun), CiRunNotFound);
  await assert.rejects(() => poolLogs(appRun, { runner_id: null }), CiRunNotFound);
  assert.equal(poolLogReads, 1);
  assert.equal(githubLogCalls, 1);

  // Post-execution source-folder revocation returns opaque 404 with ZERO GitHub calls
  const revokedSource = await makeModel({ bobReadsApp: false });
  assert.equal(canReadCiRun(revokedSource, bob!, appRun), false);
  await assert.rejects(() => getCiRunLogs({ ...deps, loadMain: async () => revokedSource }, bob!, appRun.job_id), CiRunNotFound);
  assert.equal(githubLogCalls, 1);

  // Post-execution workflow-folder revocation returns opaque 404 with ZERO GitHub calls
  const revokedWorkflow = await makeModel({ bobReadsWf: false });
  assert.equal(canReadCiRun(revokedWorkflow, bob!, appRun), false);
  await assert.rejects(() => getCiRunLogs({ ...deps, loadMain: async () => revokedWorkflow }, bob!, appRun.job_id), CiRunNotFound);
  assert.equal(githubLogCalls, 1);
});

test("migration 0013_ci_runs.sql stores zero secret names, secret values, ciphertext or log bodies", () => {
  const sql = readFileSync(new URL("../db/migrations/0013_ci_runs.sql", import.meta.url), "utf8");
  const code = sql.replace(/--[^\n]*/g, "");
  assert.match(code, /CREATE TABLE IF NOT EXISTS ci_runs/i);
  assert.match(code, /CREATE TABLE IF NOT EXISTS ci_branch_pushers/i);
  assert.match(code, /ci_runs_runner_github_run_uidx/i);
  assert.doesNotMatch(code, /\b(secret_name|secret_names|secret_value|secret_values|encrypted_value|ciphertext|plaintext|allowlist|log_body|log_text)\b/i);
});
