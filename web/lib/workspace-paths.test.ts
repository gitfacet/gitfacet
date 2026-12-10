import { test } from "node:test";
import assert from "node:assert/strict";
import { isReservedWorkspaceSlug, keepQuery, replicaName, replicaPath, slugProblem, workspacePath, workspaceSettingsPath } from "./workspace-paths.ts";

test("workspace and replica paths", () => {
  assert.equal(workspacePath("acme"), "/acme");
  assert.equal(replicaName("acme", "etdej/git-acl-demo"), "acme/gh/etdej/git-acl-demo");
  assert.equal(replicaPath("acme", "etdej/git-acl-demo"), "/acme/gh/etdej/git-acl-demo");
});

test("app routes can never be workspace slugs", () => {
  for (const s of ["home", "docs", "team", "onboarding", "connect", "repos", "api", "sign-in", "gh", "Home", "product", "security", "compare", "manifesto", "pricing"]) {
    assert.ok(isReservedWorkspaceSlug(s), s);
  }
  assert.ok(!isReservedWorkspaceSlug("acme"));
});

test("keepQuery keeps only the listed string params", () => {
  assert.equal(keepQuery({ connected: "acme", other: "x", github: ["a"] }, ["connected", "github"]), "?connected=acme");
  assert.equal(keepQuery({}, ["connected"]), "");
});

test("settings paths", () => {
  assert.equal(workspaceSettingsPath("acme"), "/acme/settings");
  assert.equal(workspaceSettingsPath("acme", "team"), "/acme/settings/team");
});

test("slug rules match what the gateway accepts", () => {
  for (const ok of ["facet", "ab", "a1", "acme-corp", "facet-1796825341196941337", "x".repeat(39)]) assert.equal(slugProblem(ok), null, ok);
  assert.equal(slugProblem("a"), "too_short");
  assert.equal(slugProblem("x".repeat(40)), "too_long");
  assert.equal(slugProblem("Acme"), "invalid_chars");
  assert.equal(slugProblem("ac_me"), "invalid_chars");
  assert.equal(slugProblem("ac.me"), "invalid_chars");
  assert.equal(slugProblem("-acme"), "bad_edges");
  assert.equal(slugProblem("acme-"), "bad_edges");
  assert.equal(slugProblem("ac--me"), "bad_edges");
  assert.equal(slugProblem("settings"), "reserved");
  assert.equal(slugProblem("team"), "reserved");
});
