import test from "node:test";
import assert from "node:assert/strict";
import { deriveNoSecretRunnerRepo, deriveSecretRunnerRepo } from "./ci-runners.ts";
import { parseCiRunnerConfig } from "./github-ci-config.ts";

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
