import assert from "node:assert/strict";
import { createHash, createHmac, randomUUID } from "node:crypto";
import { registerHooks } from "node:module";
import { after, before, beforeEach, test } from "node:test";
import { parseCiWorkflow, workflowDigest } from "./ci-workflow.ts";

const secret = "s".repeat(32);
const workspace = { id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", orgId: "org", slug: "acme" };
const repo = { id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", workspaceId: workspace.id, enabled: true, githubRepo: "org/repo", defaultBranch: "main" };
const runner = "ci-" + "c".repeat(24);
const pushed = "a".repeat(40);
const policyHead = "b".repeat(40);
const calls: string[] = [];
const runs: Record<string, unknown>[] = [];

// Keep the real route, signature, policy client, dispatch, sweep and lifecycle
// code. Only replace the Next environment, database and provider adapters.
export const issuerUrl = () => "https://id.test";
export const requireEnv = () => secret;
export const store = {
  getWorkspaceBySlug: async () => workspace,
  getWorkspaceByOrg: async () => workspace,
  getRepo: async () => repo,
};
export const getPool = () => ({ query });
export const withTransaction = (fn: (tx: ReturnType<typeof getPool>) => Promise<unknown>) => fn(getPool());
export async function query(sql: string, values: unknown[] = []) {
  if (sql.startsWith("INSERT INTO web_rate_limits")) return { rows: [{ fresh: true }] };
  if (sql.startsWith("DELETE FROM ci_run_logs")) calls.push("purge");
  else if (sql.startsWith("SELECT email")) {
    calls.push("email");
    assert.deepEqual(values, ["user_admin"]);
    return { rows: [{ email: "admin@example.test" }] };
  } else if (sql.includes("FROM workspace_repos")) {
    return { rows: [{ id: repo.id, workspace_id: workspace.id, org_id: workspace.orgId, slug: workspace.slug, ci_monthly_minutes_limit: 100 }] };
  } else if (sql.includes("FROM ci_runner_repos")) {
    assert.deepEqual(values, [repo.id, "org", "7", 3]);
    return { rows: [{ runner_repo: runner }] };
  } else if (sql.includes("FROM ci_runner_orphans")) {
    return { rows: [] };
  } else if (sql.includes("FROM ci_branch_pushers")) {
    return { rows: [{ commit_sha: pushed, pusher_identity: "admin" }] };
  } else if (sql.startsWith("INSERT INTO ci_runs(")) {
    const columns = sql.slice(sql.indexOf("(") + 1, sql.indexOf(")")).split(",");
    runs.push(Object.fromEntries(columns.map((name, i) => [name.trim(), values[i]])));
  } else if (!sql.includes("pg_advisory_xact_lock") && !sql.includes("SUM(ci_minutes_used)") && !sql.includes("FROM pull_revisions")) {
    assert.fail("Unexpected query: " + sql);
  }
  return { rows: [] };
}
export const expireTimedOutCiRuns = async () => {};
export const runnerTarget = async () => ({ provider: "github_byo", org: "org", repoName: runner, installationId: 7 });
export const runnerErrorResponse = (error: unknown) => { throw error; };
export const declaredSecrets = () => [];
export const recordCiRunnerRepo = async () => {};
export function runnerBackend() {
  calls.push("provider");
  return {
    list: async () => ["KEEP"],
    provision: async () => {},
    dispatch: async () => { calls.push("dispatch"); },
    remove: async () => assert.fail("Unexpected provider deletion"),
  };
}

const adapters = new Set(["server-only", "./store", "@/lib/server/store", "@/lib/server/auth", "@/lib/server/db",
  "@/lib/server/env", "@/lib/server/ci-db", "@/lib/server/ci-runners", "@/lib/server/ci-secrets"]);
const env = { INTERNAL_API_SECRET: secret, INTERNAL_API_SIGNING_REQUIRED: "true", GITACL_GATEWAY_INTERNAL_URL: "https://gateway.test" };
const previous = { ...process.env };
let hooks: ReturnType<typeof registerHooks>;
before(() => {
  Object.assign(process.env, env);
  hooks = registerHooks({
    resolve(specifier, context, next) {
      if (adapters.has(specifier)) return { shortCircuit: true, url: import.meta.url };
      if (specifier.startsWith("@/lib/")) return next(new URL("../" + specifier.slice(2) + ".ts", import.meta.url).href, context);
      if (specifier.startsWith(".") && !specifier.endsWith(".ts") && context.parentURL?.includes("/lib/server/")) {
        return next(specifier + ".ts", context);
      }
      return next(specifier, context);
    },
  });
});
after(() => {
  hooks.deregister();
  for (const key of Object.keys(env)) {
    if (previous[key] === undefined) delete process.env[key];
    else process.env[key] = previous[key];
  }
});
beforeEach(() => { calls.length = 0; runs.length = 0; });

function signedRequest(route: string, payload: unknown) {
  const path = "/api/internal/ci/" + route;
  const body = JSON.stringify(payload);
  const timestamp = String(Math.floor(Date.now() / 1000));
  const nonce = randomUUID();
  const canonical = ["POST", path, timestamp, nonce, createHash("sha256").update(body).digest("hex")].join("\n");
  return new Request("https://web.test" + path, { method: "POST", body, headers: {
    authorization: "Bearer " + secret, "content-type": "application/json",
    "x-gitfacet-timestamp": timestamp, "x-gitfacet-nonce": nonce,
    "x-gitfacet-signature": "sha256=" + createHmac("sha256", secret).update(canonical).digest("hex"),
  } });
}

const scheduled = { workspace: workspace.slug, repoId: repo.id };
test("scheduled reconciliation without sub purges logs without gateway or provider access", async t => {
  const { POST } = await import("../app/api/internal/ci/reconcile/route.ts");
  t.mock.method(globalThis, "fetch", async () => assert.fail("unexpected gateway call"));
  const response = await POST(signedRequest("reconcile", scheduled));
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.deepEqual(await response.json(), { swept: false, inspected: 0, recorded: 0, deleted: 0, cleared: 0 });
  assert.deepEqual(calls, ["purge"]);
});

test("scheduled reconciliation with sub sweeps as that caller and returns counts", async t => {
  const { POST } = await import("../app/api/internal/ci/reconcile/route.ts");
  t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
    calls.push("gateway");
    assert.equal(url, "https://gateway.test/internal/facet/policy");
    const request = JSON.parse(String(init.body));
    assert.deepEqual(request.caller, { sub: "user_admin", iss: issuerUrl(), emails: ["admin@example.test"] });
    assert.deepEqual(request.runner_query.names, [runner]);
    return Response.json({ upstream_head: policyHead, declarations: { [runner]: ["KEEP"] } });
  });
  const response = await POST(signedRequest("reconcile", { ...scheduled, sub: "user_admin", maxWork: 3 }));
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), { swept: true, inspected: 1, recorded: 0, deleted: 0, cleared: 0 });
  assert.deepEqual(calls, ["purge", "email", "gateway", "provider"]);
});

test("scheduled reconciliation still rejects invalid signatures and empty subjects", async () => {
  const { POST } = await import("../app/api/internal/ci/reconcile/route.ts");
  const invalid = signedRequest("reconcile", scheduled);
  invalid.headers.delete("x-gitfacet-signature");
  assert.equal((await POST(invalid)).status, 401);
  assert.equal((await POST(signedRequest("reconcile", { ...scheduled, sub: "" }))).status, 400);
  assert.deepEqual(calls, []);
});

for (const event of ["push:branch", "pull_request", "push:main"]) {
  test(event + " keeps the pushed SHA while using the newer main policy grant", async t => {
    const { POST } = await import("../app/api/internal/ci/dispatch/route.ts");
    const path = ".gitfacet/ci.yaml";
    const text = `version: 1\njobs:\n  build:\n    on: ${event}\n    as: agent-current\n    run: [echo current]\n`;
    const digest = workflowDigest(parseCiWorkflow(path, text).jobs.build);
    t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) => {
      calls.push("gateway");
      assert.equal(url, "https://gateway.test/internal/facet/policy");
      const request = JSON.parse(String(init.body));
      assert.equal(request.branch, "main");
      assert.deepEqual(request.ci_pushers, event === "push:branch" ? ["admin"] : []);
      return Response.json({
        status: "ok", default_branch: "main", upstream_head: policyHead,
        entries: [{ path, type: "file" }], policy_files: { [path]: text },
        ci_jobs: { [path]: { build: { trigger: "admin", agent: "agent-current", machine_id: "mch_current", digest, scope: [""], pushers: request.ci_pushers } } },
      });
    });
    const response = await POST(signedRequest("dispatch", {
      workspace: workspace.id, repo: repo.githubRepo, sub: "user_admin", iss: issuerUrl(),
      request: {
        trigger_event: event, ref: event === "push:main" ? "main" : "topic", head_sha: pushed, trigger_identity: "admin",
        ...(event === "push:branch" ? { unmerged_commits: [pushed] } : {}),
        ...(event === "pull_request" ? { pr_number: 4, explicitApproval: true, explicit_head_sha: pushed } : {}),
      },
    }));
    assert.equal(response.status, 200);
    assert.deepEqual(calls, ["email", "gateway", "provider", "dispatch"]);
    assert.equal(runs.length, 1);
    assert.equal(runs[0].head_sha, pushed);
    assert.equal(runs[0].workflow_digest, digest);
    assert.equal(runs[0].agent_identity, "agent-current");
    assert.equal(runs[0].status, "queued");
  });
}
