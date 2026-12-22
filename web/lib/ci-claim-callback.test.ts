import { fixtureGrant } from "./testing/ci-grant.ts";
import test from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { claimCiJob, CiClaimRefused, type CiClaimDeps } from "./ci-claim-service.ts";
import { callbackCiJob, CiCallbackRefused, timedOutCiRun } from "./ci-callback-service.ts";
import { resetCiOidcCacheForTests } from "./ci-oidc.ts";
import { deriveSecretRunnerRepo } from "./ci-runners.ts";
import { parseCiWorkflow, workflowDigest } from "./ci-workflow.ts";
import { buildModel } from "./model.ts";
import type { CiRun } from "./ci-dispatch.ts";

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
    log_scope_folders: ["", "app", "app/prod"],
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
      grant: fixtureGrant(freshModel, parsedJob, "app", "alice", ["alice"]),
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

  storedRun = baseRun();
  await assert.rejects(() => claimCiJob(makeDeps({
    loadMain: async run => ({ ...await makeDeps().loadMain(run), grant: undefined! }),
  }), { job_id: storedRun.job_id, oidc_token: rotatedJwt }), CiClaimRefused);
  assert.equal(storedRun.status, "refused");

  // 5. Post-dispatch workflow digest / secrets_from drift closes run and refuses claim
  storedRun = baseRun();
  closedRefusedCount = 0;
  const driftedWorkflow = WORKFLOW_TEXT.replace("./scripts/deploy.sh", "./scripts/evil.sh");
  await assert.rejects(
    () => claimCiJob(makeDeps({
      loadMain: async () => ({
        grant: fixtureGrant(freshModel, parsedJob, "app", "alice", ["alice"]),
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
        grant: fixtureGrant(revokedModel, parsedJob, "app", "alice", ["alice"]),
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

  // The gateway rechecks the full ACL, including folders absent from the trigger's facet.
  const grant = {
    trigger: "alice", agent: "agent-prod", machine_id: "mch_prod",
    digest: workflowDigest(parsedJob), pushers: ["alice"], scope: ["app", "app/prod"],
  };
  const withGrant = (current: typeof grant) => makeDeps({
    loadMain: async run => ({ ...await makeDeps().loadMain(run), grant: current }),
  });
  const scopedRun = () => ({ ...baseRun(), log_scope_folders: [...grant.scope] });
  for (const change of [{ scope: [...grant.scope, "new"] }, { pushers: [] }, { machine_id: "mch_other" }, { digest: "stale" }]) {
    storedRun = scopedRun();
    await assert.rejects(() => claimCiJob(withGrant({ ...grant, ...change }), {
      job_id: storedRun.job_id, oidc_token: rotatedJwt,
    }), CiClaimRefused);
    assert.equal(storedRun.status, "refused");
  }
  storedRun = scopedRun();
  const authorized = await claimCiJob(withGrant(grant), { job_id: storedRun.job_id, oidc_token: rotatedJwt });
  assert.equal(authorized.token, "jwt_scoped_15m");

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
