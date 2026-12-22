import test from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { managedFlyAvailable, parseFlyCiConfig } from "./fly-ci-config.ts";
import { createFlyCiClient, deriveFlySecretApp, deriveFlyNoSecretApp, safeFlySecret } from "./fly-ci-runners.ts";
import { resolveRunnerTarget } from "./ci-provider.ts";
import { CiRunnerNotConfiguredError } from "./github-ci-config.ts";
import { RunnerRepoNotFoundError } from "./ci-runners.ts";
import { verifyFlyCiOidcToken, resetCiOidcCacheForTests } from "./ci-oidc.ts";
import { handleSecretsPublicKey, handleSecretsPut, type SecretServiceDeps } from "./ci-secrets-service.ts";
import { callbackCiJob, CiCallbackRefused } from "./ci-callback-service.ts";
import type { CiRun } from "./ci-dispatch.ts";

const env = { FLY_CI_ORG: "ci-test", FLY_API_TOKEN: "test", FLY_CI_RUNNER_IMAGE: "ghcr.io/gitfacet/runner:v2" };
const config = parseFlyCiConfig(env);
const app = deriveFlySecretApp("w", "r", "prod");

test("managed Fly is the default, with a complete verified workspace pair taking precedence", () => {
  const absent = { org: null, installation_id: null };
  assert.equal(config.mode, "fly");
  assert.equal(config.apiUrl, "https://api.machines.dev/v1");
  assert.equal(config.audience, "gitfacet-ci");
  assert.equal(parseFlyCiConfig({ ...env, FLY_CI_OIDC_AUDIENCE: " ", GITHUB_CI_OIDC_AUDIENCE: " ", GITFACET_CI_OIDC_AUDIENCE: " old " }).audience, "old");
  assert.equal(parseFlyCiConfig({ ...env, FLY_CI_OIDC_AUDIENCE: " fly " }).audience, "fly");
  for (const image of ["latest", "a/b:latest", "runner", "r:1 bad", "registry:5000/runner"]) {
    assert.throws(() => parseFlyCiConfig({ ...env, FLY_CI_RUNNER_IMAGE: image }));
  }
  assert.equal(parseFlyCiConfig({ ...env, FLY_CI_RUNNER_IMAGE: "r/f@sha256:" + "a".repeat(64) }).mode, "fly");
  assert.throws(() => parseFlyCiConfig({ FLY_CI_MODE: "mock", NODE_ENV: "production" }));
  assert.throws(() => parseFlyCiConfig({ ...env, FLY_CI_ORG: "../bad" }));
  assert.throws(() => parseFlyCiConfig({ ...env, FLY_CI_API_URL: "http://example.test" }));
  assert.throws(() => resolveRunnerTarget("w", "r", "", absent, { GITHUB_CI_ORG: "shared", GITHUB_CI_INSTALLATION_ID: "7" }), CiRunnerNotConfiguredError);
  assert.throws(() => resolveRunnerTarget("w", "r", "", { ...absent, org: "acme" }, env), CiRunnerNotConfiguredError);
  assert.equal(resolveRunnerTarget("w", "r", "", absent, { FLY_CI_MODE: "mock" }).provider, "mock");
  assert.equal(resolveRunnerTarget("w", "r", "prod", absent, env).repoName, app);
  assert.equal(resolveRunnerTarget("w", "r", "", absent, env).repoName, deriveFlyNoSecretApp("w", "r"));
  const byo = resolveRunnerTarget("w", "r", "", { org: "acme", installation_id: "7" }, { ...env, GITHUB_CI_MODE: "mock" });
  assert.equal(byo.provider, "github_byo");
  assert.equal(byo.installationId, 7);
  for (const [actual, bytes] of [[app, "secret\0w\0r\0prod"], [deriveFlyNoSecretApp("w", "r"), "nosecret\0w\0r"]]) {
    assert.equal(actual, "gfct-ci-" + createHash("sha256").update(bytes).digest("hex").slice(0, 24));
  }
});

test("settings show managed CI as unavailable for disabled or invalid Fly configurations", () => {
  assert.equal(managedFlyAvailable(env), true);
  assert.equal(managedFlyAvailable({ FLY_CI_MODE: "mock" }), true);
  assert.equal(managedFlyAvailable({}), false);
  for (const invalid of [
    { FLY_CI_MODE: "fly", FLY_CI_ORG: "incomplete" },
    { ...env, FLY_CI_RUNNER_IMAGE: "runner:latest" },
    { ...env, FLY_CI_API_URL: "invalid" },
    { FLY_CI_MODE: "mock", NODE_ENV: "production" },
  ]) {
    assert.equal(managedFlyAvailable(invalid), false);
    assert.throws(() => parseFlyCiConfig(invalid));
  }
});

test("Fly reserves runner and transport variables before depositing or launching", async () => {
  const client = createFlyCiClient({ ...config, fetch: async () => assert.fail("unexpected Fly request") });
  assert.equal(safeFlySecret("CI_DEPLOY_TOKEN"), true);
  for (const name of [
    "GITFACET_CI_URL", "GITFACET_JOB_ID", "GITFACET_OIDC_AUDIENCE", "GITHUB_TOKEN",
    "FLY_API_SOCKET", "FLY_APP_NAME", "FLY_MACHINE_ID", "FLY_REGION", "FLY_CUSTOM",
    "HOME", "PATH", "PWD", "OLDPWD", "SHLVL", "CI", "BASH_ENV", "LD_PRELOAD", "SHELLOPTS",
    "GIT_CONFIG", "CURL_HOME", "HTTPS_PROXY", "CALLBACK_TOKEN", "lowercase",
  ]) {
    assert.equal(safeFlySecret(name), false, name);
    await assert.rejects(client.setSecret(app, name, "value"), /Reserved/);
    await assert.rejects(client.launchMachine(app, {
      jobId: "job", noSecret: false, allowlist: ["TOKEN", name],
      ciUrl: "https://ci.test", image: config.image, audience: config.audience,
    }), /Reserved/);
  }
});

test("Fly verifies conflicting app ownership, requests metadata only and never injects secrets for no-secret jobs", async () => {
  let owned = false, missing = true, id = "";
  let guest = { cpu_kind: "shared", cpus: 2, memory_mb: 2048 };
  const client = createFlyCiClient({ ...config, region: "fra", async fetch(url, init) {
    const path = String(url).slice(config.apiUrl.length);
    assert.equal(init?.redirect, "error");
    assert.equal(init?.cache, "no-store");
    assert.equal(new Headers(init?.headers).get("Authorization"), "Bearer test");
    const body = init?.body && JSON.parse(String(init.body));
    if (path === "/apps") return new Response(null, { status: 409 });
    if (path === "/apps/" + app) return Response.json({ organization: { slug: owned ? config.org : "wrong" } });
    if (path === "/apps/" + app + "/secrets") {
      return missing ? new Response(null, { status: 404 }) : Response.json({ secrets: [{ name: "TOKEN", digest: "ignored" }] });
    }
    if (path === "/apps/" + app + "/secrets/TOKEN") {
      if (init?.method === "DELETE") return Response.json({ version: 13 });
      assert.equal(init?.method, "POST");
      assert.deepEqual(body, { value: "first\nsecond" });
      return Response.json({ version: 12, value: "ignored" });
    }
    if (path === "/apps/" + app + "/secrets/EMPTY_DELETE" && init?.method === "DELETE") {
      return new Response(null, { status: 204 });
    }
    assert.equal(path, "/apps/" + app + "/machines");
    assert.equal(body.skip_secrets, true);
    assert.equal(body.min_secrets_version, 12);
    assert.equal(body.region, "fra");
    assert.deepEqual(body.config.processes, [{ name: "ci", ignore_app_secrets: true, secrets: [] }]);
    assert.deepEqual(body.config.guest, guest);
    return Response.json({ id });
  } });
  await assert.rejects(client.ensureApp(app, config.org), /ownership/);
  owned = true;
  await client.ensureApp(app, config.org);
  await assert.rejects(client.listSecrets(app), RunnerRepoNotFoundError);
  missing = false;
  assert.deepEqual(await client.listSecrets(app), ["TOKEN"]);
  assert.deepEqual(await client.setSecret(app, "TOKEN", "first\nsecond"), { version: 12 });
  assert.deepEqual(await client.deleteSecret(app, "TOKEN"), { version: 13 });
  assert.deepEqual(await client.deleteSecret(app, "EMPTY_DELETE"), {});
  const input = { jobId: "job", noSecret: true, allowlist: ["TOKEN"], minSecretsVersion: 12, ciUrl: "https://ci.test", image: config.image, audience: config.audience };
  await assert.rejects(client.launchMachine(app, input), /machine ID/);
  id = "machine";
  assert.deepEqual(await client.launchMachine(app, input), { machineId: id });
  await client.launchMachine(app, { ...input, size: "managed:small" });
  guest = { cpu_kind: "performance", cpus: 4, memory_mb: 8192 };
  await client.launchMachine(app, { ...input, size: "managed:medium" });
  guest = { cpu_kind: "performance", cpus: 8, memory_mb: 16384 };
  await client.launchMachine(app, { ...input, size: "managed:large" });
  await assert.rejects(client.launchMachine(app, { ...input, noSecret: false, allowlist: ["BASH_ENV"] }), /Reserved/);
});

test("Fly OIDC scopes keys by org and enforces JWT signature, time, audience, app and machine", async () => {
  resetCiOidcCacheForTests();
  const keys = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const expected = { org: config.org, app_name: app, machine_id: "m1", audience: "aud", now: 999 };
  const issuer = "https://oidc.fly.io/" + config.org;
  const claims = { app_name: app, machine_id: "m1", iss: issuer, aud: "aud", exp: 1000, nbf: 998 };
  let kid = "first", calls = 0, clock = 0;
  const jwt = (override = {}) => {
    const raw = [{ alg: "ES256", kid }, { ...claims, ...override }].map(p => Buffer.from(JSON.stringify(p)).toString("base64url")).join(".");
    return raw + "." + sign("sha256", Buffer.from(raw), { key: keys.privateKey, dsaEncoding: "ieee-p1363" }).toString("base64url");
  };
  const opts = { now: () => clock, fetch: async (url: string) => {
    assert.equal(url, issuer + "/.well-known/jwks.json");
    calls++;
    return Response.json({ keys: [{ ...keys.publicKey.export({ format: "jwk" }), alg: "ES256", kid }] });
  } };
  await assert.rejects(verifyFlyCiOidcToken(jwt(), { ...expected, org: "../bad" }, opts));
  assert.equal(calls, 0);
  await verifyFlyCiOidcToken(jwt(), expected, opts);
  for (const override of [{ app_name: "other" }, { machine_id: "m2" }, { machine_id: undefined }, { exp: 999 }, { nbf: 1000 }, { iss: issuer + "/" }, { aud: ["aud"] }]) {
    await assert.rejects(verifyFlyCiOidcToken(jwt(override), expected, opts));
  }
  await assert.rejects(verifyFlyCiOidcToken(jwt().slice(0, -5) + "bad", expected, opts));
  assert.equal(calls, 1);
  kid = "second";
  await verifyFlyCiOidcToken(jwt(), expected, opts);
  assert.equal(calls, 2);
  clock += 300000;
  await verifyFlyCiOidcToken(jwt(), expected, opts);
  assert.equal(calls, 3);
});

test("secret mode is server-selected, strictly shaped and never echoed", async () => {
  for (const mode of ["fly_vault", "sealed_box"] as const) {
    const ctx = { folder: "prod", target: {}, repoId: "r", names: ["TOKEN"], mode };
    const calls: string[] = [];
    const key = { key_id: "1", public_key: "key" };
    const deps: SecretServiceDeps = {
      authorize: async () => ctx, commit: async () => assert.fail(),
      runner: {
        async provision() {}, async list() { return []; }, async remove() {},
        async publicKey() { assert.equal(mode, "sealed_box"); return key; },
        async putFly(_, __, value) { calls.push(value); },
        async put(_, __, encrypted) { calls.push(encrypted); },
      },
    };
    const url = "https://ci.test";
    const result = await handleSecretsPublicKey(new Request(url), ctx, deps);
    assert.deepEqual(await result.json(), mode === "fly_vault" ? { mode } : { mode, ...key });
    const fly = { value: "example\nvalue" }, byo = { key_id: "1", encrypted_value: "sealed" };
    for (const payload of [fly, byo, { ...fly, ...byo }]) {
      const response = await handleSecretsPut(new Request(url, { method: "PUT", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ folder: ctx.folder, name: "TOKEN", ...payload }) }), deps);
      assert.equal(response.status, payload === (mode === "fly_vault" ? fly : byo) ? 200 : 400);
      assert.equal(response.headers.get("Cache-Control"), "no-store");
      assert.doesNotMatch(await response.text(), /example|sealed/);
    }
    assert.deepEqual(calls, [mode === "fly_vault" ? fly.value : byo.encrypted_value]);
  }
});

test("callbacks bound UTF-8 logs by bytes and reject BYO log uploads", async () => {
  let provider = "github_byo";
  let completed = 0;
  const deps = {
    loadRunningByHash: async () => ({ status: "running", started_at: new Date(), timeout_minutes: 1, runner_provider: provider } as CiRun),
    complete: async () => { completed++; return true; },
  };
  const submit = (logs: string) => callbackCiJob(deps, "Bearer token", "failure", logs);
  await assert.rejects(submit("text"), CiCallbackRefused);
  provider = "fly";
  await assert.rejects(submit("é".repeat(524289)), CiCallbackRefused);
  await submit("é".repeat(524288));
  assert.equal(completed, 1);
});
