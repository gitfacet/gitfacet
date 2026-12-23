import assert from "node:assert/strict";
import test from "node:test";
import { ciRunnerCopy, ciSecretsCopy } from "./ci-runner-copy.ts";

for (const disabled of [false, true]) {
  test(`managed runner copy stays unchanged with GitHub disabled=${disabled}`, () => {
    assert.deepEqual(ciRunnerCopy(true, disabled), {
      description: "Each managed job runs in a fresh Fly microVM. Optionally connect your own GitHub organization for Actions billing. Its administrators can access runner workflows and logs. External pools run jobs on your own machines.",
      empty: "Managed Fly Machines (default)",
      installationHelp: "Switching providers leaves existing secrets behind. Deposit them again on the new provider.",
      clear: "Use managed Fly Machines",
    });
  });

  test(`BYO runner copy with GitHub disabled=${disabled}`, () => {
    const copy = ciRunnerCopy(false, disabled);
    assert.equal(copy.empty, disabled ? "No CI runner configured." :
      "No CI runner configured. Connect a GitHub runner organization below, or add an external pool, to run CI jobs.");
    assert.doesNotMatch(Object.values(copy).join(" "), /fly|managed|default|switching providers/i);
    assert.match(copy.description, /GitHub Actions.*organization you own.*your own machines through external pools.*bills that organization.*administrators can access runner workflows and logs/);
    assert.match(copy.installationHelp, /Changing or clearing.*leaves existing secrets.*previous organization.*Deposit them again/);
    assert.equal(copy.clear, "Clear runner");
  });
}

test("secrets copy promises browser encryption without exception only when managed Fly is unavailable", () => {
  const github = ciSecretsCopy(false);
  assert.doesNotMatch(github, /fly|managed|byo|default/i);
  assert.match(github, /encrypted in your browser before they leave it.*cannot be read back/);

  const managed = ciSecretsCopy(true);
  assert.match(managed, /managed Fly runners pass through GitFacet in memory over TLS/);
  assert.match(managed, /external pools and for your own GitHub runner organization are encrypted in your browser/);
  assert.doesNotMatch(managed, /byo|before they leave it/i);
});
