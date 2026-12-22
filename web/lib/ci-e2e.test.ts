import { readFileSync } from "node:fs";
import { verifiedCiCaller } from "./server/ci-caller.ts";
import { directoryName } from "./acl.ts";
import { fixtureGrant } from "./testing/ci-grant.ts";
import test from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import nacl from "tweetnacl";
import { sealSecret } from "./sealed-box.ts";
import { ciBootstrapperWorkflow, deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "./ci-runners.ts";
import { parseCiWorkflow } from "./ci-workflow.ts";
import { authorizeDispatch, type CiRun } from "./ci-dispatch.ts";
import { claimCiJob } from "./ci-claim-service.ts";
import { callbackCiJob } from "./ci-callback-service.ts";
import { resetCiOidcCacheForTests } from "./ci-oidc.ts";
import { reconcileRunnerSecrets, type OrphanRow } from "./ci-reconcile.ts";
import { CiRunNotFound, getCiRunLogs, listCiRuns } from "./ci-runs-service.ts";
import { buildModel } from "./model.ts";

function signOidc(privateKey: ReturnType<typeof generateKeyPairSync>["privateKey"], claims: Record<string, unknown>) {
  const header = Buffer.from(JSON.stringify({ alg: "RS256", typ: "JWT", kid: "e2e-k1" })).toString("base64url");
  const payload = Buffer.from(JSON.stringify(claims)).toString("base64url");
  const sig = sign("sha256", Buffer.from(`${header}.${payload}`), privateKey).toString("base64url");
  return `${header}.${payload}.${sig}`;
}

test("end-to-end Foundation 4 lifecycle: no-secret isolation, sealed deposit, OIDC claim, immediate revocation, rename, orphan sweep, check_runs sync and live log revocation", async () => {
  const wsId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const repoId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = { ...(publicKey.export({ format: "jwk" }) as JsonWebKey), kid: "e2e-k1", alg: "RS256", use: "sig" };
  resetCiOidcCacheForTests();

  // 1. Domain separation: real __nosecrets__ folder never collides with repository no-secret runner
  const noSecretRepo = deriveNoSecretRunnerRepo(wsId, repoId);
  const literalFolderRepo = deriveSecretRunnerRepo(wsId, repoId, "__nosecrets__");
  const prodRepo = deriveSecretRunnerRepo(wsId, repoId, "app/prod");
  const renamedRepo = deriveSecretRunnerRepo(wsId, repoId, "app/prod-v2");
  assert.notEqual(noSecretRepo, literalFolderRepo);
  assert.notEqual(prodRepo, renamedRepo);
  assert.match(ciBootstrapperWorkflow({ noSecret: true }), /ACTIONS_CACHE_URL: ''/);
  assert.doesNotMatch(ciBootstrapperWorkflow({ noSecret: true }), /ALL_SECRETS/);

  // 2. Client-side NaCl sealed-box deposit: plaintext never appears in ciphertext
  const runnerPub = Buffer.from(nacl.box.keyPair().publicKey).toString("base64");
  const plaintext = "sk_live_super_secret_value_999";
  const ciphertext = sealSecret(runnerPub, plaintext);
  assert.ok(!ciphertext.includes(plaintext));
  const githubSecrets = new Map<string, string>([
    ["STRIPE_LIVE_KEY", ciphertext],
    ["LEGACY_TOKEN", sealSecret(runnerPub, "old_val")],
  ]);

  // 3. Build main model + strict workflow
  const workflowText = [
    "version: 1",
    "jobs:",
    "  deploy:",
    "    on: [push:main, pull_request]",
    "    paths: [app/**]",
    "    as: agent-prod",
    "    secrets_from: app/prod",
    "    run:",
    "      - ./scripts/deploy.sh",
    "    timeout_minutes: 15",
  ].join("\n");
  const makeRepoModel = (declaredSecrets: string[], caroleReadsProd = true) => {
    const files: Record<string, string> = {
      ".permissions": "version: 2\ngrants:\n  alice: admin\n  carole: read\n  agent-prod: read\n",
      ".org/identities.yaml": [
        "version: 3",
        "identities:",
        "  alice:\n    type: user\n    email: pending@example.test",
        "  carole:\n    type: user\n    sub: user_carole",
        "  agent-prod:\n    type: service\n    sub: mch_prod",
      ].join("\n"),
      "app/prod/.permissions": `version: 2\ninherit: false\ngrants:\n  alice: admin\n${caroleReadsProd ? "  carole: read\n" : ""}  agent-prod: read\nsecrets:\n  ci: [${declaredSecrets.join(", ")}]\n`,
    };
    return buildModel([{ path: "app", type: "dir" }, ...Object.keys(files).map((p) => ({ path: p, type: "file" as const }))], async (p) => files[p]);
  };

  // 4. Push:main + PR dispatch (with pr_number preserved) -> immediate push revocation removes LEGACY_TOKEN before GitHub cleanup!
  const modelAtDispatch = await makeRepoModel(["STRIPE_LIVE_KEY", "LEGACY_TOKEN"], true);
  const job = parseCiWorkflow("app/.gitfacet/ci.yaml", workflowText, "app").jobs.deploy;
  const nowMs = 1_760_000_000_000;
  // Pending members have no sub in the directory. Dispatch and claim both
  // need the current verified address, which is never stored in the run.
  let verified = true;
  const grantForCaller = async (model: typeof modelAtDispatch) => {
    const caller = await verifiedCiCaller("user_alice", "https://id.test", async () => ({
      rows: verified ? [{ email: "pending@example.test" }] : [],
    }));
    const trigger = directoryName(model.org, caller.sub, caller.emails, caller.iss);
    if (!trigger) throw new Error("unlisted");
    return fixtureGrant(model, job, "app", trigger, ["alice"]);
  };
  verified = false;
  await assert.rejects(() => grantForCaller(modelAtDispatch), /unlisted/);
  verified = true;
  const dispatched = authorizeDispatch({
    grant: await grantForCaller(modelAtDispatch),
    model: modelAtDispatch,
    job,
    workflowDir: "app",
    workspaceId: wsId,
    repoId,
    ref: "feat/release",
    upstreamHead: "e".repeat(40),
    triggerEvent: "pull_request",
    triggerIdentity: "alice",
    unmergedCommits: ["e".repeat(40)],
    branchPushers: [{ commit_sha: "e".repeat(40), pusher_identity: "alice" }],
    runner: { provider: "github_byo", repoName: prodRepo, org: "customer-ci", installationId: 1 },
    pr_number: 88,
    now: new Date(nowMs),
  });
  assert.equal(dispatched.dispatched, true);
  assert.doesNotMatch(JSON.stringify(dispatched.run), /pending@example/);
  assert.equal(dispatched.run.pr_number, 88);

  // Before claim, a Git push revokes LEGACY_TOKEN from main's .permissions (still present on GitHub!)
  const modelAfterRevocation = await makeRepoModel(["STRIPE_LIVE_KEY"], true);
  let storedRun: CiRun = dispatched.run;
  let storedCallbackHash = "";
  const oidcJwt = signOidc(privateKey, {
    iss: "https://token.actions.githubusercontent.com",
    aud: "gitfacet-ci",
    exp: Math.floor(nowMs / 1000) + 300,
    repository: `customer-ci/${prodRepo}`,
    workflow_ref: `customer-ci/${prodRepo}/.github/workflows/gitfacet-run.yml@refs/heads/main`,
    run_id: "7001",
  });
  const claimed = await claimCiJob({
    loadRun: async () => storedRun,
    loadMain: async () => ({
      grant: await grantForCaller(modelAfterRevocation),
      model: modelAfterRevocation,
      workflowText,
      workflowPath: "app/.gitfacet/ci.yaml",
      cloneUrl: "https://git.gitfacet.test/acme/app.git",
      upstreamRepo: "gitfacet-storage/r-0123456789abcdefghjkmnpqrs",
      machineId: "mch_prod",
    }),
    closeRefused: async () => { storedRun = { ...storedRun, status: "refused" }; },
    consume: async (_r, ghRunId, callbackHash) => {
      storedCallbackHash = callbackHash;
      storedRun = { ...storedRun, status: "running", github_run_id: ghRunId, started_at: new Date(nowMs) };
      return true;
    },
    mintJwt: async () => ({ token: "scoped_git_jwt" }),
    oidc: { jwks: async () => ({ keys: [jwk] }), now: () => nowMs },
    now: () => new Date(nowMs),
  }, { job_id: storedRun.job_id, oidc_token: oidcJwt });

  // Declaration-first revocation: LEGACY_TOKEN is excluded from allowlist immediately even while still in githubSecrets!
  assert.deepEqual(claimed.allowlist_json, ["STRIPE_LIVE_KEY"]);
  assert.equal(githubSecrets.has("LEGACY_TOKEN"), true);

  // 5. Job completes via callback and syncs Foundation 3 check_runs
  const checkRuns = new Map<string, { pr: number; conclusion: string }>();
  await callbackCiJob({
    loadRunningByHash: async (hash) => (hash === storedCallbackHash ? storedRun : null),
    complete: async (_r, conclusion, used) => {
      storedRun = { ...storedRun, status: "completed", conclusion, ci_minutes_used: used, ci_minutes_reserved: 0 };
      return true;
    },
    syncCheckRun: async (run, conclusion) => { checkRuns.set(run.job_id, { pr: run.pr_number!, conclusion }); },
    now: () => new Date(nowMs + 90_000),
  }, `Bearer ${claimed.callback_token}`, "success");
  assert.deepEqual(checkRuns.get(storedRun.job_id), { pr: 88, conclusion: "success" });

  // 6. Orphan grace-period reconciliation: revert inside grace window preserves secret, expiry removes it
  const orphans = new Map<string, OrphanRow>();
  const orphanBackend = {
    async listSecrets() { return [...githubSecrets.keys()]; },
    async deleteSecret(_t: { repoName: string }, name: string) { githubSecrets.delete(name); },
    async getOrphan(repo: string, digest: string) { return orphans.get(`${repo}:${digest}`) ?? null; },
    async recordOrphan(row: OrphanRow) { orphans.set(`${row.runnerRepo}:${row.nameDigest}`, row); },
    async clearOrphan(repo: string, digest: string) { orphans.delete(`${repo}:${digest}`); },
  };
  const target = { org: "customer-ci", installationId: 1, repoName: prodRepo };
  const day = 86_400_000;
  // Day 0: LEGACY_TOKEN marked orphaned, NOT deleted yet
  const sweep0 = await reconcileRunnerSecrets(orphanBackend, target, ["STRIPE_LIVE_KEY"], { now: nowMs, gracePeriodMs: 7 * day });
  assert.equal(sweep0.recorded, 1);
  assert.equal(sweep0.deleted, 0);
  assert.equal(githubSecrets.has("LEGACY_TOKEN"), true);
  // Day 3 revert restores declaration -> clears orphan mark without deleting GitHub value
  const sweepRevert = await reconcileRunnerSecrets(orphanBackend, target, ["STRIPE_LIVE_KEY", "LEGACY_TOKEN"], { now: nowMs + 3 * day, gracePeriodMs: 7 * day });
  assert.equal(sweepRevert.cleared, 1);
  assert.equal(githubSecrets.has("LEGACY_TOKEN"), true);
  // Re-orphaned and swept past 7-day grace window -> deleted from GitHub
  await reconcileRunnerSecrets(orphanBackend, target, ["STRIPE_LIVE_KEY"], { now: nowMs + 4 * day, gracePeriodMs: 7 * day });
  const sweepExpired = await reconcileRunnerSecrets(orphanBackend, target, ["STRIPE_LIVE_KEY"], { now: nowMs + 12 * day, gracePeriodMs: 7 * day });
  assert.equal(sweepExpired.deleted, 1);
  assert.equal(githubSecrets.has("LEGACY_TOKEN"), false);

  // 7. Live log proxy: Carole reads while authorized, gets opaque 404 with 0 GitHub calls after revocation
  let logCalls = 0;
  const runDeps = (model: Awaited<ReturnType<typeof makeRepoModel>>) => ({
    loadMain: async () => model,
    list: async () => [storedRun],
    get: async (id: string) => (id === storedRun.job_id ? storedRun : null),
    logs: async () => { logCalls += 1; return new TextEncoder().encode("deploy succeeded"); },
  });
  assert.equal((await listCiRuns(runDeps(modelAfterRevocation), "carole", storedRun.head_sha)).length, 1);
  assert.equal(new TextDecoder().decode(await getCiRunLogs(runDeps(modelAfterRevocation), "carole", storedRun.job_id)), "deploy succeeded");
  assert.equal(logCalls, 1);

  const modelCaroleRevoked = await makeRepoModel(["STRIPE_LIVE_KEY"], false);
  assert.equal((await listCiRuns(runDeps(modelCaroleRevoked), "carole", storedRun.head_sha)).length, 0);
  await assert.rejects(() => getCiRunLogs(runDeps(modelCaroleRevoked), "carole", storedRun.job_id), CiRunNotFound);
  assert.equal(logCalls, 1);
  assert.equal(createHash("sha256").update(claimed.callback_token).digest("hex"), storedCallbackHash);
});

// The HTTP gateway test ci_dispatch_and_claim_resolve_subjects_and_pending_members
// checks these exact caller/grant pairs against the repository in this fixture.
test("dispatch and claim use the gateway decision with or without a verified email", async t => {
  const contract = JSON.parse(readFileSync(new URL("../../server/crates/gateway/tests/fixtures/ci-callers.json", import.meta.url), "utf8"));
  const workflowPath = ".gitfacet/ci.yaml";
  const workflowText = contract.files[workflowPath];
  const job = parseCiWorkflow(workflowPath, workflowText).jobs.build;
  const model = await buildModel([], async () => { throw new Error("no local directory lookup"); });
  const workspaceId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const repoId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  const repoName = deriveNoSecretRunnerRepo(workspaceId, repoId);
  const now = new Date("2026-01-01T00:00:00Z");
  const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const key = { ...publicKey.export({ format: "jwk" }), kid: "e2e-k1", alg: "RS256", use: "sig" };
  resetCiOidcCacheForTests();
  const token = signOidc(privateKey, {
    iss: "https://token.actions.githubusercontent.com", aud: "gitfacet-ci", exp: now.getTime() / 1000 + 300,
    repository: `org/${repoName}`, workflow_ref: `org/${repoName}/.github/workflows/gitfacet-run.yml@refs/heads/main`, run_id: "7002",
  });
  assert.deepEqual(contract.cases.map(c => c.name), ["service", "bound", "pending_unverified", "pending_verified"]);
  for (const scenario of contract.cases) {
    await t.test(scenario.name, async () => {
      const decision = async (sub: string) => {
        const caller = await verifiedCiCaller(sub, "https://id.test", async () => ({
          rows: scenario.name === "pending_verified" ? [{ email: "pending@example.test" }] : [],
        }));
        assert.deepEqual(caller, scenario.caller);
        return scenario.grant;
      };
      const subject = scenario.caller.sub;
      const grant = await decision(subject);
      if (scenario.name === "pending_unverified") {
        assert.equal(grant, null);
        return;
      }
      assert.ok(grant);
      const { run, dispatched } = authorizeDispatch({
        grant, job, model, workflowDir: "", workspaceId, repoId, ref: "main", upstreamHead: "a".repeat(40),
        triggerEvent: "push:main", triggerIdentity: grant.trigger, runner: { provider: "github_byo", org: "org", repoName, installationId: 7 }, now,
      });
      assert.equal(dispatched, true);
      assert.equal(run.trigger_identity, grant.trigger);
      const claimed = await claimCiJob({
        loadRun: async () => run,
        loadMain: async () => ({
          grant: await decision(subject), model, workflowText, workflowPath, machineId: "mch_build",
          cloneUrl: "https://gateway.test/org/repo.git", upstreamRepo: "org/repo",
        }),
        closeRefused: async () => assert.fail("claim unexpectedly refused"),
        consume: async () => true,
        mintJwt: async machine => { assert.equal(machine, "mch_build"); return { token: "scoped" }; },
        oidc: { jwks: async () => ({ keys: [key] }) }, now: () => now,
      }, { job_id: run.job_id, oidc_token: token });
      assert.equal(claimed.token, "scoped");
    });
  }
});
