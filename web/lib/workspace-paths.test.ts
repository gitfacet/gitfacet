import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isManagedRepo,
  isManagedRepoSlug,
  isReservedWorkspaceSlug,
  keepQuery,
  managedReaderPath,
  managedRepoName,
  managedRepoPath,
  managedRepoSlugProblem,
  MANAGED_REPO_SLUG_MAX,
  replicaName,
  replicaPath,
  repoDisplayName,
  repoPublicId,
  repoReaderPath,
  repoShortName,
  repoWebPath,
  RESERVED_WORKSPACE_SECTIONS,
  slugProblem,
  suggestOrgHandle,
  workspaceIntegrationsPath,
  workspacePath,
  workspaceSettingsPath,
} from "./workspace-paths.ts";

test("workspace and replica paths", () => {
  assert.equal(workspacePath("acme"), "/acme");
  assert.equal(replicaName("acme", "etdej/git-acl-demo"), "acme/gh/etdej/git-acl-demo");
  assert.equal(replicaPath("acme", "etdej/git-acl-demo"), "/acme/gh/etdej/git-acl-demo");
});

test("app routes can never be workspace slugs", () => {
  for (const s of ["home", "docs", "guides", "team", "onboarding", "connect", "repos", "api", "sign-in", "gh", "Home", "product", "security", "compare", "manifesto", "pricing"]) {
    assert.ok(isReservedWorkspaceSlug(s), s);
  }
  assert.ok(!isReservedWorkspaceSlug("acme"));
});

test("keepQuery keeps only the listed string params", () => {
  assert.equal(keepQuery({ connected: "acme", other: "x", github: ["a"] }, ["connected", "github"]), "?connected=acme");
  assert.equal(keepQuery({}, ["connected"]), "");
});

test("integrations path, and the names reserved under a workspace", () => {
  assert.equal(workspaceIntegrationsPath("acme"), "/acme/integrations");
  assert.equal(workspaceIntegrationsPath("acme", "git"), "/acme/integrations/git");
  for (const s of ["settings", "integrations"]) assert.ok(RESERVED_WORKSPACE_SECTIONS.has(s), s);
  // /integrations redirects to the active workspace's page, so it can't be a workspace slug either.
  assert.ok(isReservedWorkspaceSlug("integrations"));
});

test("settings paths", () => {
  assert.equal(workspaceSettingsPath("acme"), "/acme/settings");
  assert.equal(workspaceSettingsPath("acme", "team"), "/acme/settings/team");
  assert.equal(workspaceSettingsPath("acme", "repositories"), "/acme/settings/repositories");
});

test("managed and BYO repository names and paths stay public", () => {
  const managed = {
    storageProvider: "managed_github" as const,
    repoSlug: "workspace",
    githubRepo: "gitfacet-repos/r-01ar3a4b5c6d7e8f9g0h1j2k3m",
  };
  const byo = { storageProvider: "byo_github" as const, githubRepo: "owner/repo" };

  assert.equal(managedRepoName("acme", "workspace"), "acme/workspace");
  assert.equal(managedRepoPath("acme", "workspace"), "/acme/workspace");
  assert.equal(managedReaderPath("acme", "workspace", "docs/guide.md"), "/acme/workspace/read/docs/guide.md");
  assert.equal(isManagedRepo(managed), true);
  assert.equal(isManagedRepo(byo), false);

  assert.equal(repoPublicId("acme", managed), "acme/workspace");
  assert.equal(repoDisplayName("acme", managed), "acme/workspace");
  assert.equal(repoShortName(managed), "workspace");
  assert.equal(repoWebPath("acme", managed), "/acme/workspace");
  assert.equal(repoReaderPath("acme", managed, "README.md"), "/acme/workspace/read/README.md");

  assert.equal(repoPublicId("acme", byo), "owner/repo");
  assert.equal(repoDisplayName("acme", byo), "acme/gh/owner/repo");
  assert.equal(repoShortName(byo), "repo");
  assert.equal(repoWebPath("acme", byo), "/acme/gh/owner/repo");
  assert.equal(repoReaderPath("acme", byo, "README.md"), "/acme/gh/owner/repo/read/README.md");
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

test("organization handle suggestions are deterministic and safe", () => {
  assert.equal(suggestOrgHandle("Équipe Acmé / Paris"), "equipe-acme-paris");
  assert.equal(suggestOrgHandle("---A---B---"), "a-b");
  assert.equal(suggestOrgHandle("x".repeat(60)), "x".repeat(39));
  assert.equal(suggestOrgHandle("  !!!  "), "");
});

test("managed repository slug rules match the database constraint", () => {
  for (const value of ["workspace", "second-brain", "a.b_c-2", "x".repeat(MANAGED_REPO_SLUG_MAX)]) {
    assert.equal(managedRepoSlugProblem(value), null, value);
    assert.equal(isManagedRepoSlug(value), true, value);
  }
  assert.equal(managedRepoSlugProblem(""), "empty");
  assert.equal(managedRepoSlugProblem("x".repeat(101)), "too_long");
  assert.equal(managedRepoSlugProblem("Second-brain"), "invalid_chars");
  assert.equal(managedRepoSlugProblem("repo/name"), "invalid_chars");
  assert.equal(managedRepoSlugProblem("-repo"), "bad_format");
  assert.equal(managedRepoSlugProblem("repo..name"), "bad_format");
  assert.equal(managedRepoSlugProblem("repo.git"), "bad_format");
  assert.equal(managedRepoSlugProblem("settings"), "reserved");
  assert.equal(isManagedRepoSlug("settings"), false);
});
