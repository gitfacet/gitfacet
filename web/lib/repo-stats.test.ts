import assert from "node:assert/strict";
import { test } from "node:test";
import { repoStats, type RepoStatsDeps } from "./repo-stats.ts";
import type { TeamDirectory } from "./team-directory.ts";

const directory = (legacy = false) =>
  ({
    kind: "ok",
    identities: [{ name: "ada", type: "user" }, { name: "bob", type: "user" }, { name: "deploy", type: "service" }],
    services: [],
    me: "ada",
    superAdmin: true,
    legacy,
  }) as unknown as TeamDirectory;

const deps = (over: Partial<RepoStatsDeps> = {}): RepoStatsDeps => ({
  hasOpenPulls: async () => true,
  countReadablePulls: async () => 3,
  directory: async () => directory(),
  ...over,
});

test("counts readable open pull requests and people, without service accounts", async () => {
  assert.deepEqual(await repoStats(deps()), { openPulls: 3, people: { count: 2, path: ".org/identities.yaml" } });
});

test("a caller without rights learns nothing, not even that pull requests exist", async () => {
  for (const kind of ["hidden", "unlisted", "error"] as const) {
    const denied = await repoStats(deps({ countReadablePulls: async () => 0, directory: async () => ({ kind }) }));
    const absent = await repoStats(deps({ hasOpenPulls: async () => false, directory: async () => ({ kind }) }));
    assert.deepEqual(denied, { openPulls: 0, people: null });
    assert.deepEqual(denied, absent);
  }
});

test("the gateway isn't asked about pull requests when none is open", async () => {
  const stats = await repoStats(deps({ hasOpenPulls: async () => false, countReadablePulls: () => assert.fail("asked") }));
  assert.equal(stats.openPulls, 0);
});

test("a failure leaves its number out and keeps the other", async () => {
  const failed: string[] = [];
  const onError = (what: string) => void failed.push(what);
  const down = () => Promise.reject(new Error("gateway down"));
  assert.deepEqual(await repoStats(deps({ countReadablePulls: down, onError })), { openPulls: 0, people: { count: 2, path: ".org/identities.yaml" } });
  assert.deepEqual(await repoStats(deps({ directory: down, onError })), { openPulls: 3, people: null });
  assert.deepEqual(failed, ["pulls", "people"]);
});
