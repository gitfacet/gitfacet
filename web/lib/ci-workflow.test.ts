import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { safeJobEnvName } from "./ci-secret-policy.ts";
import { jobRunsOn, managedSize, validImage, foldersReadableBy, matchesJobPaths, parseCiWorkflow, workflowDigest, workflowDir } from "./ci-workflow.ts";
import { buildModel } from "./model.ts";

test("CI workflow parser rejects anchors, aliases, tags and nulls", () => {
  for (const value of ["&x", "*x", "!!str", "null"]) {
    assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    run: ${value}\n`));
  }
});

test("CI workflow parser enforces size, unknown keys, folder-safe globs, service identity and timeout bounds", () => {
  assert.throws(() => parseCiWorkflow("apps/api/.gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    paths: [../secret]\n    run: echo ok\n`));
  assert.throws(() => parseCiWorkflow("apps/api/.gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    paths: [other/**]\n    run: echo ok\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\nextra: true\njobs: {}\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: alice\n    run: echo ok\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    timeout_minutes: 61\n    run: echo ok\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", "x".repeat(65 * 1024)));
  assert.equal(workflowDir(".gitfacet/ci.yaml"), "");
  assert.equal(workflowDir("apps/api/.gitfacet/ci.yaml"), "apps/api");
  assert.equal(workflowDir(".org/.gitfacet/ci.yaml"), null);
  assert.equal(workflowDir(".org/sub/.gitfacet/ci.yaml"), null);
});

test("workflowDigest matches Rust acl::workflow::workflow_digest byte-for-byte", () => {
  const job = parseCiWorkflow(
    "app/.gitfacet/ci.yaml",
    [
      "version: 1",
      "jobs:",
      "  deploy:",
      "    on: [push:main, pull_request]",
      "    paths: [app/**]",
      "    as: agent-deploy",
      "    secrets_from: app/prod",
      "    run:",
      "      - ./scripts/deploy.sh",
      "    timeout_minutes: 20",
    ].join("\n"),
    "app",
  ).jobs.deploy;

  // Exact byte layout from server/crates/acl/src/workflow.rs::workflow_digest
  const expected = createHash("sha256")
    .update(
      "gitfacet.workflow.v1\0" +
        "on\0push:main\0pull_request\0" +
        "paths\0app/**\0" +
        "run\0./scripts/deploy.sh\0" +
        "as\0agent-deploy\0" +
        "secrets_from\x00app/prod\x00" +
        "timeout_minutes\x00" + "20",
      "utf8",
    )
    .digest("hex");

  assert.equal(workflowDigest(job), expected);
});

test("workflow v2 vectors match Rust acl::workflow", () => {
  // Also read by server/crates/acl/src/workflow.rs.
  const vectors = JSON.parse(readFileSync(new URL("../../server/crates/acl/testdata/workflow-v2.json", import.meta.url), "utf8")) as {
    digests: { fields: string; digest: string }[]; rejected: string[]; images: string[]; rejected_images: string[]; rejected_env_names: string[];
  };
  const parse = (fields: string) => parseCiWorkflow("app/.gitfacet/ci.yaml",
    `version: 1\njobs:\n  deploy: {on: push:main, as: agent-deploy, run: [./deploy.sh], ${fields}}\n`, "app").jobs.deploy;
  for (const { fields, digest } of vectors.digests) assert.equal(workflowDigest(parse(fields)), digest, fields);
  for (const fields of vectors.rejected) assert.throws(() => parse(fields), fields);
  for (const image of vectors.images) assert.ok(validImage(image), image);
  for (const image of vectors.rejected_images) assert.ok(!validImage(image), JSON.stringify(image));
  for (const name of vectors.rejected_env_names) assert.ok(!safeJobEnvName(name), name);

  const entries = (n: number) => `env: {${Array.from({ length: n }, (_, i) => `V${i}: x`).join(", ")}}`;
  assert.equal(Object.keys(parse(entries(50)).env!).length, 50);
  assert.throws(() => parse(entries(51)));
  assert.doesNotThrow(() => parse(`env: {A: ${"x".repeat(4096)}}`));
  assert.throws(() => parse(`env: {A: ${"x".repeat(4097)}}`));
  assert.deepEqual(jobRunsOn(parse("timeout_minutes: 15")), ["managed:small"]);
  assert.equal(managedSize(parse("runs_on: managed:large")), "managed:large");
  assert.equal(managedSize(parse("runs_on: [linux, gpu]")), null);
});

test("matchesJobPaths scopes subfolder workflows and evaluates globs", () => {
  assert.equal(matchesJobPaths("", [], ["anything/file.txt"]), true);
  assert.equal(matchesJobPaths("apps/api", [], ["apps/api/src/a.ts"]), true);
  assert.equal(matchesJobPaths("apps/api", [], ["docs/a.md"]), false);
  assert.equal(matchesJobPaths("apps/api", [], []), false);
  assert.equal(matchesJobPaths("apps/api", ["apps/api/**/*.ts"], ["apps/api/src/deep/index.ts"]), true);
  assert.equal(matchesJobPaths("apps/api", ["apps/api/*.ts"], ["apps/api/src/index.ts"]), false);
});

test("foldersReadableBy includes every readable folder including closed secrets_from", async () => {
  const files: Record<string, string> = {
    ".permissions": "version: 2\ngrants:\n  alice: admin\n  bob: write\n  agent-deploy: read\n",
    ".org/identities.yaml": "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n  bob:\n    type: user\n    sub: user_bob\n  agent-deploy:\n    type: service\n    sub: mch_deploy\n",
    "app/prod/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-deploy: read\nsecrets:\n  ci: [STRIPE_LIVE_KEY]\n",
    "finance/.permissions": "version: 2\ninherit: false\ngrants:\n  alice: admin\n",
  };
  const model = await buildModel(
    Object.keys(files).map((path) => ({ path, type: "file" as const })),
    async (path) => files[path],
  );
  assert.deepEqual(foldersReadableBy(model, "agent-deploy"), ["", "app/prod"]);
  assert.deepEqual(foldersReadableBy(model, "bob"), [""]);
  assert.deepEqual(foldersReadableBy(model, "alice"), ["", "app/prod", "finance"]);
});
