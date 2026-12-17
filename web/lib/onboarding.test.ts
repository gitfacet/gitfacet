import { test } from "node:test";
import assert from "node:assert/strict";
import { onboarding, type OnboardingFacts } from "./onboarding.ts";

const base: OnboardingFacts = { hasOrg: false, hasReadyRepo: false, teamSize: 0 };

test("resumes at the first unfinished step", () => {
  assert.equal(onboarding(base).current, "workspace");
  assert.equal(onboarding({ ...base, hasOrg: true }).current, "team");
  assert.equal(onboarding({ ...base, hasOrg: true, teamSize: 2 }).current, "done");
});

test("team and done are reachable once a workspace exists", () => {
  const facts = { ...base, hasOrg: true, hasReadyRepo: false, teamSize: 1 };
  assert.equal(onboarding(facts, "team").current, "team");
  assert.equal(onboarding(facts, "done").current, "done");
  assert.equal(onboarding(base, "done").current, "workspace");
});

test("statuses and reachability", () => {
  const { steps } = onboarding({ ...base, hasOrg: true, teamSize: 1 });
  assert.deepEqual(steps.map((s) => [s.id, s.status, s.reachable]), [
    ["workspace", "done", true],
    ["team", "current", true],
    ["done", "upcoming", true],
  ]);
});

test("requested done can be used while provisioning is pending", () => {
  const facts = { ...base, hasOrg: true, hasReadyRepo: false, teamSize: 1 };
  assert.equal(onboarding(facts, "done").current, "done");
});
