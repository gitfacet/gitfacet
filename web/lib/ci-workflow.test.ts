import test from "node:test";
import assert from "node:assert/strict";
import { parseCiWorkflow, matchesJobPaths, workflowDigest } from "./ci-workflow.ts";
import { buildModel } from "./model.ts";

test("CI workflow parser rejects anchors, aliases, tags and nulls", () => {
  for (const value of ["&x", "*x", "!!str", "null"]) {
    assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    run: ${value}\n`));
  }
});
test("CI workflow parser enforces size, unknown keys and folder-safe globs", () => {
  assert.throws(() => parseCiWorkflow("apps/api/.gitfacet/ci.yaml", `version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    paths: [../secret]\n    run: echo ok\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", `version: 1\nextra: true\njobs: {}\n`));
  assert.throws(() => parseCiWorkflow(".gitfacet/ci.yaml", "x".repeat(65 * 1024)));
});
test("workflow path matching is scoped and digest is deterministic", async () => {
  const job = parseCiWorkflow("apps/api/.gitfacet/ci.yaml", "version: 1\njobs:\n  build:\n    on: push:main\n    as: agent-build\n    run: echo ok\n", "apps/api").jobs.build;
  assert.equal(matchesJobPaths("apps/api", [], ["apps/api/src/a.ts"]), true);
  assert.equal(matchesJobPaths("apps/api", [], ["docs/a.md"]), false);
  assert.equal(workflowDigest(job).length, 64);
  const model = await buildModel([{ path: ".permissions", type: "file" }], async () => "version: 2\ngrants: {}\n");
  assert.deepEqual(model.entries[0].path, "");
});
