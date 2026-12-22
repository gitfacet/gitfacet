import { fixtureDispatch } from "./testing/ci-grant.ts";
import test from "node:test";
import assert from "node:assert/strict";
import { authorizeDispatch, serializeCiRun } from "./ci-dispatch.ts";
import { buildModel } from "./model.ts";
import { workflowDigest, type CiJob } from "./ci-workflow.ts";

const authorizeFixture = (input: Parameters<typeof fixtureDispatch>[0]) => authorizeDispatch(fixtureDispatch(input));

async function fixtureModel() {
  const files: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n  bob: write\n  agent-ci: read\n  agent-prod: read\n  agent-broad: read\n",
    ".org/identities.yaml": [
      "version: 3",
      "identities:",
      "  alice:",
      "    type: user",
      "    sub: user_alice",
      "  bob:",
      "    type: user",
      "    sub: user_bob",
      "  agent-ci:",
      "    type: service",
      "    sub: mch_ci",
      "  agent-prod:",
      "    type: service",
      "    sub: mch_prod",
      "  agent-broad:",
      "    type: service",
      "    sub: mch_broad",
    ].join("\n"),
    "app/.permissions": "version: 2\ninherit: true\ngrants:\n  bob: write\n",
    "app/prod/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-prod: read\nsecrets:\n  ci: [STRIPE_LIVE_KEY]\n",
    "finance/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-broad: read\n",
  };
  return buildModel(
    Object.keys(files).map((path) => ({ path, type: "file" as const })),
    async (path) => files[path],
  );
}

const runner = { provider: "github_byo" as const, repoName: "ci-0123456789abcdef01234567", org: "customer-ci", installationId: 7 };
const sha1 = "a".repeat(40);
const sha2 = "b".repeat(40);

test("writer without secrets_from read+ cannot trigger secret job on branch, PR or main", async () => {
  const model = await fixtureModel();
  const prodJob: CiJob = {
    id: "deploy-prod",
    on: ["push:main", "push:branch", "pull_request"],
    paths: ["app/**"],
    as: "agent-prod",
    secrets_from: "app/prod",
    run: ["./scripts/deploy.sh"],
    timeout_minutes: 15,
  };

  for (const triggerEvent of ["push:main", "push:branch", "pull_request"] as const) {
    const res = authorizeFixture({
      model,
      job: prodJob,
      workflowDir: "app",
      workspaceId: "w",
      repoId: "r",
      ref: triggerEvent === "push:main" ? "main" : "feat/x",
      upstreamHead: sha1,
      triggerEvent,
      triggerIdentity: "bob",
      unmergedCommits: triggerEvent === "push:main" ? [] : [sha1],
      branchPushers: triggerEvent === "push:main" ? [] : [{ commit_sha: sha1, pusher_identity: "bob" }],
      runner,
      pr_number: triggerEvent === "pull_request" ? 42 : undefined,
    });
    assert.equal(res.dispatched, false);
    assert.equal(res.run.status, "skipped");
    assert.equal(res.run.conclusion, "skipped");
    assert.equal(res.run.reason, "dispatch_unauthorized");
    assert.equal(res.run.ci_minutes_reserved, 0);
    if (triggerEvent === "pull_request") assert.equal(res.run.pr_number, 42);
    const serialized = JSON.stringify(serializeCiRun(res.run));
    assert.doesNotMatch(serialized, /app\/prod|STRIPE_LIVE_KEY|customer-ci|ci-0123456789abcdef01234567/);
  }
});

test("branch job cannot exfiltrate hidden source folder readable by service account", async () => {
  const model = await fixtureModel();
  const broadJob: CiJob = {
    id: "audit",
    on: ["push:branch"],
    paths: ["app/**"],
    as: "agent-broad",
    run: ["echo audit"],
    timeout_minutes: 10,
  };
  const res = authorizeFixture({
    model,
    job: broadJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/leak",
    upstreamHead: sha1,
    triggerEvent: "push:branch",
    triggerIdentity: "bob",
    unmergedCommits: [sha1],
    branchPushers: [{ commit_sha: sha1, pusher_identity: "bob" }],
    runner,
  });
  assert.equal(res.dispatched, false);
  assert.equal(res.run.reason, "dispatch_unauthorized");
  assert.doesNotMatch(JSON.stringify(serializeCiRun(res.run)), /finance/);
});

test("shared-branch lower-privileged pusher, missing provenance and truncated provenance fail closed until explicit head_sha approval", async () => {
  const model = await fixtureModel();
  const prodJob: CiJob = {
    id: "staging",
    on: ["push:branch", "pull_request"],
    paths: ["app/**"],
    as: "agent-prod",
    secrets_from: "app/prod",
    run: ["npm test"],
    timeout_minutes: 10,
  };

  // Bob pushed sha1, Alice pushed sha2 on top: automatic dispatch must refuse!
  const shared = authorizeFixture({
    model,
    job: prodJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/shared",
    upstreamHead: sha2,
    triggerEvent: "push:branch",
    triggerIdentity: "alice",
    unmergedCommits: [sha2, sha1],
    branchPushers: [
      { commit_sha: sha2, pusher_identity: "alice" },
      { commit_sha: sha1, pusher_identity: "bob" },
    ],
    runner,
  });
  assert.equal(shared.dispatched, false);
  assert.equal(shared.run.reason, "dispatch_unauthorized");

  // Missing provenance for one unmerged commit -> missing_provenance
  const missing = authorizeFixture({
    model,
    job: prodJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/shared",
    upstreamHead: sha2,
    triggerEvent: "pull_request",
    triggerIdentity: "alice",
    unmergedCommits: [sha2, sha1],
    branchPushers: [{ commit_sha: sha2, pusher_identity: "alice" }],
    runner,
    pr_number: 7,
  });
  assert.equal(missing.dispatched, false);
  assert.equal(missing.run.reason, "missing_provenance");
  assert.equal(missing.run.pr_number, 7);

  // Empty unmergedCommits or truncated provenance without explicitApproval fails closed
  const emptyUnmerged = authorizeFixture({
    model,
    job: prodJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/shared",
    upstreamHead: sha2,
    triggerEvent: "pull_request",
    triggerIdentity: "alice",
    unmergedCommits: [],
    branchPushers: [],
    runner,
  });
  assert.equal(emptyUnmerged.dispatched, false);
  assert.equal(emptyUnmerged.run.reason, "missing_provenance");

  const truncated = authorizeFixture({
    model,
    job: prodJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/big",
    upstreamHead: sha2,
    triggerEvent: "push:branch",
    triggerIdentity: "alice",
    unmergedCommits: [sha2],
    unmergedCommitsTruncated: true,
    branchPushers: [{ commit_sha: sha2, pusher_identity: "alice" }],
    runner,
  });
  assert.equal(truncated.dispatched, false);
  assert.equal(truncated.run.reason, "missing_provenance");

  // Authorized reviewer explicitly approving exact head_sha succeeds and preserves pr_number
  const approved = authorizeFixture({
    model,
    job: prodJob,
    workflowDir: "app",
    workspaceId: "w",
    repoId: "r",
    ref: "feat/shared",
    upstreamHead: sha2,
    triggerEvent: "pull_request",
    triggerIdentity: "alice",
    unmergedCommits: [sha2, sha1],
    branchPushers: [
      { commit_sha: sha2, pusher_identity: "alice" },
      { commit_sha: sha1, pusher_identity: "bob" },
    ],
    explicitApproval: true,
    runner,
    pr_number: 7,
  });
  assert.equal(approved.dispatched, true);
  assert.equal(approved.run.status, "queued");
  assert.deepEqual(approved.run.branch_pushers, []);
  assert.equal(approved.run.pr_number, 7);
  assert.equal(approved.run.ci_minutes_reserved, 10);
  assert.match(approved.run.job_id, /^[0-9A-HJKMNP-TV-Z]{26}$/);
});

test("workspace CI-minute quota reserves in-flight minutes and prevents concurrent bypass", async () => {
  const model = await fixtureModel();
  const job: CiJob = { id: "ci", on: ["push:main"], paths: [], as: "agent-ci", run: ["npm test"], timeout_minutes: 15 };
  const allowed = authorizeFixture({
    model,
    job,
    workflowDir: "",
    workspaceId: "w",
    repoId: "r",
    ref: "main",
    upstreamHead: sha1,
    triggerEvent: "push:main",
    triggerIdentity: "alice",
    runner,
    monthlyLimit: 30,
    usedThisMonth: 10,
    inFlightReserved: 5,
  });
  assert.equal(allowed.dispatched, true);
  assert.equal(allowed.run.ci_minutes_reserved, 15);

  const blocked = authorizeFixture({
    model,
    job,
    workflowDir: "",
    workspaceId: "w",
    repoId: "r",
    ref: "main",
    upstreamHead: sha1,
    triggerEvent: "push:main",
    triggerIdentity: "alice",
    runner,
    monthlyLimit: 30,
    usedThisMonth: 10,
    inFlightReserved: 20,
  });
  assert.equal(blocked.dispatched, false);
  assert.equal(blocked.run.reason, "quota_exceeded");
  assert.equal(blocked.run.ci_minutes_reserved, 0);
});

test("gateway grants bind partial CI dispatch to the actual job, pushers and workflow scope", async () => {
  const model = await buildModel([], async () => { throw new Error("no directory in this facet"); });
  const job: CiJob = { id: "test", as: "agent-ci", on: ["push:branch"], paths: [], run: ["echo ok"], timeout_minutes: 15 };
  const grant = { trigger: "bob", agent: job.as, machine_id: "mch_ci", scope: ["eng"], digest: workflowDigest(job), pushers: ["bob"] };
  const input = {
    grant, model, job, workflowDir: "eng", workspaceId: "w", repoId: "r", ref: "topic",
    upstreamHead: sha1, triggerEvent: "push:branch" as const, triggerIdentity: "bob", runner,
    branchPushers: [{ commit_sha: sha1, pusher_identity: "bob" }], unmergedCommits: [sha1],
  };
  const allowed = authorizeDispatch(input);
  assert.equal(allowed.dispatched, true);
  assert.deepEqual(allowed.run.log_scope_folders, ["eng"]);
  for (const change of [{ digest: "bad" }, { pushers: [] }, { trigger: "alice" }, { scope: ["other"] }, { agent: "agent-prod" }]) {
    assert.equal(authorizeDispatch({ ...input, grant: { ...grant, ...change } }).dispatched, false);
  }
  assert.equal(authorizeDispatch({ ...input, unmergedCommits: [sha2] }).dispatched, false);
  assert.equal(authorizeDispatch({ ...input, monthlyLimit: 0 }).dispatched, false);
});

test("dispatch refuses a missing gateway grant even on an apparently open facet", async () => {
  const model = await fixtureModel();
  const job: CiJob = { id: "ci", on: ["push:main"], paths: [], as: "agent-ci", run: ["npm test"], timeout_minutes: 15 };
  const out = authorizeDispatch({ grant: undefined!, model, job, workflowDir: "", workspaceId: "w", repoId: "r", ref: "main",
    upstreamHead: sha1, triggerEvent: "push:main", triggerIdentity: "alice", runner });
  assert.equal(out.dispatched, false);
  assert.deepEqual(out.run.log_scope_folders, []);
});
