import test from "node:test";
import assert from "node:assert/strict";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo, ciBootstrapperWorkflow } from "./ci-runners.ts";
import { parseCiRunnerConfig } from "./github-ci-config.ts";
import { parse } from "yaml";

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
