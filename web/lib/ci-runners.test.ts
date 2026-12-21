import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, ciBootstrapperWorkflow } from "./ci-runners.ts";
import { parseCiRunnerConfig } from "./github-ci-config.ts";
import { parse } from "yaml";
import { generateKeyPairSync } from "node:crypto";
import { createCiRunnerClient, createCiRunnerTokenProvider, isCiRunnerRepoName, RunnerRepoNotFoundError, StaleCiPublicKeyError } from "./ci-runners.ts";
import { InstallationMutationQueue, StorageValidationError } from "./github-storage.ts";

test("runner derivation matches the ACL byte encoding", () => {
  assert.equal(deriveSecretRunnerRepo("w", "r", "app/prod"), "ci-7e2b51637fdb0e6ce30f91d3");
  assert.equal(deriveNoSecretRunnerRepo("w", "r"), "ci-0eb36e8e5fdb5b6b9acf1617");
  assert.equal(deriveSecretRunnerRepo("w", "r", "__nosecrets__"), deriveSecretRunnerRepo("w", "r", "__nosecrets__"));
  assert.notEqual(deriveSecretRunnerRepo("w", "r", "__nosecrets__"), deriveNoSecretRunnerRepo("w", "r"));
});

test("CI configuration is independent and refuses production mock mode", () => {
  assert.equal(parseCiRunnerConfig({ GITHUB_CI_MODE: "disabled" }).org, "gitfacet-runners");
  assert.throws(() => parseCiRunnerConfig({ NODE_ENV: "production", GITHUB_CI_MODE: "mock" }), /production/);
});

test("bootstrapper is valid strict workflow YAML and emits structured outputs", () => {
  const workflow = ciBootstrapperWorkflow({ ciUrl: "https://ci.example.test", gatewayUrl: "https://git.example.test" });
  const parsed = parse(workflow) as Record<string, unknown>;
  assert.deepEqual(parsed.permissions, { "id-token": "write" });
  assert.deepEqual(parsed.env, { GITFACET_CI_URL: "${{ vars.GITFACET_CI_URL }}", GITFACET_GATEWAY_URL: "${{ vars.GITFACET_GATEWAY_URL }}" });
  assert.match(workflow, /jq -er '\.token'/);
  assert.match(workflow, />> "\$\{GITHUB_OUTPUT\}"/);
  const noSecret = ciBootstrapperWorkflow({ noSecret: true });
  assert.doesNotThrow(() => parse(noSecret));
  assert.match(noSecret, /ACTIONS_CACHE_URL: ''/);
  assert.doesNotMatch(noSecret, /ALL_SECRETS|allowed_secrets|GITHUB_ENV/);
  const [, execStep = ""] = workflow.split("- name: Execute pinned commands");
  assert.doesNotMatch(execStep, /ALL_SECRETS|toJSON\(secrets\)/);
  assert.match(workflow, /set -euo pipefail/);
  assert.doesNotMatch(readFileSync(new URL("./ci-runners.ts", import.meta.url), "utf8"), /node:child_process/);
  for (const source of [workflow, noSecret]) {
    const scripts: string[] = [];
    const lines = source.split("\n");
    for (let i = 0; i < lines.length; i++) {
      if (!/^\s+run:\s*\|\s*$/.test(lines[i])) continue;
      const body: string[] = [];
      for (i += 1; i < lines.length && /^\s{10}/.test(lines[i]); i++) body.push(lines[i].slice(10));
      i -= 1;
      scripts.push(body.join("\n"));
    }
    assert.ok(scripts.length >= 3, `expected at least 3 run script blocks, got ${scripts.length}`);
    assert.ok(scripts.some((script) => script.includes("set -euo pipefail")));
    for (const script of scripts) assert.equal(spawnSync("bash", ["-n"], { input: script }).status, 0);
  }
});

test("CI token provider scopes ci runner names and permissions", async () => {
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const bodies: Record<string, unknown>[] = [];
  const provider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async (_url, init) => {
      bodies.push(JSON.parse(String(init?.body)));
      return Response.json({ token: "ghs_ci", expires_at: new Date(Date.now() + 3_600_000).toISOString() });
    },
  });
  const target = { installationId: 7, storageRepoName: "ci-0123456789abcdef01234567" };
  assert.equal(isCiRunnerRepoName(target.storageRepoName), true);
  assert.equal(isCiRunnerRepoName("r-0123456789abcdef0123456789"), false);
  await provider.repoWriteToken(target);
  assert.deepEqual(bodies[0], { repositories: [target.storageRepoName], permissions: { contents: "write", workflows: "write", secrets: "write", actions: "write", variables: "write", metadata: "read" } });
  await provider.repoAdminToken?.(target);
  assert.deepEqual(bodies[1], { repositories: [target.storageRepoName], permissions: { administration: "write", metadata: "read" } });
  await assert.rejects(() => provider.repoReadToken({ ...target, storageRepoName: "bad" }));
});

test("CI token 422 distinguishes missing runner repository from permission errors", async () => {
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const target = { installationId: 7, storageRepoName: "ci-0123456789abcdef01234567" };

  const missingProvider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async () =>
      new Response(JSON.stringify({ message: "There is at least one repository that does not exist" }), {
        status: 422,
        headers: { "content-type": "application/json" },
      }),
  });
  await assert.rejects(() => missingProvider.repoReadToken(target), RunnerRepoNotFoundError);

  const permProvider = createCiRunnerTokenProvider({
    appId: "ci-app",
    privateKey: () => privateKey,
    fetch: async () =>
      new Response(JSON.stringify({ message: "The permissions requested are not granted to this installation." }), {
        status: 422,
        headers: { "content-type": "application/json" },
      }),
  });
  await assert.rejects(() => permProvider.repoReadToken(target), StorageValidationError);
});

test("real CI runner client maps 422 after key rotation to StaleCiPublicKeyError", async () => {
  const token = { token: "ghs_test", expires_at: new Date(Date.now() + 3_600_000).toISOString(), expiresAt: new Date(Date.now() + 3_600_000).toISOString() };
  const tokens = {
    repoWriteToken: async () => token,
    repoReadToken: async () => token,
    repoAdminToken: async () => token,
    adminProvisionToken: async () => token,
  };
  const target = { org: "gitfacet-runners", installationId: 7, repoName: "ci-0123456789abcdef01234567" };
  let activeKeyId = "key-2";
  const client = createCiRunnerClient({
    tokens,
    queue: new InstallationMutationQueue({ minIntervalMs: 0 }),
    maxRetries: 0,
    fetch: async (url, init) => {
      const targetUrl = String(url);
      if (init?.method === "PUT" && targetUrl.endsWith("/actions/secrets/API_KEY")) {
        return new Response(JSON.stringify({ message: "Invalid key_id" }), { status: 422, headers: { "content-type": "application/json" } });
      }
      if (targetUrl.endsWith("/actions/secrets/public-key")) {
        return Response.json({ key_id: activeKeyId, key: Buffer.from(new Uint8Array(32)).toString("base64") });
      }
      return new Response("unexpected", { status: 500 });
    },
  });

  await assert.rejects(() => client.putSecret(target, "API_KEY", "cipher", "key-1"), StaleCiPublicKeyError);

  activeKeyId = "key-1";
  await assert.rejects(() => client.putSecret(target, "API_KEY", "cipher", "key-1"), StorageValidationError);
});

test("runner dispatch uses only main ref and job_id input, and logs enforce byte caps", async () => {
  const requests: Request[] = [];
  const tokens = { async repoWriteToken() { return { token: "token", expires_at: new Date(Date.now() + 60_000).toISOString() }; }, async repoReadToken() { return { token: "token", expires_at: new Date(Date.now() + 60_000).toISOString() }; } } as any;
  const client = createCiRunnerClient({ tokens, fetch: async (url, init) => { requests.push(new Request(url, init)); if (String(url).includes("logs")) return new Response(new Uint8Array([1, 2, 3])); return new Response(null, { status: 204 }); } });
  const target = { org: "acme", repoName: "ci-0123456789abcdef01234567", installationId: 1 };
  await client.dispatchWorkflow(target, "01AR3NDEKTSV4RRFFQ69G5FAVX");
  assert.deepEqual(await requests[0].json(), { ref: "main", inputs: { job_id: "01AR3NDEKTSV4RRFFQ69G5FAVX" } });
  await assert.rejects(() => client.fetchRunLogs(target, 1, 2), /too large/);
});
