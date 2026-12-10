import { test } from "node:test";
import assert from "node:assert/strict";
import { isReservedWorkspaceSlug, keepQuery, replicaName, replicaPath, workspacePath } from "./workspace-paths.ts";

test("workspace and replica paths", () => {
  assert.equal(workspacePath("acme"), "/acme");
  assert.equal(replicaName("acme", "etdej/git-acl-demo"), "acme/gh/etdej/git-acl-demo");
  assert.equal(replicaPath("acme", "etdej/git-acl-demo"), "/acme/gh/etdej/git-acl-demo");
});

test("app routes can never be workspace slugs", () => {
  for (const s of ["home", "docs", "team", "onboarding", "connect", "repos", "api", "sign-in", "gh", "Home"]) {
    assert.ok(isReservedWorkspaceSlug(s), s);
  }
  assert.ok(!isReservedWorkspaceSlug("acme"));
});

test("keepQuery keeps only the listed string params", () => {
  assert.equal(keepQuery({ connected: "acme", other: "x", github: ["a"] }, ["connected", "github"]), "?connected=acme");
  assert.equal(keepQuery({}, ["connected"]), "");
});
