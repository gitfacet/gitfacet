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
  countReadablePulls: async () => 3,
  directory: async () => directory(),
  ...over,
});

test("counts readable open pull requests and people, without service accounts", async () => {
  assert.deepEqual(await repoStats(deps()), { openPulls: 3, people: { count: 2, path: ".org/identities.yaml" } });
});

test("someone who isn't in the repository gets nothing, and pull requests aren't looked up", async () => {
  const stats = await repoStats(deps({ directory: async () => ({ kind: "unlisted" }), countReadablePulls: () => assert.fail("asked") }));
  assert.deepEqual(stats, { openPulls: 0, people: null });
});

test("a caller who can't read the directory only gets the pull requests they can read", async () => {
  for (const kind of ["hidden", "error"] as const) {
    const stats = await repoStats(deps({ directory: async () => ({ kind }), countReadablePulls: async () => 1 }));
    assert.deepEqual(stats, { openPulls: 1, people: null });
  }
});

test("pull requests are looked up even when none is readable, so the cost says nothing about hidden ones", async () => {
  let asked = 0;
  const stats = await repoStats(deps({ countReadablePulls: async () => (asked++, 0) }));
  assert.equal(stats.openPulls, 0);
  assert.equal(asked, 1);
});

test("a failure leaves its number out and keeps the other", async () => {
  const failed: string[] = [];
  const onError = (what: string) => void failed.push(what);
  const down = () => Promise.reject(new Error("gateway down"));
  assert.deepEqual(await repoStats(deps({ countReadablePulls: down, onError })), { openPulls: 0, people: { count: 2, path: ".org/identities.yaml" } });
  assert.deepEqual(await repoStats(deps({ directory: down, onError })), { openPulls: 3, people: null });
  assert.deepEqual(failed, ["pulls", "people"]);
});
