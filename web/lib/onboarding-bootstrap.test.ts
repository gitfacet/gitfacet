import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDocument } from "yaml";
import { IDENTITIES_PATH } from "./identities.ts";
import { BootstrapError, buildBootstrapAgentPrompt, buildBootstrapInspection, buildCreateRepoUrl, deriveDirectoryUsername, executeRepoBootstrap, inspectRepoBootstrap, planBootstrapFiles, validateDirectoryUsername, validateNewRepoName, type BootstrapExecutionInspection, type ExecuteRepoBootstrapDeps } from "./onboarding-bootstrap.ts";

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

test("inspects and plans empty and uninitialized repositories with canonical .org/identities.yaml", () => {
  const emptyStatus = inspectRepoBootstrap({ hasRootPermissions: false, identity: { sub: "user_1", email: "a@example.com" }, isEmptyRepo: true });
  assert.equal(emptyStatus.status, "empty_repo");
  assert.equal(emptyStatus.directoryPath, null);
  const emptyFiles = planBootstrapFiles({ status: emptyStatus.status, identity: { sub: "user_1", email: "a@example.com" }, issuerUrl: "https://clerk.example/", username: "alice", isEmptyRepo: true });
  assert.deepEqual(emptyFiles.map((f) => f.path), [".org/identities.yaml", ".permissions", "README.md"]);
  const doc = parseDocument(emptyFiles[0].text).toJS() as { version: number; identities: Record<string, { admin?: boolean; iss?: string; sub?: string; email?: string }> };
  assert.equal(doc.version, 3);
  assert.deepEqual(doc.identities.alice, { admin: true, iss: "https://clerk.example", sub: "user_1", email: "a@example.com" });

  const needsBootstrap = inspectRepoBootstrap({ hasRootPermissions: true, identity: { sub: "user_1" }, isEmptyRepo: false });
  assert.equal(needsBootstrap.status, "needs_bootstrap");
  const bootstrapFiles = planBootstrapFiles({ status: needsBootstrap.status, hasPermissions: true, identity: { sub: "user_1" }, issuerUrl: "https://clerk.example/", username: "alice" });
  assert.deepEqual(bootstrapFiles.map((f) => f.path), [".org/identities.yaml"]);
});

test("recognizes canonical .org/identities.yaml (with service accounts) and legacy .org/users.yaml, rejecting both simultaneously", () => {
  const canonical = [
    "version: 3",
    "identities:",
    "  alice:",
    "    admin: true",
    "    iss: https://clerk.example/",
    "    sub: user_1",
    "  agent-ci:",
    "    type: service",
    "    sub: mch_123",
    "    owner: alice",
    "",
  ].join("\n");
  const readyCanonical = inspectRepoBootstrap({ identitiesText: canonical, hasRootPermissions: null, identity: { sub: "user_1" }, issuerUrl: "https://clerk.example", isEmptyRepo: false });
  assert.deepEqual(readyCanonical, { status: "ready", memberName: "alice", isAdmin: true, hasRootPermissions: null, directoryPath: IDENTITIES_PATH });

  const legacy = "version: 2\nusers:\n  bob:\n    email: bob@example.com\n";
  const readyLegacy = inspectRepoBootstrap({ usersText: legacy, hasRootPermissions: null, identity: { sub: "user_2", emails: ["BOB@example.com"] }, issuerUrl: "https://clerk.example", isEmptyRepo: false });
  assert.deepEqual(readyLegacy, { status: "ready", memberName: "bob", isAdmin: false, hasRootPermissions: null, directoryPath: ".org/users.yaml" });

  const bothPresent = inspectRepoBootstrap({ identitiesText: canonical, usersText: legacy, hasRootPermissions: null, identity: { sub: "user_1" }, isEmptyRepo: false });
  assert.equal(bothPresent.status, "invalid_directory");
  assert.equal(bothPresent.directoryPath, null);
  assert.equal(bothPresent.hasRootPermissions, null);
});

test("matches issuer strictly when present and allows omitted or trailing-slash issuer", () => {
  const withIssuer = "version: 3\nidentities:\n  alice:\n    admin: true\n    iss: https://iss-a.example/\n    sub: user_1\n";
  assert.equal(inspectRepoBootstrap({ identitiesText: withIssuer, hasRootPermissions: null, identity: { sub: "user_1" }, issuerUrl: "https://iss-a.example", isEmptyRepo: false }).status, "ready");
  assert.equal(inspectRepoBootstrap({ identitiesText: withIssuer, hasRootPermissions: null, identity: { sub: "user_1" }, issuerUrl: "https://iss-b.example", isEmptyRepo: false }).status, "needs_member");

  const pendingWithIssuer = "version: 3\nidentities:\n  alice:\n    iss: https://iss-a.example\n    email: alice@example.com\n";
  assert.equal(inspectRepoBootstrap({ identitiesText: pendingWithIssuer, hasRootPermissions: null, identity: { sub: "user_1", emails: ["alice@example.com"] }, issuerUrl: "https://iss-b.example", isEmptyRepo: false }).status, "needs_member");
  assert.equal(inspectRepoBootstrap({ identitiesText: pendingWithIssuer, hasRootPermissions: null, identity: { sub: "user_1", emails: ["alice@example.com"] }, issuerUrl: "https://iss-a.example/", isEmptyRepo: false }).status, "ready");
});

test("matches server/crates/acl validation rules and rejects malformed or conflicting entries", () => {
  const invalidCases = [
    "version: 2\nidentities: {}\n",
    "version: \"3\"\nidentities: {}\n",
    "version: 3\nidentities: {}\nextra: true\n",
    "version: 3\nidentities:\n  alice:\n    admin: true\n    sub: u1\n    unknown: 1\n",
    "version: 3\nidentities:\n  alice:\n    email: a@example.com\n  bob:\n    email: A@EXAMPLE.COM\n",
    "version: 3\nidentities:\n  alice:\n    iss: https://iss.example/\n    sub: u1\n  bob:\n    iss: https://iss.example\n    sub: u1\n",
    "version: 3\nidentities:\n  Alice:\n    sub: u1\n",
    "version: 3\nidentities:\n  agent-bob:\n    sub: u1\n",
    "version: 3\nidentities:\n  bot:\n    type: service\n    sub: mch_1\n",
    "version: 3\nidentities:\n  agent-ci:\n    type: service\n",
    "version: 3\nidentities:\n  agent-ci:\n    type: service\n    sub: mch_1\n    email: ci@example.com\n",
    "version: 3\nidentities:\n  agent-ci:\n    type: service\n    sub: mch_1\n    admin: true\n",
    "version: 3\nidentities:\n  agent-ci:\n    type: service\n    sub: mch_1\n    owner: missing\n",
    "version: 3\nidentities:\n  agent-one:\n    type: service\n    sub: mch_1\n  agent-two:\n    type: service\n    sub: mch_2\n    owner: agent-one\n",
    "version: 3\nidentities:\n  alice:\n    sub: u1\n    owner: alice\n",
    "version: 3\nidentities:\n  alice:\n    admin: false\n",
    "version: 3\nidentities:\n  alice:\n    email: not-an-email\n",
    "version: 3\nidentities:\n  alice:\n    sub: \"line1\\nline2\"\n",
    `version: 3\nidentities:\n  alice:\n    sub: "${"x".repeat(256)}"\n`,
  ];
  for (const text of invalidCases) {
    const res = inspectRepoBootstrap({ identitiesText: text, hasRootPermissions: null, identity: { sub: "u1" }, isEmptyRepo: false });
    assert.equal(res.status, "invalid_directory", `Expected invalid_directory for:\n${text}`);
  }

  // Same sub across different issuers is valid (matches check_entries).
  const crossIssuer = "version: 3\nidentities:\n  alice:\n    iss: https://iss-a.example\n    sub: u1\n  bob:\n    iss: https://iss-b.example\n    sub: u1\n";
  assert.equal(inspectRepoBootstrap({ identitiesText: crossIssuer, hasRootPermissions: null, identity: { sub: "u1" }, issuerUrl: "https://iss-a.example", isEmptyRepo: false }).status, "ready");
});

test("safe YAML scalars work while control characters in sub are rejected", () => {
  const files = planBootstrapFiles({
    status: "empty_repo",
    identity: { sub: "user: #1 'quoted'", email: "alice+tag@example.com" },
    issuerUrl: "https://issuer.example/",
    username: "alice",
  });
  assert.equal(
    inspectRepoBootstrap({
      identitiesText: files[0].text,
      hasRootPermissions: null,
      identity: { sub: "user: #1 'quoted'", email: "alice+tag@example.com" },
      issuerUrl: "https://issuer.example",
      isEmptyRepo: false,
    }).status,
    "ready",
  );
  assert.throws(
    () => planBootstrapFiles({ status: "empty_repo", identity: { sub: "u: evil\nadmin: true", email: "a@example.com" }, issuerUrl: "https://issuer.example/", username: "alice" }),
    /Generated directory failed validation/,
  );
  assert.throws(
    () => planBootstrapFiles({ status: "empty_repo", identity: { sub: "u" }, issuerUrl: "", username: "safe" }),
    (e: unknown) => e instanceof BootstrapError && e.code === "issuer_missing",
  );
});

test("enforces directory isolation: needs_member fails closed with 403 and discloses nothing", async () => {
  const existingDirectory = [
    "version: 3",
    "identities:",
    "  alice:",
    "    admin: true",
    "    iss: https://issuer.example",
    "    sub: user_existing_alice",
    "    email: secret-alice@example.com",
    "",
  ].join("\n");

  // Same email local part as existing directory member must still yield "alice" (no name-existence oracle).
  const inspection = buildBootstrapInspection({
    owner: "acme",
    name: "brain",
    branch: "main",
    gatewayCloneUrl: "https://git.example/acme/gh/acme/brain.git",
    sha: "a".repeat(40),
    identitiesText: existingDirectory,
    hasRootPermissions: null,
    identity: { sub: "user_intruder", emails: ["alice@other.example"] },
    issuerUrl: "https://issuer.example/",
  });
  assert.equal(inspection.status, "needs_member");
  assert.equal(inspection.username, "alice");
  assert.equal(inspection.canDirectCommit, false);
  assert.deepEqual(inspection.proposedFiles, []);
  assert.equal(inspection.hasRootPermissions, null);
  assert.equal(inspection.directoryPath, null);
  assert.ok(!inspection.agentPrompt.includes("user_existing_alice"));
  assert.ok(!inspection.agentPrompt.includes("secret-alice@example.com"));
  assert.ok(!inspection.agentPrompt.includes("admin: true"));
  assert.match(inspection.agentPrompt, /Ask a repository super-admin to add your entry/);

  assert.throws(
    () => planBootstrapFiles({ status: "needs_member", identity: { sub: "user_intruder", emails: ["alice@other.example"] }, issuerUrl: "https://issuer.example/", username: "alice" }),
    (e: unknown) => e instanceof BootstrapError && e.code === "forbidden",
  );

  let writeCalled = false;
  const outcome = await executeRepoBootstrap(
    deps({
      inspect: async () => inspection,
      createMultiFileCommit: async () => {
        writeCalled = true;
        return { sha: "c".repeat(40) };
      },
      seedEmptyRepoFiles: async () => {
        writeCalled = true;
        return { sha: "s".repeat(40) };
      },
      compareAndSwapBranch: async () => {
        writeCalled = true;
      },
      setRepoEnabled: async () => {
        writeCalled = true;
      },
    }),
    { identity: { sub: "user_intruder", emails: ["alice@other.example"] }, issuerUrl: "https://issuer.example/" },
  );
  assert.equal(outcome.ok, false);
  if (!outcome.ok) {
    assert.equal(outcome.status, 403);
    assert.equal(outcome.error, "forbidden");
  }
  assert.equal(writeCalled, false);
});

test("invalid_directory agent prompt targets .org/identities.yaml version 3 without leaking broken YAML", () => {
  const prompt = buildBootstrapAgentPrompt({
    mode: "invalid_directory",
    owner: "acme",
    name: "brain",
    branch: "main",
    gatewayCloneUrl: "https://git.example/acme/gh/acme/brain.git",
    identity: { sub: "u" },
    issuerUrl: "https://issuer.example/",
    username: "alice",
    identitiesYaml: "BROKEN_RAW_YAML",
    permissionsYaml: null,
  });
  assert.match(prompt, /https:\/\/git\.example\/acme\/gh\/acme\/brain\.git/);
  assert.match(prompt, /Repair \.org\/identities\.yaml to version: 3/);
  assert.match(prompt, /version: 3/);
  assert.ok(!prompt.includes("admin: true"));
  assert.ok(!prompt.includes("BROKEN_RAW_YAML"));
  assert.match(prompt, /Preserve every existing identity and admin entry/);
});

function executionInspection(overrides: Partial<BootstrapExecutionInspection> = {}): BootstrapExecutionInspection {
  return {
    status: "needs_bootstrap",
    memberName: null,
    isAdmin: true,
    hasRootPermissions: false,
    directoryPath: null,
    sha: "a".repeat(40),
    username: "alice",
    canDirectCommit: true,
    proposedFiles: [{ path: ".org/identities.yaml", text: "version: 3\nidentities: {}\n" }],
    commitMessage: "bootstrap",
    agentPrompt: "prompt",
    ...overrides,
  };
}

function deps(overrides: Partial<ExecuteRepoBootstrapDeps> = {}): ExecuteRepoBootstrapDeps {
  return { inspect: async () => executionInspection(), tryHeadSha: async () => "a".repeat(40), createMultiFileCommit: async () => ({ sha: "c".repeat(40) }), seedEmptyRepoFiles: async () => ({ sha: "s".repeat(40) }), compareAndSwapBranch: async () => {}, setRepoEnabled: async () => {}, statusOf: () => null, ...overrides };
}

test("executeRepoBootstrap handles statuses, empty repos, concurrent directory race, protection, and write refusal", async () => {
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "ready", canDirectCommit: false, proposedFiles: [] }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).error, "already_configured");
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => { throw new BootstrapError("forbidden", "denied"); } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).status, 403);
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "invalid_directory", canDirectCommit: false, proposedFiles: [] }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).status, 422);

  let seeded = false;
  const empty = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "empty_repo", sha: null }), seedEmptyRepoFiles: async () => { seeded = true; return { sha: "s" }; } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(empty.ok, true);
  assert.equal(seeded, true);

  let attempt = 0;
  const raced = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ sha: "a".repeat(40) }), compareAndSwapBranch: async () => { attempt++; if (attempt === 1) throw Object.assign(new Error("ref moved"), { status: 422 }); }, tryHeadSha: async () => attempt === 1 ? "b".repeat(40) : "a".repeat(40), statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(raced.ok, true);

  // If a concurrent commit adds another user's directory during CAS, retry sees needs_member and refuses with 403.
  let raceAttempt = 0;
  const concurrentDir = await executeRepoBootstrap(
    deps({
      inspect: async () => {
        raceAttempt++;
        if (raceAttempt === 1) return executionInspection({ sha: "a".repeat(40) });
        return executionInspection({ status: "needs_member", sha: "b".repeat(40), canDirectCommit: false, proposedFiles: [] });
      },
      compareAndSwapBranch: async () => {
        throw Object.assign(new Error("ref moved"), { status: 422 });
      },
      tryHeadSha: async () => "b".repeat(40),
      statusOf: (e) => (e as { status: number }).status,
    }),
    { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" },
  );
  assert.deepEqual(concurrentDir.ok, false);
  if (!concurrentDir.ok) {
    assert.equal(concurrentDir.status, 403);
    assert.equal(concurrentDir.error, "forbidden");
  }

  const protectedResult = await executeRepoBootstrap(deps({ compareAndSwapBranch: async () => { throw Object.assign(new Error("update refused"), { status: 422 }); }, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.deepEqual(protectedResult, { ok: false, status: 409, error: "protected", message: "main is protected on GitHub (branch protection or a ruleset), so GitFacet can't commit to it directly. Allow the GitFacet app to bypass the rule, or change the file through a pull request." });

  const refused = await executeRepoBootstrap(deps({ createMultiFileCommit: async () => { throw Object.assign(new Error("forbidden"), { status: 403 }); }, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(refused.error, "no_write");
});
