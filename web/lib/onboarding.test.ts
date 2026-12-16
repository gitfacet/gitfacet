// Onboarding: the current step is derived from data, and required steps can't be skipped.
import { test } from "node:test";
import assert from "node:assert/strict";
import { onboarding, type OnboardingFacts } from "./onboarding.ts";

const base: OnboardingFacts = { hasOrg: false, installations: 0, enabledRepos: 0, teamSize: 0 };

test("resumes at the first unfinished step", () => {
  assert.equal(onboarding(base).current, "workspace");
  assert.equal(onboarding({ ...base, hasOrg: true, teamSize: 1 }).current, "github");
  assert.equal(onboarding({ ...base, hasOrg: true, installations: 1, teamSize: 1 }).current, "repos");
  assert.equal(onboarding({ hasOrg: true, installations: 1, enabledRepos: 2, teamSize: 1 }).current, "team");
  assert.equal(onboarding({ hasOrg: true, installations: 1, enabledRepos: 2, teamSize: 3 }).current, "done");
});

test("a requested step is honoured only when reachable", () => {
  const f = { ...base, hasOrg: true, teamSize: 1 };
  assert.equal(onboarding(f, "repos").current, "github");
  assert.equal(onboarding(f, "done").current, "github");
  assert.equal(onboarding(f, "nope").current, "github");
  const ready = { hasOrg: true, installations: 1, enabledRepos: 1, teamSize: 1 };
  assert.equal(onboarding(ready, "done").current, "done");
  assert.equal(onboarding(ready, "github").current, "github");
});

test("statuses: done, current, upcoming", () => {
  const { steps } = onboarding({ hasOrg: true, installations: 1, enabledRepos: 0, teamSize: 1 });
  assert.deepEqual(
    steps.map((s) => [s.id, s.status, s.reachable]),
    [
      ["workspace", "done", true],
      ["github", "done", true],
      ["repos", "current", true],
      ["team", "upcoming", false],
      ["done", "upcoming", false],
    ],
  );
});

test("back from a GitHub install whose chosen repositories are already enabled: the GitHub step, not Team", () => {
  const facts = { hasOrg: true, installations: 1, enabledRepos: 1, teamSize: 1 };
  assert.equal(onboarding(facts).current, "team");
  assert.equal(onboarding(facts, "github").current, "github");
});
