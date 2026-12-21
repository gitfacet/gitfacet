import test from "node:test";
import assert from "node:assert/strict";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, ciBootstrapperWorkflow } from "./ci-runners.ts";
import { parseCiRunnerConfig } from "./github-ci-config.ts";
import { parse } from "yaml";
import { generateKeyPairSync } from "node:crypto";
import { createCiRunnerTokenProvider, isCiRunnerRepoName } from "./ci-runners.ts";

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
