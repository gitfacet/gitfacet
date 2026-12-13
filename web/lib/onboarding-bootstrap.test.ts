import { test } from "node:test";
import assert from "node:assert/strict";
import { BootstrapError, buildBootstrapAgentPrompt, buildCreateRepoUrl, deriveDirectoryUsername, executeRepoBootstrap, inspectRepoBootstrap, planBootstrapFiles, validateDirectoryUsername, validateNewRepoName, type BootstrapExecutionInspection, type ExecuteRepoBootstrapDeps } from "./onboarding-bootstrap.ts";

test("derives safe, unique directory names", () => {
  const name = deriveDirectoryUsername("Alice+Team@example.com", ["alice-team"]);
  assert.equal(name, "alice-team-2");
  assert.match(name, /^[a-z0-9][a-z0-9._-]*$/);
  assert.equal(validateDirectoryUsername("agent-ci"), "The agent- prefix is reserved.");
});

test("validates repository names and builds least-privilege GitHub URLs", () => {
  assert.deepEqual(validateNewRepoName("memory"), { ok: true, name: "memory" });
  assert.equal(validateNewRepoName("bad.git").ok, false);
  assert.equal(buildCreateRepoUrl({ webUrl: "https://github.com/", accountLogin: "Acme", accountType: "Organization", repoName: "memory" }), "https://github.com/organizations/Acme/repositories/new?name=memory&visibility=private");
  assert.equal(buildCreateRepoUrl({ webUrl: "https://github.com", accountLogin: "alice", accountType: "User", repoName: "memory", templateRepo: "acme/template" }), "https://github.com/acme/template/generate");
  assert.equal(buildCreateRepoUrl({ webUrl: "https://github.com", accountLogin: "alice", accountType: "User", repoName: "memory", visibility: "public" }), "https://github.com/new?name=memory&visibility=public");
});

test("inspects and plans an empty repository bootstrap", () => {
  const status = inspectRepoBootstrap({ hasUsersFile: false, hasRootPermissions: false, identity: { sub: "user_1", email: "a@example.com" }, isEmptyRepo: true });
  assert.equal(status.status, "empty_repo");
  const files = planBootstrapFiles({ status: status.status, identity: { sub: "user_1", email: "a@example.com" }, issuerUrl: "https://clerk.example/", username: "alice", isEmptyRepo: true });
  assert.deepEqual(files.map((f) => f.path), [".org/users.yaml", ".permissions", "README.md"]);
  assert.match(files[0].text, /admin: true/);
});

test("recognizes a valid member and refuses malformed directories", () => {
  const text = "version: 2\nusers:\n  alice:\n    admin: true\n    sub: user_1\n";
  assert.equal(inspectRepoBootstrap({ hasUsersFile: true, usersText: text, hasRootPermissions: true, identity: { sub: "user_1" }, isEmptyRepo: false }).status, "ready");
  assert.equal(inspectRepoBootstrap({ hasUsersFile: true, usersText: "version: 1\nusers: {}\n", hasRootPermissions: false, identity: { sub: "user_1" }, isEmptyRepo: false }).status, "invalid_directory");
});

test("adds a member without overwriting siblings or comments", () => {
  const text = "version: 2\nusers:\n  # keep this comment\n  alice:\n    admin: true\n    sub: user_1\n  bob:\n    email: bob@example.com\n";
  const files = planBootstrapFiles({ status: "needs_member", usersText: text, identity: { sub: "user_2", email: "new@example.com" }, issuerUrl: "https://clerk.example/", username: "carol" });
  assert.match(files[0].text, /keep this comment/);
  assert.match(files[0].text, /alice:/);
  assert.match(files[0].text, /bob:/);
  assert.match(files[0].text, /carol:/);
});

test("rejects a case-insensitive username collision and unsafe YAML values", () => {
  assert.throws(() => planBootstrapFiles({ status: "needs_member", usersText: "version: 2\nusers:\n  Alice:\n    sub: other\n", identity: { sub: "user_2" }, issuerUrl: "https://clerk.example/", username: "alice" }), (e: unknown) => e instanceof BootstrapError && e.code === "username_taken");
  const files = planBootstrapFiles({ status: "empty_repo", identity: { sub: "u: evil\nadmin: true", email: "x: evil\nother" }, issuerUrl: "https://issuer.example/", username: "safe" });
  assert.equal(inspectRepoBootstrap({ hasUsersFile: true, usersText: files[0].text, hasRootPermissions: false, identity: { sub: "u: evil\nadmin: true", email: "x: evil\nother" }, isEmptyRepo: false }).status, "ready");
  assert.throws(() => planBootstrapFiles({ status: "empty_repo", identity: { sub: "u" }, issuerUrl: "", username: "safe" }), (e: unknown) => e instanceof BootstrapError && e.code === "issuer_missing");
});

test("preserves an existing permissions file and gives invalid directories an exact agent prompt", () => {
  const files = planBootstrapFiles({ status: "needs_bootstrap", hasPermissions: true, permissionsText: "version: 2\ngrants: {}\n", identity: { sub: "u" }, issuerUrl: "https://issuer.example/", username: "alice" });
  assert.deepEqual(files.map((f) => f.path), [".org/users.yaml"]);
  const prompt = buildBootstrapAgentPrompt({ owner: "acme", name: "brain", branch: "main", gatewayCloneUrl: "https://git.example/acme/gh/acme/brain.git", identity: { sub: "u" }, issuerUrl: "https://issuer.example", username: "alice", usersYaml: "BROKEN_RAW_YAML", permissionsYaml: null, invalidDirectory: true });
  assert.match(prompt, /https:\/\/git\.example\/acme\/gh\/acme\/brain\.git/);
  assert.match(prompt, /Repair it to version: 2/);
  assert.match(prompt, /version: 2/);
  assert.ok(!prompt.includes("BROKEN_RAW_YAML"));
  assert.match(prompt, /Preserve every existing user/);
});

function executionInspection(overrides: Partial<BootstrapExecutionInspection> = {}): BootstrapExecutionInspection {
  return { status: "needs_bootstrap", memberName: null, isAdmin: true, hasRootPermissions: false, sha: "a".repeat(40), username: "alice", proposedFiles: [{ path: ".org/users.yaml", text: "version: 2\n" }], commitMessage: "bootstrap", agentPrompt: "prompt", ...overrides };
}

function deps(overrides: Partial<ExecuteRepoBootstrapDeps> = {}): ExecuteRepoBootstrapDeps {
  return { inspect: async () => executionInspection(), tryHeadSha: async () => "a".repeat(40), createMultiFileCommit: async () => ({ sha: "c".repeat(40) }), seedEmptyRepoFiles: async () => ({ sha: "s".repeat(40) }), compareAndSwapBranch: async () => {}, setRepoEnabled: async () => {}, statusOf: () => null, ...overrides };
}

test("executeRepoBootstrap handles statuses, empty repos, races, protection, and write refusal", async () => {
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "ready" }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).error, "already_configured");
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => { throw new BootstrapError("username_taken", "taken"); } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).error, "username_taken");
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "invalid_directory" }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).error, "invalid_directory");
  let seeded = false;
  const empty = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "empty_repo", sha: null }), seedEmptyRepoFiles: async () => { seeded = true; return { sha: "s" }; } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(empty.ok, true); assert.equal(seeded, true);
  let attempt = 0;
  const raced = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ sha: "a".repeat(40) }), compareAndSwapBranch: async () => { attempt++; if (attempt === 1) throw Object.assign(new Error("ref moved"), { status: 422 }); }, tryHeadSha: async () => attempt === 1 ? "b".repeat(40) : "a".repeat(40), statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(raced.ok, true);
  const protectedResult = await executeRepoBootstrap(deps({ compareAndSwapBranch: async () => { throw Object.assign(new Error("update refused"), { status: 422 }); } , statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.deepEqual(protectedResult, { ok: false, status: 409, error: "protected", message: "main is protected on GitHub (branch protection or a ruleset), so GitFacet can't commit to it directly. Allow the GitFacet app to bypass the rule, or change the file through a pull request." });
  const refused = await executeRepoBootstrap(deps({ createMultiFileCommit: async () => { throw Object.assign(new Error("forbidden"), { status: 403 }); }, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(refused.error, "no_write");
});

