import test from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { claimFailure, loadClaimMain, type ClaimMainDeps } from "./ci-claim-main.ts";
import { claimCiJob, claimVerifiedRun, CiClaimRefused, type CiClaimDeps } from "./ci-claim-service.ts";
import { callbackCiJob, CiCallbackRefused, timedOutCiRun } from "./ci-callback-service.ts";
import { resetCiOidcCacheForTests } from "./ci-oidc.ts";
import { deriveSecretRunnerRepo } from "./ci-runners.ts";
import { CiJobOidcNotConfiguredError } from "./ci-job-oidc.ts";
import { poolTarget } from "./ci-provider.ts";
import { parseCiWorkflow, workflowDigest } from "./ci-workflow.ts";
import { ForbiddenError, UnavailableError } from "./errors.ts";
import { CiRunnerNotConfiguredError } from "./github-ci-config.ts";
import { GitHubReadError } from "./github.ts";
import { buildModel, UnreadableModelError } from "./model.ts";
import { dispatchDigest, type CiRun } from "./ci-dispatch.ts";

function signJwt(privateKey: ReturnType<typeof generateKeyPairSync>["privateKey"], kid: string, claims: Record<string, unknown>): string {
  const header = Buffer.from(JSON.stringify({ alg: "RS256", typ: "JWT", kid })).toString("base64url");
  const payload = Buffer.from(JSON.stringify(claims)).toString("base64url");
  const sig = sign("sha256", Buffer.from(`${header}.${payload}`), privateKey).toString("base64url");
  return `${header}.${payload}.${sig}`;
}

async function makeModel(opts: { aliceOnProd?: boolean; agentOnProd?: boolean; secrets?: string[] } = {}) {
  const prodGrants = [
    ...(opts.aliceOnProd === false ? ["  carole: admin"] : ["  alice: admin"]),
    ...(opts.agentOnProd === false ? [] : ["  agent-prod: read"]),
  ].join("\n");
  const secrets = opts.secrets ?? ["STRIPE_LIVE_KEY", "DEPLOY_TOKEN"];
  const files: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n  carole: admin\n  agent-prod: read\n",
    ".org/identities.yaml": [
      "version: 3",
      "identities:",
      "  alice:",
      "    type: user",
      "    sub: user_alice",
      "  carole:",
      "    type: user",
      "    sub: user_carole",
      "  agent-prod:",
      "    type: service",
      "    sub: mch_prod",
    ].join("\n"),
    "app/prod/.permissions": `version: 2\ninherit: false\ngrants:\n${prodGrants}\nsecrets:\n  ci: [${secrets.join(", ")}]\n`,
  };
  return buildModel(
    Object.keys(files).map((path) => ({ path, type: "file" as const })),
    async (path) => files[path],
  );
}

const WORKFLOW_TEXT = [
  "version: 1",
  "jobs:",
  "  deploy:",
  "    on: [push:main, push:branch]",
  "    paths: [app/**]",
  "    as: agent-prod",
  "    secrets_from: app/prod",
  "    run:",
  "      - ./scripts/deploy.sh",
  "    timeout_minutes: 20",
].join("\n");

test("mutual GitHub OIDC claim verifies JWKS + rotation, binds run_id atomically, mints scoped JWT and rejects replays/drift/revocation", async () => {
  const key1 = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const key2 = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk1 = { ...(key1.publicKey.export({ format: "jwk" }) as JsonWebKey), kid: "gh-key-1", alg: "RS256", use: "sig" };
  const jwk2 = { ...(key2.publicKey.export({ format: "jwk" }) as JsonWebKey), kid: "gh-key-2", alg: "RS256", use: "sig" };

  const nowMs = 1_750_000_000_000;
  const nowSec = Math.floor(nowMs / 1000);
  const wsId = "11111111-1111-4111-8111-111111111111";
  const repoId = "22222222-2222-4222-8222-222222222222";
  const runnerRepo = deriveSecretRunnerRepo(wsId, repoId, "app/prod");
  const parsedJob = parseCiWorkflow("app/.gitfacet/ci.yaml", WORKFLOW_TEXT, "app").jobs.deploy;

  const baseRun = (): CiRun => ({
    job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX",
    workspace_id: wsId,
    repo_id: repoId,
    trigger_event: "push:branch",
    ref: "feat/deploy",
    head_sha: "c".repeat(40),
    job_name: "deploy",
    workflow_dir: "app",
    workflow_digest: workflowDigest(parsedJob),
    secrets_from: "app/prod",
    trigger_identity: "alice",
    branch_pushers: ["alice"],
    agent_identity: "agent-prod",
    runner_provider: "github_byo",
    runner_repo: runnerRepo,
    runner_org: "customer-ci",
    runner_installation_id: 9,
    log_scope_folders: ["", "app/prod"],
    status: "queued",
    claim_deadline: new Date(nowMs + 600_000),
    timeout_minutes: 20,
    ci_minutes_reserved: 20,
    ci_minutes_used: 0,
    pr_number: 12,
    created_at: new Date(nowMs),
  });

  const validClaims = (overrides: Record<string, unknown> = {}) => ({
    iss: "https://token.actions.githubusercontent.com",
    aud: "gitfacet-ci",
    exp: nowSec + 300,
    nbf: nowSec - 10,
    repository: `customer-ci/${runnerRepo}`,
    workflow_ref: `customer-ci/${runnerRepo}/.github/workflows/gitfacet-run.yml@refs/heads/main`,
    run_id: "987654321",
    ...overrides,
  });

  let activeKeys = [jwk1];
  let jwksCalls = 0;
  let storedRun: CiRun = baseRun();
  let recordedGithubRunId: number | null = null;
  let mintedClaims: Record<string, unknown> | null = null;
  let closedRefusedCount = 0;
  const freshModel = await makeModel();

  const makeDeps = (overrides: Partial<CiClaimDeps> = {}): CiClaimDeps => ({
    loadRun: async () => storedRun,
    loadMain: async () => ({
      model: freshModel,
      workflowText: WORKFLOW_TEXT,
      workflowPath: "app/.gitfacet/ci.yaml",
      cloneUrl: "https://git.gitfacet.test/acme/app.git",
      upstreamRepo: "gitfacet-storage/r-0123456789abcdefghjkmnpqrs",
      machineId: "mch_prod",
    }),
    closeRefused: async () => {
      closedRefusedCount += 1;
      storedRun = { ...storedRun, status: "refused", conclusion: "refused" };
    },
    consume: async (_run, ghRunId, callbackHash, jti) => {
      if (storedRun.status !== "queued" || storedRun.github_run_id != null) return false;
      recordedGithubRunId = ghRunId;
      storedRun = { ...storedRun, status: "running", github_run_id: ghRunId, started_at: new Date(nowMs) };
      assert.equal(callbackHash.length, 64);
      assert.equal(jti.length, 32);
      return true;
    },
    mintJwt: async (machineId, seconds, claims) => {
      assert.equal(machineId, "mch_prod");
      assert.equal(seconds, 900);
      mintedClaims = claims;
      return { token: "jwt_scoped_15m" };
    },
    oidc: {
      jwks: async () => {
        jwksCalls += 1;
        return { keys: activeKeys };
      },
      now: () => nowMs,
    },
    now: () => new Date(nowMs),
    ...overrides,
  });

  // 1. Valid claim with key rotation refresh (key1 cached, JWT signed by new key2)
  resetCiOidcCacheForTests();
  const badSig = signJwt(key1.privateKey, "gh-key-1", validClaims({ aud: "wrong-aud" }));
  await assert.rejects(() => claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: badSig }), CiClaimRefused);
  assert.equal(jwksCalls, 1);

  activeKeys = [jwk1, jwk2];
  const rotatedJwt = signJwt(key2.privateKey, "gh-key-2", validClaims());
  const claimed = await claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: { value: rotatedJwt } });
  assert.equal(jwksCalls, 2); // refreshed on kid miss
  assert.equal(recordedGithubRunId, 987654321);
  assert.equal(claimed.token, "jwt_scoped_15m");
  assert.deepEqual(claimed.allowlist_json, ["STRIPE_LIVE_KEY", "DEPLOY_TOKEN"]);
  assert.equal(Buffer.from(claimed.commands_b64, "base64").toString("utf8"), "./scripts/deploy.sh");
  assert.equal((claimed as Record<string, unknown>).secrets, undefined); // zero plaintext values!
  assert.deepEqual(mintedClaims && {
    ci_workspace_id: mintedClaims.ci_workspace_id,
    ci_repo: mintedClaims.ci_repo,
    ci_head_sha: mintedClaims.ci_head_sha,
    ci_single_use: mintedClaims.ci_single_use,
  }, {
    ci_workspace_id: wsId,
    ci_repo: "gitfacet-storage/r-0123456789abcdefghjkmnpqrs",
    ci_head_sha: "c".repeat(40),
    ci_single_use: true,
  });

  // 2. Replayed claim for same job_id is refused
  await assert.rejects(() => claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: rotatedJwt }), CiClaimRefused);

  // 3. Reused github_run_id (Postgres 23505 unique violation) is refused
  storedRun = baseRun();
  await assert.rejects(
    () => claimCiJob(makeDeps({ consume: async () => { const err = new Error("duplicate") as Error & { code?: string }; err.code = "23505"; throw err; } }), { job_id: storedRun.job_id, oidc_token: rotatedJwt }),
    CiClaimRefused,
  );

  // 4. Wrong issuer, repository, workflow_ref or expired deadline refused
  for (const override of [
    { iss: "https://evil.example.com" },
    { repository: "customer-ci/ci-ffffffffffffffffffffffff" },
    { workflow_ref: `customer-ci/${runnerRepo}/.github/workflows/gitfacet-run.yml@refs/heads/evil` },
    { exp: nowSec - 1 },
  ]) {
    storedRun = baseRun();
    const badJwt = signJwt(key2.privateKey, "gh-key-2", validClaims(override));
    await assert.rejects(() => claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: badJwt }), CiClaimRefused);
  }
  storedRun = { ...baseRun(), claim_deadline: new Date(nowMs - 1) };
  await assert.rejects(() => claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: rotatedJwt }), CiClaimRefused);

  // 5. Post-dispatch workflow digest / secrets_from drift closes run and refuses claim
  storedRun = baseRun();
  closedRefusedCount = 0;
  const driftedWorkflow = WORKFLOW_TEXT.replace("./scripts/deploy.sh", "./scripts/evil.sh");
  await assert.rejects(
    () => claimCiJob(makeDeps({
      loadMain: async () => ({
        model: freshModel,
        workflowText: driftedWorkflow,
        workflowPath: "app/.gitfacet/ci.yaml",
        cloneUrl: "https://git.gitfacet.test/acme/app.git",
        upstreamRepo: "gitfacet-storage/r-0123456789abcdefghjkmnpqrs",
        machineId: "mch_prod",
      }),
    }), { job_id: storedRun.job_id, oidc_token: rotatedJwt }),
    CiClaimRefused,
  );
  assert.equal(closedRefusedCount, 1);
  assert.equal(storedRun.status, "refused");

  // 6. Post-dispatch rights revocation of trigger_identity closes run and refuses claim
  storedRun = baseRun();
  closedRefusedCount = 0;
  const revokedModel = await makeModel({ aliceOnProd: false });
  await assert.rejects(
    () => claimCiJob(makeDeps({
      loadMain: async () => ({
        model: revokedModel,
        workflowText: WORKFLOW_TEXT,
        workflowPath: "app/.gitfacet/ci.yaml",
        cloneUrl: "https://git.gitfacet.test/acme/app.git",
        upstreamRepo: "gitfacet-storage/r-0123456789abcdefghjkmnpqrs",
        machineId: "mch_prod",
      }),
    }), { job_id: storedRun.job_id, oidc_token: rotatedJwt }),
    CiClaimRefused,
  );
  assert.equal(closedRefusedCount, 1);
  assert.equal(storedRun.status, "refused");

  // A new readable folder would be absent from the persisted PR and log evidence.
  storedRun = { ...baseRun(), log_scope_folders: [""] };
  await assert.rejects(() => claimCiJob(makeDeps(), { job_id: storedRun.job_id, oidc_token: rotatedJwt }), CiClaimRefused);
  assert.equal(storedRun.status, "refused");

  // A refusal found while reading main closes the run. An outage leaves it queued, for another claim.
  const reading = (error: Error) => claimCiJob(makeDeps({ loadMain: async () => { throw error; } }), { job_id: storedRun.job_id, oidc_token: rotatedJwt });
  storedRun = baseRun();
  closedRefusedCount = 0;
  await assert.rejects(reading(new Error("connection timeout")), /connection timeout/);
  assert.deepEqual([closedRefusedCount, storedRun.status], [0, "queued"]);
  await assert.rejects(reading(new CiClaimRefused()), CiClaimRefused);
  assert.deepEqual([closedRefusedCount, storedRun.status], [1, "refused"]);

  // 7. Failing JWT mint never consumes the queued run
  storedRun = baseRun();
  let consumeCalled = 0;
  await assert.rejects(
    () => claimCiJob(makeDeps({
      mintJwt: async () => { throw new Error("signing unavailable"); },
      consume: async () => { consumeCalled += 1; return true; },
    }), { job_id: storedRun.job_id, oidc_token: rotatedJwt }),
    /signing unavailable/,
  );
  assert.equal(consumeCalled, 0);
  assert.equal(storedRun.status, "queued");

  // 8. The bootstrapper of a BYO repository knows no `env`: it is exported by the commands.
  const envWorkflow = `${WORKFLOW_TEXT}\n    env: { GREETING: "it's $HOME" }`;
  storedRun = { ...baseRun(), workflow_digest: workflowDigest(parseCiWorkflow("app/.gitfacet/ci.yaml", envWorkflow, "app").jobs.deploy) };
  const main = await makeDeps().loadMain(storedRun);
  const byo = await claimCiJob(makeDeps({ loadMain: async () => ({ ...main, workflowText: envWorkflow }), mintIdToken: () => "identity" }),
    { job_id: storedRun.job_id, oidc_token: rotatedJwt });
  assert.equal(Buffer.from(byo.commands_b64, "base64").toString(), "export GREETING='it'\\''s $HOME'\n./scripts/deploy.sh");
  assert.ok(!("env" in byo) && !("id_token" in byo));
});

test("a pool claim passes the same guards, and keeps the run when no identity can be minted", async () => {
  const model = await makeModel();
  const poolId = "33333333-3333-4333-8333-333333333333";
  const workflowText = `${WORKFLOW_TEXT}\n    runs_on: gpu\n    image: node:22\n    env: { MODE: live }`;
  const job = parseCiWorkflow("app/.gitfacet/ci.yaml", workflowText, "app").jobs.deploy;
  const now = new Date(1_750_000_000_000);
  const run: CiRun = {
    job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX", workspace_id: "w", repo_id: "r", trigger_event: "push:main", ref: "main", head_sha: "c".repeat(40),
    job_name: "deploy", workflow_dir: "app", workflow_digest: dispatchDigest(job, model, "pool"), secrets_from: "app/prod",
    trigger_identity: "alice", branch_pushers: ["alice"], agent_identity: "agent-prod", runner_provider: "pool", runner_pool_id: poolId,
    runner_repo: poolTarget(poolId).repoName, runner_org: "pool", runner_installation_id: 0, log_scope_folders: ["", "app/prod"],
    status: "queued", claim_deadline: now, timeout_minutes: 20, ci_minutes_reserved: 20, ci_minutes_used: 0, created_at: now,
  };
  let consumed = 0, refused = 0;
  const claim = (change: Partial<CiRun> = {}, deps: Partial<CiClaimDeps> = {}, text = workflowText) => claimVerifiedRun({
    loadMain: async () => ({ model, workflowText: text, workflowPath: "app/.gitfacet/ci.yaml", cloneUrl: "https://git.test/a.git", upstreamRepo: "o/r", machineId: "mch_prod" }),
    closeRefused: async () => { refused++; }, consume: async () => { consumed++; return true; },
    mintJwt: async () => ({ token: "jwt" }), mintIdToken: () => "identity", ...deps,
  }, { ...run, ...change }, null, now);
  const claimed = await claim();
  assert.deepEqual([claimed.id_token, claimed.job.image, claimed.job.env, claimed.allowlist_json], ["identity", "node:22", { MODE: "live" }, ["STRIPE_LIVE_KEY", "DEPLOY_TOKEN"]]);
  assert.equal(consumed, 1);
  await assert.rejects(claim({}, { mintIdToken: () => { throw new Error("no key"); } }), /no key/);
  // The hook gets the declared names, before the run is consumed. Its error is neither a refusal nor a start.
  const seen: [string[], number][] = [];
  await assert.rejects(claim({}, { beforeConsume: async (_, allowlist) => { seen.push([allowlist, consumed]); throw new Error("database down"); } }), /database down/);
  assert.deepEqual(seen, [[["STRIPE_LIVE_KEY", "DEPLOY_TOKEN"], 1]]);
  assert.deepEqual([consumed, refused], [1, 0]);

  const changed: [Partial<CiRun>, Partial<CiClaimDeps>, string?][] = [
    [{ runner_pool_id: "44444444-4444-4444-8444-444444444444" }, {}],
    [{}, {}, workflowText.replace("node:22", "node:23")],
    [{}, {}, workflowText.replace("MODE: live", "MODE: test")],
    // A pusher of the branch who cannot read the secrets folder.
    [{ branch_pushers: ["alice", "mallory"] }, {}],
  ];
  const unreachable = { beforeConsume: async () => assert.fail("a refused claim reads no secret") };
  for (const [change, deps, text] of changed) await assert.rejects(claim(change, { ...unreachable, ...deps }, text), CiClaimRefused);
  // A secret declared after dispatch under a name that `env` already uses.
  const shadowed = await makeModel({ secrets: ["MODE"] });
  await assert.rejects(claim({ workflow_digest: dispatchDigest(job, shadowed, "pool") }, {
    loadMain: async () => ({ model: shadowed, workflowText, workflowPath: "app/.gitfacet/ci.yaml", cloneUrl: "", upstreamRepo: "", machineId: "mch_prod" }),
  }), CiClaimRefused);
  assert.deepEqual([consumed, refused], [1, 5]);
  // While reading main: only a refusal closes the run.
  await assert.rejects(claim({}, { ...unreachable, loadMain: async () => { throw new GitHubReadError(502, "GitHub API error: 502"); } }), GitHubReadError);
  assert.deepEqual([consumed, refused], [1, 5]);
  await assert.rejects(claim({}, { ...unreachable, loadMain: async () => { throw new CiClaimRefused(); } }), CiClaimRefused);
  assert.deepEqual([consumed, refused], [1, 6]);
});

test("reading main refuses what is missing or invalid, and lets outages through", async () => {
  const model = await makeModel();
  const run = {
    workspace_id: "w", repo_id: "r", workflow_dir: "app", agent_identity: "agent-prod", secrets_from: "app/prod",
    runner_provider: "github_byo", runner_org: "Customer-CI", runner_repo: "ci-1", runner_installation_id: 9,
  } as CiRun;
  const row = { org_id: "org_1", slug: "acme", storage_provider: "managed_github", storage_org: "storage", storage_repo_name: "r-1", repo_slug: "app", github_repo: "" };
  const reader = { loadHead: async () => ({ sha: "head", model }), readText: async (sha: string, path: string) => `${sha}:${path}` };
  const load = (change: Partial<ClaimMainDeps<string>> = {}) => loadClaimMain({
    row: async () => row, repo: async (org: string, repo: string) => `${org}/${repo}`, reader: async () => reader,
    runner: async () => ({ provider: "github_byo" as const, org: "customer-ci", repoName: "ci-1", installationId: 9 }),
    machine: async (_: CiRun, sub: string) => sub, gatewayUrl: () => "https://git.test", ...change,
  }, run);

  assert.deepEqual(await load(), {
    model, workflowText: "head:app/.gitfacet/ci.yaml", workflowPath: "app/.gitfacet/ci.yaml", machineId: "mch_prod",
    upstreamRepo: "storage/r-1", cloneUrl: "https://git.test/acme/app.git",
  });
  const byo = await load({ row: async () => ({ ...row, storage_provider: "byo_github", github_repo: "Acme/Brain" }) });
  assert.deepEqual([byo.upstreamRepo, byo.cloneUrl], ["Acme/Brain", "https://git.test/acme/gh/Acme/Brain.git"]);

  const invalid = structuredClone(model);
  invalid.perms["app/prod"].text += "grants: [\n";
  const target = { provider: "github_byo" as const, org: "customer-ci", repoName: "ci-1", installationId: 9 };
  const refused: [string, Partial<ClaimMainDeps<string>>][] = [
    ["no repository row", { row: async () => null }],
    ["disabled or unknown repository", { repo: async () => null }],
    ["another provider", { runner: async () => ({ ...target, provider: "fly" }) }],
    ["another runner repository", { runner: async () => ({ ...target, repoName: "ci-2" }) }],
    ["another organization", { runner: async () => ({ ...target, org: "evil" }) }],
    ["another installation", { runner: async () => ({ ...target, installationId: 10 }) }],
    ["invalid .permissions", { reader: async () => ({ ...reader, loadHead: async () => ({ sha: "head", model: invalid }) }) }],
    ["no service account", { machine: async () => null }],
  ];
  for (const [name, change] of refused) await assert.rejects(load(change), CiClaimRefused, name);

  // The same rule wherever the error comes from.
  const permanent = [
    new CiClaimRefused(), new ForbiddenError(), new CiRunnerNotConfiguredError(), new UnreadableModelError("bad YAML"),
    ...[404, 409, 422].map((status) => new GitHubReadError(status, "missing")),
  ];
  const transient = [
    new Error("timeout exceeded when trying to connect"), new TypeError("fetch failed"), new UnavailableError("github"),
    ...[401, 403, 408, 429, 500, 502, 503, 504].map((status) => new GitHubReadError(status, "unavailable")),
  ];
  const sources = (error: Error): Partial<ClaimMainDeps<string>>[] => {
    const fail = async () => { throw error; };
    return [{ row: fail }, { repo: fail }, { runner: fail }, { reader: fail }, { machine: fail },
      { reader: async () => ({ ...reader, loadHead: fail }) }, { reader: async () => ({ ...reader, readText: fail }) }];
  };
  for (const error of permanent) for (const change of sources(error)) await assert.rejects(load(change), CiClaimRefused, error.message);
  for (const error of transient) for (const change of sources(error)) await assert.rejects(load(change), (thrown) => thrown === error, error.message);
});

test("a failed claim answers 403 for a refusal, and 503 when the job is still waiting", (t) => {
  const logged = t.mock.method(console, "error", () => undefined);
  assert.deepEqual(claimFailure(new CiClaimRefused()), { status: 403, body: { error: "claim_refused" } });
  assert.equal(logged.mock.callCount(), 0);
  assert.deepEqual(claimFailure(new CiJobOidcNotConfiguredError()), { status: 503, body: { error: "ci_job_oidc_not_configured" } });
  assert.deepEqual(claimFailure(new Error("connect postgres://u:p@db")), { status: 503, body: { error: "ci_claim_unavailable" } });
  assert.equal(logged.mock.callCount(), 2);
});

test("callback enforces single-use token hash, charges capped minutes, syncs check_runs and detects timeouts", async () => {
  const token = "cb_tok_secret_123";
  const expectedHash = createHash("sha256").update(token).digest("hex");
  let active: CiRun | null = {
    job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX",
    workspace_id: "w",
    repo_id: "r",
    trigger_event: "pull_request",
    ref: "feat/x",
    head_sha: "a".repeat(40),
    job_name: "deploy",
    workflow_dir: "app",
    workflow_digest: "d".repeat(64),
    trigger_identity: "alice",
    branch_pushers: ["alice"],
    agent_identity: "agent-prod",
    runner_provider: "github_byo",
    runner_repo: "ci-0123456789abcdef01234567",
    runner_org: "customer-ci",
    runner_installation_id: 1,
    log_scope_folders: ["app"],
    status: "running",
    github_run_id: 55,
    claim_deadline: new Date(600_000),
    timeout_minutes: 5,
    ci_minutes_reserved: 5,
    ci_minutes_used: 0,
    pr_number: 19,
    created_at: new Date(0),
    started_at: new Date(0),
  };
  let synced: { pr?: number; conclusion: string; used: number } | null = null;
  const deps = {
    loadRunningByHash: async (hash: string) => (hash === expectedHash ? active : null),
    complete: async (_run: CiRun, conclusion: string, used: number) => {
      if (!active) return false;
      synced = { pr: active.pr_number, conclusion, used };
      active = null;
      return true;
    },
    syncCheckRun: async (run: CiRun, conclusion: string) => {
      assert.equal(run.pr_number, 19);
      assert.equal(conclusion, "timed_out");
    },
    now: () => new Date(10 * 60_000), // 10 min elapsed -> capped at timeout_minutes (5)
  };

  await assert.rejects(() => callbackCiJob(deps, "Bearer wrong", "success"), CiCallbackRefused);
  assert.deepEqual(await callbackCiJob(deps, `Bearer ${token}`, "timed_out"), { ok: true });
  assert.deepEqual(synced, { pr: 19, conclusion: "timed_out", used: 5 });
  // Pool runners report their logs here. A GitHub run keeps its own.
  const running = (provider: CiRun["runner_provider"]) => ({ ...deps, complete: async () => true,
    loadRunningByHash: async () => ({ runner_provider: provider, status: "running", started_at: new Date(0), timeout_minutes: 5 }) as CiRun, syncCheckRun: undefined });
  assert.deepEqual(await callbackCiJob(running("pool"), `Bearer ${token}`, "success", "logs"), { ok: true });
  await assert.rejects(() => callbackCiJob(running("pool"), `Bearer ${token}`, "success", "x".repeat(1048577)), CiCallbackRefused);
  await assert.rejects(() => callbackCiJob(running("github_byo"), `Bearer ${token}`, "success", "logs"), CiCallbackRefused);
  // Second callback with same token is refused
  await assert.rejects(() => callbackCiJob(deps, `Bearer ${token}`, "success"), CiCallbackRefused);

  assert.equal(timedOutCiRun({ ...active!, status: "queued", claim_deadline: new Date(1000) } as CiRun, new Date(2000)), true);
  assert.equal(timedOutCiRun({ ...active!, status: "running", started_at: new Date(0), timeout_minutes: 5 } as CiRun, new Date(11 * 60_000)), true);
  assert.equal(timedOutCiRun({ ...active!, status: "running", started_at: new Date(0), timeout_minutes: 5 } as CiRun, new Date(9 * 60_000)), false);
});

test("OIDC audience prefers the CI App setting and accepts the legacy fallback", async (t) => {
  const { verifyCiOidcToken } = await import("./ci-oidc.ts");
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const oidc = { jwks: async () => ({ keys: [{ ...publicKey.export({ format: "jwk" }), kid: "test", alg: "RS256" }] }) };
  const old = { ...process.env };
  resetCiOidcCacheForTests();
  t.after(() => {
    resetCiOidcCacheForTests();
    for (const key of ["GITHUB_CI_OIDC_AUDIENCE", "GITFACET_CI_OIDC_AUDIENCE"]) {
      if (old[key] == null) delete process.env[key]; else process.env[key] = old[key];
    }
  });
  const expected = { runner_org: "acme", runner_repo: "runner", now: 1 };
  const jwt = (aud: string) => signJwt(privateKey, "test", {
    iss: "https://token.actions.githubusercontent.com", aud, exp: 50, repository: "Acme/runner",
    workflow_ref: "Acme/runner/.github/workflows/gitfacet-run.yml@refs/heads/main", run_id: "1",
  });
  process.env.GITHUB_CI_OIDC_AUDIENCE = "preferred";
  process.env.GITFACET_CI_OIDC_AUDIENCE = "legacy";
  await verifyCiOidcToken(jwt("preferred"), expected, oidc);
  await assert.rejects(verifyCiOidcToken(jwt("legacy"), expected, oidc));
  await verifyCiOidcToken(jwt("override"), { ...expected, audience: "override" }, oidc);
  for (const blank of ["", "  "]) {
    process.env.GITHUB_CI_OIDC_AUDIENCE = blank;
    process.env.GITFACET_CI_OIDC_AUDIENCE = " legacy ";
    await verifyCiOidcToken(jwt("legacy"), { ...expected, audience: " " }, oidc);
    process.env.GITFACET_CI_OIDC_AUDIENCE = blank;
    await verifyCiOidcToken(jwt("gitfacet-ci"), expected, oidc);
  }
});
