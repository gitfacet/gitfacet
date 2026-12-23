// Lean CI policy cases, replayed on the production web code. The gateway half runs in
// formal/rust/tests/ci_conformance.rs.
import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { claimCiJob, CiClaimRefused } from "./ci-claim-service.ts";
import { authorizeDispatch, type CiRun, type CiRunStatus } from "./ci-dispatch.ts";
import { resetCiOidcCacheForTests, type CiOidcJwk } from "./ci-oidc.ts";
import { runnerName, type CiProvider } from "./ci-provider.ts";
import { canReadCiRun, CiRunNotFound, getCiRun, getCiRunLogs, listCiRuns } from "./ci-runs-service.ts";
import { declaredSecrets, humanFolderAdmin, validSecretName } from "./ci-secret-policy.ts";
import { parseCiWorkflow, type CiTrigger } from "./ci-workflow.ts";
import { buildModel } from "./model.ts";

type Files = Record<string, string>;
interface Request {
  id: string;
  files: Files;
  workflow_dir: string;
  job: string;
  trigger: CiTrigger;
  identity: string;
  commits: string[];
  provenance: [string, string][];
  truncated: boolean;
  approved: boolean;
  used_minutes: number;
  minute_limit: number;
}
interface Runner {
  workspace: string;
  pool: string;
}
interface Vectors {
  schema_version: number;
  declarations: { id: string; folder: string; names: string[]; files: Files; expected_admins: string[]; expected_valid: boolean }[];
  workflow_edits: { id: string; path: string; new: string | null; expected_verdict: string }[];
  dispatches: (Request & { expected: string; expected_scope: string[] })[];
  claims: (Request & {
    dispatched_files: Files;
    provider: "fly" | "external";
    runner: Runner;
    claimant: Runner;
    status: CiRunStatus;
    deadline: number;
    now: number;
    expected_allowlist: string[] | null;
  })[];
  log_views: { id: string; files: Files; workflow_dir: string; scope: string[]; caller: string; expected: boolean }[];
}

const vectors: Vectors = JSON.parse(readFileSync(new URL("../../formal/vectors/ci_policy.json", import.meta.url), "utf8"));
assert.equal(vectors.schema_version, 1, "unsupported CI vector schema");
assert.deepEqual(
  [vectors.declarations, vectors.workflow_edits, vectors.dispatches, vectors.claims, vectors.log_views].map((cases) => cases.length),
  [21, 15, 19, 22, 7],
);

const REPO = "22222222-2222-4222-8222-222222222222";
const START = 1_750_000_000_000;
const issuer = "https://idp.example.test";
const people = ["alice", "bob", "carol", "dave"];
const load = (files: Files) => buildModel(Object.keys(files).map((path) => ({ path, type: "file" as const })), async (path) => files[path]);
const workflowPath = (dir: string) => (dir ? `${dir}/.gitfacet/ci.yaml` : ".gitfacet/ci.yaml");
const sorted = (values: Iterable<string>) => [...new Set(values)].sort();

async function dispatch(c: Request, files: Files, provider: CiProvider, workspace: string) {
  const model = await load(files);
  const job = parseCiWorkflow(workflowPath(c.workflow_dir), files[workflowPath(c.workflow_dir)]).jobs[c.job];
  return authorizeDispatch({
    model,
    job,
    workflowDir: c.workflow_dir,
    workspaceId: workspace,
    repoId: REPO,
    ref: c.trigger === "push:main" ? "main" : "topic",
    headSha: "c".repeat(40),
    triggerEvent: c.trigger,
    triggerIdentity: c.identity,
    unmergedCommits: c.commits,
    unmergedCommitsTruncated: c.truncated,
    branchPushers: c.provenance.map(([commit_sha, pusher_identity]) => ({ commit_sha, pusher_identity })),
    explicitApproval: c.approved,
    usedThisMonth: c.used_minutes,
    monthlyLimit: c.minute_limit,
    runner: { provider, repoName: runnerName(provider, workspace, REPO, job.secrets_from), org: "customer-ci", installationId: 9 },
    now: new Date(START),
  });
}

for (const c of vectors.declarations) {
  test(`Lean CI parity: secret declaration ${c.id}`, async () => {
    const model = await load(c.files);
    const admins = people.filter((name) =>
      humanFolderAdmin(model, c.folder, { sub: `user_${name}`, emails: [`${name}@example.test`], iss: issuer }),
    );
    assert.deepEqual(admins, c.expected_admins);
    if (c.id === "service_is_the_only_admin") {
      // Nobody can deposit a value there, and the service itself is not a person.
      const service = { sub: "mch_ci_001", emails: [], iss: issuer };
      assert.equal(humanFolderAdmin(model, c.folder, service), false);
      assert.ok(!c.expected_valid && admins.length === 0);
    }
    // The gateway owns the size and uniqueness limits. The web checks each name it is given.
    if (c.expected_valid) {
      assert.ok(c.names.every(validSecretName));
      assert.deepEqual(sorted(declaredSecrets(model, c.folder)), sorted(c.names));
      assert.ok(c.names.length === 0 || admins.length > 0);
    }
  });
}

test("Lean CI parity: refused secret names", () => {
  const refused = ["github_prefix", "gitfacet_prefix", "lowercase_name", "leading_digit", "leading_underscore", "sixty_five_characters"];
  for (const id of refused) {
    const c = vectors.declarations.find((d) => d.id === id);
    assert.ok(c && !c.expected_valid && !c.names.every(validSecretName), id);
  }
});

for (const c of vectors.workflow_edits.filter((edit) => edit.new !== null && edit.expected_verdict !== "unauthorized")) {
  test(`Lean CI parity: workflow format ${c.id}`, () => {
    const parse = () => parseCiWorkflow(c.path, c.new!);
    if (c.expected_verdict === "accepted") assert.doesNotThrow(parse);
    else assert.throws(parse, { name: "CiWorkflowError" });
  });
}

for (const c of vectors.dispatches) {
  test(`Lean CI parity: dispatch ${c.id}`, async () => {
    const { run, dispatched } = await dispatch(c, c.files, "github_byo", "acme");
    const outcome = run.reason ?? run.status;
    assert.equal(outcome, c.expected);
    assert.equal(dispatched, outcome === "queued");
    assert.equal(run.ci_minutes_reserved > 0, dispatched);
    assert.deepEqual(run.log_scope_folders, c.expected_scope);
  });
}

const key = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = { ...key.publicKey.export({ format: "jwk" }), kid: "k", alg: "RS256", use: "sig" } as CiOidcJwk;
function token(claims: Record<string, unknown>) {
  const encode = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const body = `${encode({ alg: "RS256", typ: "JWT", kid: "k" })}.${encode(claims)}`;
  return `${body}.${sign("sha256", Buffer.from(body), key.privateKey).toString("base64url")}`;
}

// A pool is realized by the runner name derived from the workspace, repository and secret folder.
function runnerToken(provider: CiProvider, claimant: Runner, now: Date) {
  const name = runnerName(provider, claimant.workspace, REPO, claimant.pool);
  const seconds = Math.floor(now.getTime() / 1000);
  const time = { exp: seconds + 300, nbf: seconds - 10 };
  return provider === "fly"
    ? token({ ...time, iss: "https://oidc.fly.io/customer-ci", aud: "gitfacet-ci", app_name: name, machine_id: "m1" })
    : token({
        ...time,
        iss: "https://token.actions.githubusercontent.com",
        aud: "gitfacet-ci",
        repository: `customer-ci/${name}`,
        workflow_ref: `customer-ci/${name}/.github/workflows/gitfacet-run.yml@refs/heads/main`,
        run_id: "987",
      });
}

async function claimScenario(c: Vectors["claims"][number]) {
  resetCiOidcCacheForTests();
  const provider: CiProvider = c.provider === "fly" ? "fly" : "github_byo";
  const at = (instant: number) => new Date(START + instant * 60_000);
  const queued = await dispatch(c, c.dispatched_files, provider, c.runner.workspace);
  assert.ok(queued.dispatched);
  assert.equal(queued.run.claim_deadline.getTime(), at(c.deadline).getTime());
  let run: CiRun = { ...queued.run, status: c.status, ...(provider === "fly" ? { runner_machine_id: "m1" } : {}) };
  const claim = async (recorded: Partial<CiRun> = {}) =>
    claimCiJob(
      {
        loadRun: async () => ({ ...run, ...recorded }),
        loadMain: async () => ({
          model: await load(c.files),
          workflowPath: workflowPath(c.workflow_dir),
          workflowText: c.files[workflowPath(c.workflow_dir)],
          cloneUrl: "https://git.example.test/acme/app.git",
          upstreamRepo: "storage/repo",
          machineId: "mch_ci_001",
        }),
        closeRefused: async () => {},
        consume: async () => {
          if (run.status !== "queued") return false;
          run = { ...run, status: "running" };
          return true;
        },
        mintJwt: async () => ({ token: "minted" }),
        oidc: { jwks: async () => ({ keys: [jwk] }) },
        flyAudience: "gitfacet-ci",
        now: () => at(c.now),
      },
      { job_id: run.job_id, oidc_token: runnerToken(provider, c.claimant, at(c.now)) },
    );
  return { claim, current: () => run };
}

for (const c of vectors.claims) {
  test(`Lean CI parity: claim ${c.id}`, async () => {
    const { claim, current } = await claimScenario(c);
    if (c.expected_allowlist === null) {
      await assert.rejects(claim(), CiClaimRefused);
      assert.equal(current().status, c.status, "a refused claim consumes nothing");
      return;
    }
    assert.deepEqual(sorted((await claim()).allowlist_json), c.expected_allowlist);
    assert.equal(current().status, "running");
    await assert.rejects(claim(), CiClaimRefused, "a claim is single use");
  });
}

test("the workflow folder is required to dispatch, to claim and to read a run", async () => {
  const c = vectors.claims.find(({ id }) => id === "trigger_lost_the_workflow_folder")!;
  const { claim, current } = await claimScenario(c);
  const reader = (files: Files) => ({
    loadMain: () => load(files),
    list: async () => [current()],
    get: async () => current(),
    logs: async () => new Uint8Array([1]),
  });
  const run = current();
  assert.equal((await getCiRun(reader(c.dispatched_files), c.identity, run.job_id)).job_id, run.job_id);

  assert.equal((await dispatch(c, c.files, "github_byo", "acme")).run.reason, "dispatch_unauthorized");
  await assert.rejects(claim(), CiClaimRefused);
  await assert.rejects(getCiRun(reader(c.files), c.identity, run.job_id), CiRunNotFound);
  await assert.rejects(getCiRunLogs(reader(c.files), c.identity, run.job_id), CiRunNotFound);
  assert.deepEqual(await listCiRuns(reader(c.files), c.identity, run.head_sha), []);
});

test("a run queued before the workflow folder was recorded can still be claimed", async () => {
  const c = vectors.claims.find(({ id }) => id === "agent_cannot_read_the_workflow_folder")!;
  const { claim, current } = await claimScenario(c);
  const older = current().log_scope_folders.filter((folder) => folder !== c.workflow_dir);
  assert.notDeepEqual(older, current().log_scope_folders);
  assert.deepEqual(sorted((await claim({ log_scope_folders: older })).allowlist_json), c.expected_allowlist);
});

for (const c of vectors.log_views) {
  test(`Lean CI parity: log view ${c.id}`, async () => {
    const run = { workflow_dir: c.workflow_dir, log_scope_folders: c.scope } as CiRun;
    for (const status of ["running", "completed"] as const) {
      assert.equal(canReadCiRun(await load(c.files), c.caller, { ...run, status }), c.expected);
    }
  });
}
