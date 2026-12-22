import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { test } from "node:test";
import assert from "node:assert/strict";
import { parseDocument } from "yaml";
import { GitHubWriteError, seedEmptyRepoFiles, tryHeadSha } from "./github.ts";
import { reviewDigest } from "./github-state.ts";
import type { FileDiff } from "./line-diff.ts";
import { IDENTITIES_PATH } from "./identities.ts";
import { BootstrapError, buildBootstrapInspection, buildCreateRepoUrl, deriveDirectoryUsername, executeRepoBootstrap, existingAclProblems, handleBootstrapGet, handleBootstrapPost, inspectRepoBootstrap, planBootstrapFiles, planJoinFiles, validateDirectoryUsername, validateNewRepoName, type BootstrapExecutionInspection, type BootstrapRouteDeps, type ExecuteRepoBootstrapDeps, type ExistingRepoAcl } from "./onboarding-bootstrap.ts";

test("derives safe, unique directory names", () => {
  const name = deriveDirectoryUsername("Alice+Team@example.com", ["alice-team"]);
  assert.equal(name, "alice-team-2");
  assert.match(name, /^[a-z0-9][a-z0-9._-]*$/);
  assert.equal(validateDirectoryUsername("agent-ci"), "The agent- prefix is reserved.");
  // Same base as the gateway's name for that email (issue #187).
  assert.equal(deriveDirectoryUsername("ASauvage2+QA@gmail.com"), "asauvage2-qa");
  assert.equal(deriveDirectoryUsername("agent-x@example.com"), "member");
  assert.equal(deriveDirectoryUsername("a+@example.com", ["a-"]), "a--2");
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
  const emptyFiles = planBootstrapFiles({ status: emptyStatus.status, identity: { sub: "user_1", email: "a@example.com" }, issuerUrl: "https://app.example/api/auth/", username: "alice", isEmptyRepo: true });
  assert.deepEqual(emptyFiles.map((f) => f.path), [".org/identities.yaml", ".permissions", "README.md"]);
  const doc = parseDocument(emptyFiles[0].text).toJS() as { version: number; identities: Record<string, { admin?: boolean; iss?: string; sub?: string; email?: string }> };
  assert.equal(doc.version, 3);
  // No `admin:` key: admin on the root .permissions is what makes them the repository admin.
  assert.deepEqual(doc.identities.alice, { iss: "https://app.example/api/auth", sub: "user_1", email: "a@example.com" });
  assert.deepEqual(parseDocument(emptyFiles[1].text).toJS(), { version: 2, grants: { "@all": "read", alice: "admin" } });

  const needsBootstrap = inspectRepoBootstrap({ hasRootPermissions: true, identity: { sub: "user_1" }, isEmptyRepo: false });
  assert.equal(needsBootstrap.status, "needs_bootstrap");
  const root = 'version: 2\n# keep\ngrants:\n  "@all": read\n';
  const bootstrapFiles = planBootstrapFiles({ status: needsBootstrap.status, hasPermissions: true, existingAcl: { permFiles: [{ path: ".permissions", text: root }], groupFiles: [] }, identity: { sub: "user_1" }, issuerUrl: "https://app.example/api/auth/", username: "alice" });
  // An existing root .permissions gets the admin grant added, and keeps the rest.
  assert.deepEqual(bootstrapFiles.map((f) => f.path), [".org/identities.yaml", ".permissions"]);
  assert.doesNotMatch(bootstrapFiles[0].text, /admin/);
  assert.equal(bootstrapFiles[1].text, root + '  "alice": admin\n');
  // Its text must be known to be edited.
  assert.throws(() => planBootstrapFiles({ status: "needs_bootstrap", hasPermissions: true, identity: { sub: "user_1" }, issuerUrl: "https://app.example/api/auth/", username: "alice" }));
});

test("recognizes canonical .org/identities.yaml (with service accounts) and legacy .org/users.yaml, rejecting both simultaneously", () => {
  const canonical = [
    "version: 3",
    "identities:",
    "  alice:",
    "    admin: true",
    "    iss: https://app.example/api/auth/",
    "    sub: user_1",
    "  agent-ci:",
    "    type: service",
    "    sub: mch_123",
    "    owner: alice",
    "",
  ].join("\n");
  const readyCanonical = inspectRepoBootstrap({ identitiesText: canonical, hasRootPermissions: null, identity: { sub: "user_1" }, issuerUrl: "https://app.example/api/auth", isEmptyRepo: false });
  // The legacy `admin: true` is still accepted, but says nothing: whether they administer the
  // repository is decided by the root .permissions, which isn't read here.
  assert.deepEqual(readyCanonical, { status: "ready", memberName: "alice", isAdmin: false, hasRootPermissions: null, directoryPath: IDENTITIES_PATH });

  const legacy = "version: 2\nusers:\n  bob:\n    email: bob@example.com\n";
  const readyLegacy = inspectRepoBootstrap({ usersText: legacy, hasRootPermissions: null, identity: { sub: "user_2", emails: ["BOB@example.com"] }, issuerUrl: "https://app.example/api/auth", isEmptyRepo: false });
  assert.deepEqual(readyLegacy, { status: "ready", memberName: "bob", isAdmin: false, hasRootPermissions: null, directoryPath: ".org/users.yaml" });

  const bothPresent = inspectRepoBootstrap({ identitiesText: canonical, usersText: legacy, hasRootPermissions: null, identity: { sub: "user_1" }, isEmptyRepo: false });
  assert.equal(bothPresent.status, "invalid_directory");
  assert.equal(bothPresent.directoryPath, null);
  assert.equal(bothPresent.hasRootPermissions, null);
});

test("matches issuer strictly when present and normalizes trailing slashes", () => {
  const withIssuer = "version: 3\nidentities:\n  alice:\n    admin: true\n    iss: https://iss-a.example/\n    sub: user_1\n";
  assert.equal(inspectRepoBootstrap({ identitiesText: withIssuer, hasRootPermissions: null, identity: { sub: "user_1" }, isEmptyRepo: false }).status, "needs_member");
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
  const sent = JSON.stringify(inspection);
  assert.ok(!sent.includes("user_existing_alice"));
  assert.ok(!sent.includes("secret-alice@example.com"));

  assert.throws(
    () => planBootstrapFiles({ status: "needs_member", identity: { sub: "user_intruder", emails: ["alice@other.example"] }, issuerUrl: "https://issuer.example/", username: "alice" }),
    (e: unknown) => e instanceof BootstrapError && e.code === "forbidden",
  );

  let writeCalled = false;
  const outcome = await executeRepoBootstrap(
    deps({
      inspect: async () => inspection,
      commitBootstrapAtHead: async () => {
        writeCalled = true;
        return { sha: "c".repeat(40) };
      },
      initializeViaGateway: async () => {
        writeCalled = true;
        return { sha: "s".repeat(40) };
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

test("validates existing .permissions and .org/groups files before direct bootstrap", async () => {
  const validAcl: ExistingRepoAcl = {
    permFiles: [
      { path: ".permissions", text: "version: 2\ngrants:\n  \"@all\": read\n  \"@eng\": write\n" },
      { path: "docs/.permissions", text: "version: 2\ngrants:\n  \"@all\": read\nfiles:\n  README.md:\n    grants:\n      \"@all\": read\n" },
      { path: "notes/.permissions", text: "version: 2\ninherit: false\ngrants:\n" },
    ],
    groupFiles: [
      { path: ".org/groups/eng.yaml", text: "version: 2\nowners:\nmembers: []\n" },
      { path: ".org/groups/all.yaml", text: "version: 2\nmembers:\n  - bob\n" },
    ],
  };
  assert.deepEqual(existingAclProblems(validAcl), []);
  const ok = buildBootstrapInspection({
    sha: "a".repeat(40),
    hasRootPermissions: true,
    existingAcl: validAcl,
    identity: { sub: "user_1", emails: ["alice@example.com"] },
    issuerUrl: "https://issuer.example",
  });
  assert.equal(ok.status, "needs_bootstrap");
  assert.equal(ok.canDirectCommit, true);
  assert.deepEqual(ok.proposedFiles.map((f) => f.path), [".org/identities.yaml", ".permissions"]);
  assert.deepEqual(parseDocument(ok.proposedFiles[1].text).toJS(), { version: 2, grants: { "@all": "read", "@eng": "write", alice: "admin" } });

  const conflictingCases: { label: string; acl: ExistingRepoAcl; username?: string }[] = [
    { label: "other principal in root .permissions", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants:\n  bob: write\n" }], groupFiles: [] } },
    { label: "named principal hijacked via caller username", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants:\n  bob: write\n" }], groupFiles: [] }, username: "bob" },
    { label: "named principal matching derived email username", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants:\n  alice: write\n" }], groupFiles: [] } },
    { label: "other principal in nested .permissions", acl: { permFiles: [{ path: "docs/.permissions", text: "version: 2\ngrants:\n  bob: read\n" }], groupFiles: [] } },
    { label: "unknown group reference", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants:\n  \"@missing\": read\n" }], groupFiles: [] } },
    { label: "invalid role", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants:\n  \"@all\": owner\n" }], groupFiles: [] } },
    { label: "unknown root key", acl: { permFiles: [{ path: ".permissions", text: "version: 2\nextra: true\ngrants:\n  \"@all\": read\n" }], groupFiles: [] } },
    { label: "files on v1", acl: { permFiles: [{ path: ".permissions", text: "version: 1\nfiles:\n  a.md:\n    grants:\n      \"@all\": read\n" }], groupFiles: [] } },
    { label: "bad files key", acl: { permFiles: [{ path: ".permissions", text: "version: 2\nfiles:\n  \"sub/a.md\":\n    grants:\n      \"@all\": read\n" }], groupFiles: [] } },
    { label: "malformed permissions YAML", acl: { permFiles: [{ path: ".permissions", text: "version: 2\ngrants: [unclosed" }], groupFiles: [] } },
    { label: "named member in group (even matching username)", acl: { permFiles: [], groupFiles: [{ path: ".org/groups/eng.yaml", text: "version: 2\nmembers:\n  - alice\n" }] }, username: "alice" },
    { label: "malformed group YAML", acl: { permFiles: [], groupFiles: [{ path: ".org/groups/eng.yaml", text: "version: 2\nmembers: [unclosed" }] } },
    { label: "group missing version", acl: { permFiles: [], groupFiles: [{ path: ".org/groups/eng.yaml", text: "members: []\n" }] } },
  ];

  for (const { label, acl, username } of conflictingCases) {
    assert.ok(existingAclProblems(acl).length > 0, `Expected ACL conflict for: ${label}`);
    const inspected = buildBootstrapInspection({
      sha: "a".repeat(40),
      hasRootPermissions: acl.permFiles.some((f) => f.path === ".permissions"),
      existingAcl: acl,
      identity: { sub: "user_1", emails: ["alice@example.com"] },
      issuerUrl: "https://issuer.example",
      ...(username ? { username } : {}),
    });
    assert.equal(inspected.status, "invalid_directory", `Expected invalid_directory for: ${label}`);
    assert.equal(inspected.canDirectCommit, false);
    assert.deepEqual(inspected.proposedFiles, []);
    assert.throws(() => planBootstrapFiles({ status: "needs_bootstrap", hasPermissions: true, existingAcl: acl, identity: { sub: "user_1" }, issuerUrl: "https://issuer.example", username: username ?? "alice" }));
    const outcome = await executeRepoBootstrap(deps({ inspect: async () => inspected }), { identity: { sub: "user_1" }, issuerUrl: "https://issuer.example", username: username ?? "alice" });
    assert.equal(outcome.ok, false);
    if (!outcome.ok) {
      assert.equal(outcome.status, 422);
      assert.equal(outcome.error, "invalid_directory");
    }
  }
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
    ...overrides,
  };
}

function deps(overrides: Partial<ExecuteRepoBootstrapDeps> = {}): ExecuteRepoBootstrapDeps {
  return { inspect: async () => executionInspection(), gatewayHead: async () => "a".repeat(40), commitBootstrapAtHead: async () => ({ sha: "c".repeat(40) }), initializeViaGateway: async () => ({ sha: "s".repeat(40) }), statusOf: () => null, ...overrides };
}

test("executeRepoBootstrap handles statuses, empty repos, concurrent directory race, protection, and write refusal", async () => {
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "ready", canDirectCommit: false, proposedFiles: [] }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).error, "already_configured");
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => { throw new BootstrapError("forbidden", "denied"); } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).status, 403);
  assert.equal((await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "invalid_directory", canDirectCommit: false, proposedFiles: [] }) }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" })).status, 422);

  let seeded = false;
  const empty = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ status: "empty_repo", sha: null }), initializeViaGateway: async () => { seeded = true; return { sha: "s" }; } }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(empty.ok, true);
  assert.equal(seeded, true);

  let attempt = 0;
  const raced = await executeRepoBootstrap(deps({ inspect: async () => executionInspection({ sha: "a".repeat(40) }), commitBootstrapAtHead: async () => { attempt++; if (attempt === 1) throw Object.assign(new Error("ref moved"), { status: 422 }); return { sha: "c" }; }, gatewayHead: async () => attempt === 1 ? "b".repeat(40) : "a".repeat(40), statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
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
      commitBootstrapAtHead: async () => {
        throw Object.assign(new Error("ref moved"), { status: 422 });
      },
      gatewayHead: async () => "b".repeat(40),
      statusOf: (e) => (e as { status: number }).status,
    }),
    { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" },
  );
  assert.deepEqual(concurrentDir.ok, false);
  if (!concurrentDir.ok) {
    assert.equal(concurrentDir.status, 403);
    assert.equal(concurrentDir.error, "forbidden");
  }

  const protectedResult = await executeRepoBootstrap(deps({ commitBootstrapAtHead: async () => { throw Object.assign(new Error("Repository rule violations found"), { status: 422 }); }, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.deepEqual(protectedResult, { ok: false, status: 409, error: "protected", message: "main is protected on GitHub (branch protection or a ruleset), so GitFacet can't commit to it directly. Allow the GitFacet app to bypass the rule, or change the file through a pull request." });

  const conflictResult = await executeRepoBootstrap(deps({ initializeViaGateway: async () => { throw Object.assign(new Error("sha does not match"), { status: 422 }); }, inspect: async () => executionInspection({ status: "empty_repo", sha: null }), gatewayHead: async () => null, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(conflictResult.ok, false);
  if (!conflictResult.ok) {
    assert.equal(conflictResult.status, 409);
    assert.equal(conflictResult.error, "conflict");
  }

  const missingBranchResult = await executeRepoBootstrap(deps({ initializeViaGateway: async () => { throw Object.assign(new Error("Reference does not exist"), { status: 422 }); }, inspect: async () => executionInspection({ status: "empty_repo", sha: null }), gatewayHead: async () => null, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(missingBranchResult.ok, false);
  if (!missingBranchResult.ok) {
    assert.equal(missingBranchResult.status, 503);
    assert.equal(missingBranchResult.error, "unavailable");
  }

  const refused = await executeRepoBootstrap(deps({ commitBootstrapAtHead: async () => { throw Object.assign(new Error("forbidden"), { status: 403 }); }, statusOf: (e) => (e as { status: number }).status }), { identity: { sub: "u" }, issuerUrl: "https://issuer", username: "alice" });
  assert.equal(refused.error, "no_write");
});

test("tryHeadSha returns null only on 409 empty repository and throws 404 on missing branches", async () => {
  let mode: "ok" | "empty" | "not_found" | "no_commit" = "ok";
  const sha = "a".repeat(40);
  const server = createServer((_req, res) => {
    if (mode === "ok") {
      res.writeHead(200, { "Content-Type": "text/plain" }).end(`${sha}\n`);
    } else if (mode === "empty") {
      res.writeHead(409, { "Content-Type": "application/json" }).end(JSON.stringify({ message: "Git Repository is empty." }));
    } else if (mode === "not_found") {
      res.writeHead(404, { "Content-Type": "application/json" }).end(JSON.stringify({ message: "Not Found" }));
    } else {
      res.writeHead(422, { "Content-Type": "application/json" }).end(JSON.stringify({ message: "No commit found for SHA: missing-branch" }));
    }
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const src = { apiUrl: `http://127.0.0.1:${port}`, owner: "acme", name: "brain", branch: "main", token: "tok" };
  try {
    assert.equal(await tryHeadSha(src), sha);
    mode = "empty";
    assert.equal(await tryHeadSha(src), null);
    mode = "not_found";
    await assert.rejects(() => tryHeadSha(src), (err: unknown) => err instanceof GitHubWriteError && err.status === 404);
    mode = "no_commit";
    await assert.rejects(() => tryHeadSha(src), (err: unknown) => err instanceof GitHubWriteError && err.status === 404);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

test("seedEmptyRepoFiles writes directory files last so partial failure stays needs_bootstrap", async () => {
  const written: string[] = [];
  let failOnSecond = true;
  const server = createServer((req, res) => {
    const urlPath = (req.url ?? "").split("?")[0];
    const rel = urlPath.replace(/^\/repos\/acme\/brain\/contents\//, "").split("/").map(decodeURIComponent).join("/");
    if (failOnSecond && written.length === 1) {
      res.writeHead(503, { "Content-Type": "application/json" }).end(JSON.stringify({ message: "Service Unavailable" }));
      return;
    }
    written.push(rel);
    res.writeHead(201, { "Content-Type": "application/json" }).end(JSON.stringify({ commit: { sha: "b".repeat(40) } }));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const src = { apiUrl: `http://127.0.0.1:${port}`, owner: "acme", name: "brain", branch: "main", token: "tok" };
  try {
    const planned = planBootstrapFiles({
      status: "empty_repo",
      identity: { sub: "user_1", emails: ["alice@example.com"] },
      issuerUrl: "https://issuer.example",
      username: "alice",
      isEmptyRepo: true,
    });
    assert.equal(planned[0].path, IDENTITIES_PATH);

    await assert.rejects(() => seedEmptyRepoFiles(src, planned, "init"), (err: unknown) => err instanceof GitHubWriteError && err.status === 503);
    assert.equal(written.includes(IDENTITIES_PATH), false);
    const recheck = inspectRepoBootstrap({
      identitiesText: null,
      usersText: null,
      hasRootPermissions: written.includes(".permissions"),
      identity: { sub: "user_1", emails: ["alice@example.com"] },
      issuerUrl: "https://issuer.example",
      isEmptyRepo: false,
    });
    assert.equal(recheck.status, "needs_bootstrap");

    written.length = 0;
    failOnSecond = false;
    await seedEmptyRepoFiles(src, planned, "init");
    assert.deepEqual(written, [".permissions", "README.md", IDENTITIES_PATH]);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

const verified = () => ({ login: "alice-gh" });

function routeDeps(overrides: Partial<BootstrapRouteDeps> = {}): BootstrapRouteDeps {
  return {
    appOrigin: () => "https://app.example",
    currentSession: async () => ({ userId: "usr_1", orgId: "org_1" }),
    isOrgAdmin: async () => true,
    currentIdentity: async () => ({ sub: "sub_1", emails: ["alice@example.com"] }),
    verifiedAccess: () => null,
    findOrgRepoById: async () => ({ id: "repo_1", installationId: 100, githubRepo: "acme/brain", defaultBranch: "main", enabled: true }),
    reviewDigest: (content) => reviewDigest(content, "k".repeat(32)),
    issuer: () => "https://issuer.example",
    githubWebUrl: () => "https://github.com",
    gatewayHead: async () => "a".repeat(40),
    readGatewayPolicyFile: async () => null,
    readGatewayAcl: async () => ({ permFiles: [], groupFiles: [] }),
    commitBootstrapAtHead: async () => ({ sha: "c".repeat(40) }),
    initializeViaGateway: async () => ({ sha: "s".repeat(40) }),
    statusOf: (err) => (err instanceof GitHubWriteError ? err.status : null),
    ...overrides,
  };
}

/** Opens the preview, then commits it with its digest, like the pop-up. */
async function reviewAndCommit(d: BootstrapRouteDeps, body: Record<string, unknown> = {}) {
  const seen = (await (await handleBootstrapGet(joinRequest(), "repo_1", d)).json()) as { digest?: string };
  return handleBootstrapPost(joinRequest({ confirm: true, ...body, digest: seen.digest }), "repo_1", d);
}

test("bootstrap route enforces authorization, ownership, enabled status, origin, and directory isolation", async () => {
  const getReq = (q = "") => new Request(`https://app.example/api/org/repos/repo_1/bootstrap${q}`);
  const postReq = (body: unknown, origin: string | null = "https://app.example") =>
    new Request("https://app.example/api/org/repos/repo_1/bootstrap", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...(origin ? { origin } : {}) },
      body: JSON.stringify(body),
    });

  let gatewayCalls = 0;
  const counted = routeDeps({
    gatewayHead: async () => { gatewayCalls++; return "a".repeat(40); },
  });

  // Unauthenticated, non-admin member, foreign repo, and disabled repo all get 404 with zero gateway calls.
  for (const override of [
    { currentSession: async () => null },
    { isOrgAdmin: async () => false },
    { findOrgRepoById: async () => null },
    { findOrgRepoById: async () => ({ id: "repo_1", installationId: 100, githubRepo: "acme/brain", defaultBranch: "main", enabled: false }) },
  ]) {
    const d = { ...counted, ...override };
    const g = await handleBootstrapGet(getReq(), "repo_1", d);
    assert.equal(g.status, 404);
    assert.deepEqual(await g.json(), { error: "not_found" });
    const p = await handleBootstrapPost(postReq({ confirm: true }), "repo_1", d);
    assert.equal(p.status, 404);
    assert.deepEqual(await p.json(), { error: "not_found" });
  }
  assert.equal(gatewayCalls, 0);

  // Origin, confirm, and username input checks on POST.
  assert.equal((await handleBootstrapPost(postReq({ confirm: true }, "https://evil.example"), "repo_1", routeDeps())).status, 403);
  assert.equal((await handleBootstrapPost(postReq({ confirm: true }, null), "repo_1", routeDeps())).status, 403);
  assert.equal((await handleBootstrapPost(postReq({ confirm: true }), "repo_1", routeDeps({ appOrigin: () => undefined }))).status, 403);
  assert.equal((await handleBootstrapPost(postReq({ confirm: true }), "repo_1", routeDeps({ appOrigin: () => "" }))).status, 403);
  assert.equal((await handleBootstrapPost(postReq({ confirm: false }), "repo_1", routeDeps())).status, 400);
  assert.equal((await handleBootstrapPost(postReq({ confirm: true, username: "agent-ci" }), "repo_1", routeDeps())).status, 400);

  // Workspace admin absent from an existing repository directory (needs_member): zero disclosure, zero ACL scan, 403 on POST.
  let aclScanned = false;
  let wrote = false;
  const existingDir = "version: 3\nidentities:\n  owner:\n    admin: true\n    iss: https://issuer.example\n    sub: sub_owner\n    email: secret-owner@example.com\n";
  const needsMemberDeps = routeDeps({
    readGatewayPolicyFile: async (_src, _sha, path) => (path === IDENTITIES_PATH ? existingDir : null),
    readGatewayAcl: async () => { aclScanned = true; return { permFiles: [], groupFiles: [] }; },
    commitBootstrapAtHead: async () => { wrote = true; return { sha: "c".repeat(40) }; },
    initializeViaGateway: async () => { wrote = true; return { sha: "s".repeat(40) }; },
  });
  const nmGet = await handleBootstrapGet(getReq(), "repo_1", needsMemberDeps);
  assert.equal(nmGet.status, 200);
  assert.equal(nmGet.headers.get("Cache-Control"), "no-store, private");
  const nmBodyText = await nmGet.text();
  assert.ok(!nmBodyText.includes("sub_owner"));
  assert.ok(!nmBodyText.includes("secret-owner@example.com"));
  const nmBody = JSON.parse(nmBodyText) as { status: string; canDirectCommit: boolean; proposedFiles: unknown[]; hasRootPermissions: unknown; directoryPath: unknown };
  assert.equal(nmBody.status, "needs_member");
  assert.equal(nmBody.canDirectCommit, false);
  assert.deepEqual(nmBody.proposedFiles, []);
  assert.equal(nmBody.hasRootPermissions, null);
  assert.equal(nmBody.directoryPath, null);
  assert.equal(aclScanned, false);

  const nmPost = await handleBootstrapPost(postReq({ confirm: true }), "repo_1", needsMemberDeps);
  assert.equal(nmPost.status, 403);
  assert.equal((await nmPost.json() as { error: string }).error, "unverified");
  assert.equal(wrote, false);

  // Missing branch returns 404 on both GET and POST; gateway refusal returns 403 no_write on POST.
  const missingDeps = routeDeps({ verifiedAccess: verified, gatewayHead: async () => { throw new GitHubWriteError(404, "Not Found"); } });
  assert.equal((await handleBootstrapGet(getReq(), "repo_1", missingDeps)).status, 404);
  assert.equal((await handleBootstrapPost(postReq({ confirm: true }), "repo_1", missingDeps)).status, 404);

  const noWriteGateway = routeDeps({ verifiedAccess: verified, gatewayHead: async () => { throw new GitHubWriteError(403, "denied"); } });
  const tokenRes = await handleBootstrapPost(postReq({ confirm: true }), "repo_1", noWriteGateway);
  assert.equal(tokenRes.status, 403);
  assert.equal((await tokenRes.json() as { error: string }).error, "no_write");

  // Authorized happy path on uninitialized repository.
  const okGet = await handleBootstrapGet(getReq(), "repo_1", routeDeps());
  assert.equal(okGet.status, 200);
  assert.equal(okGet.headers.get("Cache-Control"), "no-store, private");
  const okGetBody = (await okGet.json()) as { status: string; canDirectCommit: boolean; proposedFiles: { path: string }[] };
  assert.equal(okGetBody.status, "needs_bootstrap");
  assert.equal(okGetBody.canDirectCommit, true);
  assert.deepEqual(okGetBody.proposedFiles.map((f) => f.path), [IDENTITIES_PATH, ".permissions"]);

  const okPost = await reviewAndCommit(routeDeps({ verifiedAccess: verified }));
  assert.equal(okPost.status, 200);
  assert.deepEqual(await okPost.json(), {
    ok: true,
    commitSha: "c".repeat(40),
    commitUrl: `https://github.com/acme/brain/commit/${"c".repeat(40)}`,
    files: [IDENTITIES_PATH, ".permissions"],
    memberName: "alice",
  });
});

const JOIN_DIRECTORY = "# people\nversion: 3\nidentities:\n  owner:\n    admin: true\n    iss: https://issuer.example\n    sub: sub_owner\n    email: secret-owner@example.com\n";
const JOIN_PERMISSIONS = "version: 2\ngrants:\n  owner: write # keep\n";

function joinRequest(body?: unknown, query = "") {
  const url = `https://app.example/api/org/repos/repo_1/bootstrap${query}`;
  return body === undefined
    ? new Request(url)
    : new Request(url, { method: "POST", headers: { "Content-Type": "application/json", origin: "https://app.example" }, body: JSON.stringify(body) });
}

function joinDeps(files: Record<string, string>, overrides: Partial<BootstrapRouteDeps> = {}) {
  const commits: { operation: string; files: { path: string; text: string | null }[]; message: string }[] = [];
  const d = routeDeps({
    verifiedAccess: verified,
    readGatewayPolicyFile: async (_src, _sha, path) => files[path] ?? null,
    commitBootstrapAtHead: async (_src, _parent, changed, message, _author, operation) => {
      commits.push({ files: changed, message, operation });
      return { sha: "c".repeat(40) };
    },
    ...overrides,
  });
  return { d, commits };
}

test("without a GitHub proof nothing is written, even in a repository without a directory", async () => {
  let inspections = 0;
  const d = routeDeps({ gatewayHead: async () => { inspections++; return null; } });
  const res = await handleBootstrapPost(joinRequest({ confirm: true }), "repo_1", d);
  assert.equal(res.status, 403);
  assert.equal(((await res.json()) as { error: string }).error, "unverified");
  assert.equal(inspections, 0, "the gateway is never called");
});

test("the proof is asked for this person, workspace and repository", async () => {
  let target: unknown;
  await handleBootstrapGet(joinRequest(), "repo_1", routeDeps({ verifiedAccess: (_req, t) => { target = t; return null; } }));
  assert.deepEqual(target, { userId: "usr_1", orgId: "org_1", repoId: "repo_1", installationId: 100 });
});

test("a verified writer joins an existing directory as repository admin, and sees only their own lines", async () => {
  const { d, commits } = joinDeps({ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": JOIN_PERMISSIONS });
  const text = await (await handleBootstrapGet(joinRequest(), "repo_1", d)).text();
  for (const secret of ["sub_owner", "secret-owner@example.com", "# people", "# keep"]) assert.ok(!text.includes(secret), secret);
  const seen = JSON.parse(text) as { status: string; githubLogin: string; canDirectCommit: boolean; proposedFiles: { path: string; text: string }[] };
  assert.equal(seen.status, "needs_member");
  assert.equal(seen.githubLogin, "alice-gh");
  assert.equal(seen.canDirectCommit, true);
  assert.deepEqual(parseDocument(seen.proposedFiles[0].text).toJS(), { identities: { alice: { iss: "https://issuer.example", sub: "sub_1" } } });
  assert.deepEqual(parseDocument(seen.proposedFiles[1].text).toJS(), { grants: { alice: "admin" } });

  const res = await reviewAndCommit(d, { join: true });
  assert.equal(res.status, 200);
  assert.equal(commits.length, 1);
  assert.equal(commits[0].operation, "join");
  const [directory, permissions] = commits[0].files;
  assert.ok(directory.text!.startsWith("# people\n"));
  const people = (parseDocument(directory.text!).toJS() as { identities: Record<string, unknown> }).identities;
  // A repository admin through the root grant below, not through the directory.
  assert.deepEqual(people.alice, { iss: "https://issuer.example", sub: "sub_1" });
  assert.deepEqual(people.owner, { admin: true, iss: "https://issuer.example", sub: "sub_owner", email: "secret-owner@example.com" });
  assert.equal(permissions.path, ".permissions");
  assert.match(permissions.text!, /owner: write # keep/);
  assert.deepEqual(parseDocument(permissions.text!).toJS(), { version: 2, grants: { owner: "write", alice: "admin" } });
  assert.match(commits[0].message, /verified for alice-gh/);
  assert.match(commits[0].message, /^chore\(org\): add alice as repository admin/);
});

test("joining keeps inherit: false, creates a missing root file and moves a legacy directory", async () => {
  const closed = joinDeps({ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": "version: 2\ninherit: false\ngrants: {}\n" });
  assert.equal((await reviewAndCommit(closed.d, { join: true })).status, 200);
  assert.deepEqual(parseDocument(closed.commits[0].files[1].text!).toJS(), { version: 2, inherit: false, grants: { alice: "admin" } });

  const legacy = joinDeps({ ".org/users.yaml": "version: 2\nusers:\n  owner:\n    admin: true\n    email: o@example.com\n" });
  assert.equal((await reviewAndCommit(legacy.d, { join: true })).status, 200);
  assert.deepEqual(legacy.commits[0].files.map((f) => [f.path, f.text === null]), [[IDENTITIES_PATH, false], [".org/users.yaml", true], [".permissions", false]]);
  assert.deepEqual(parseDocument(legacy.commits[0].files[2].text!).toJS(), { version: 2, grants: { alice: "admin" } });
});

test("joining refuses a taken name, a leftover grant, and a root file the app can't edit", async () => {
  for (const [files, username] of [
    [{ [IDENTITIES_PATH]: JOIN_DIRECTORY }, "owner"],
    [{ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": "version: 2\ngrants:\n  ghost: read\n" }, "ghost"],
    [{ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": "version: 2\nfiles:\n  a.md:\n    grants: {}\n" }, "alice"],
  ] as [Record<string, string>, string][]) {
    const { d, commits } = joinDeps(files);
    const res = await handleBootstrapPost(joinRequest({ confirm: true, join: true, username }), "repo_1", d);
    assert.equal(res.status, 422, username);
    assert.equal(commits.length, 0);
  }
});

test("what is committed is what was reviewed: creating and joining never swap", async () => {
  const appeared = joinDeps({ [IDENTITIES_PATH]: JOIN_DIRECTORY });
  assert.equal((await handleBootstrapPost(joinRequest({ confirm: true }), "repo_1", appeared.d)).status, 403);
  assert.equal(appeared.commits.length, 0);

  const gone = joinDeps({});
  const res = await handleBootstrapPost(joinRequest({ confirm: true, join: true }), "repo_1", gone.d);
  assert.equal(res.status, 409);
  assert.equal(gone.commits.length, 0, "nothing is committed once the directory is gone");
});

test("a commit carries the digest of what was reviewed, hidden lines included", async () => {
  const files: Record<string, string> = { [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": JOIN_PERMISSIONS };
  const { d, commits } = joinDeps(files);
  const seen = (await (await handleBootstrapGet(joinRequest(), "repo_1", d)).json()) as { digest: string };
  const commit = async (digest?: string) => {
    const res = await handleBootstrapPost(joinRequest({ confirm: true, join: true, digest }), "repo_1", d);
    return [res.status, ((await res.json()) as { error?: string }).error];
  };
  assert.deepEqual(await commit(), [422, "invalid"]);

  // Someone else's line changes meanwhile: the person isn't shown it, and it still stops the commit.
  files[".permissions"] = JOIN_PERMISSIONS.replace("owner: write", "owner: read");
  assert.deepEqual(await commit(seen.digest), [409, "changed"]);
  files[".permissions"] = JOIN_PERMISSIONS;
  files[IDENTITIES_PATH] = JOIN_DIRECTORY.replace("sub_owner", "sub_other");
  assert.deepEqual(await commit(seen.digest), [409, "changed"]);
  assert.equal(commits.length, 0);

  files[IDENTITIES_PATH] = JOIN_DIRECTORY;
  assert.deepEqual(await commit(seen.digest), [200, undefined]);
  assert.equal(commits.length, 1);

  // Nothing to commit without a proof: no digest either.
  const unproven = (await (await handleBootstrapGet(joinRequest(), "repo_1", { ...d, verifiedAccess: () => null })).json()) as { digest?: string };
  assert.equal(unproven.digest, undefined);
});

test("a verified writer still can't touch an invalid directory", async () => {
  const { d, commits } = joinDeps({ [IDENTITIES_PATH]: "version: 3\nidentities: [\n" });
  assert.equal((await handleBootstrapPost(joinRequest({ confirm: true, join: true }), "repo_1", d)).status, 422);
  assert.equal(commits.length, 0);
});

test("a new repository grants its creator admin on the root", () => {
  const files = planBootstrapFiles({ status: "empty_repo", identity: { sub: "u" }, issuerUrl: "https://issuer.example", username: "alice", isEmptyRepo: true });
  assert.deepEqual(parseDocument(files.find((f) => f.path === ".permissions")!.text).toJS(), { version: 2, grants: { "@all": "read", alice: "admin" } });
});

async function diffOf(files: Record<string, string>) {
  const text = await (await handleBootstrapGet(joinRequest(), "repo_1", joinDeps(files).d)).text();
  return { text, diff: (JSON.parse(text) as { diff: FileDiff[] }).diff };
}
const added = (f: FileDiff) => f.lines.filter((l) => l.kind === "add").map((l) => l.text);

test("the diff of a new directory is the files themselves", async () => {
  const { diff } = await diffOf({});
  assert.deepEqual(diff.map((f) => [f.path, f.created]), [[IDENTITIES_PATH, true], [".permissions", true]]);
  assert.deepEqual(added(diff[1]), ["version: 2", "grants:", '  "@all": read', "  alice: admin"]);
});

test("the diff of a join shows the caller's lines only, and counts what it hides", async () => {
  const { text, diff } = await diffOf({ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": JOIN_PERMISSIONS });
  for (const secret of ["owner", "# people", "# keep"]) assert.ok(!JSON.stringify(diff).includes(secret), secret);
  assert.ok(!text.includes("sub_owner"));
  assert.deepEqual(added(diff[0]), ["  alice:", "    iss: https://issuer.example", "    sub: sub_1"]);
  assert.deepEqual(added(diff[1]), ['  "alice": admin']);
  assert.deepEqual(diff.map((f) => f.hidden), [0, 0]);
  assert.equal(diff[0].lines[0].kind, "gap");

  // Odd spacing gets normalized: those lines change too, and are announced without being shown.
  const odd = await diffOf({ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": "version: 2\ngrants:\n    hidden-person:   write\n" });
  assert.ok(!odd.text.includes("hidden-person"));
  assert.ok(odd.diff[1].hidden! > 0);

  const legacy = await diffOf({ ".org/users.yaml": "version: 2\nusers:\n  owner:\n    admin: true\n    email: o@example.com\n" });
  assert.equal(legacy.diff[0].from, ".org/users.yaml");
  assert.ok(!JSON.stringify(legacy.diff).includes("o@example.com"));
  assert.equal(legacy.diff[1].created, true);
});

test("without a GitHub proof there is no diff of an existing directory", async () => {
  const d = routeDeps({ readGatewayPolicyFile: async (_s, _sha, path) => (path === IDENTITIES_PATH ? JOIN_DIRECTORY : null) });
  assert.deepEqual(((await (await handleBootstrapGet(joinRequest(), "repo_1", d)).json()) as { diff: unknown }).diff, []);
});

test("a root .permissions the app can't rewrite is a conflict, not a crash", () => {
  const existingAcl = { permFiles: [{ path: ".permissions", text: 'version: 2\ngrants:\n  "@all": read\nfiles:\n  "a.md":\n    inherit: false\n    grants: {}\n' }], groupFiles: [] };
  assert.ok(existingAclProblems(existingAcl).some((p) => p.startsWith(".permissions:")));
});

test("joining preserves the existing root policy version and legacy settings", async () => {
  const { d, commits } = joinDeps({ [IDENTITIES_PATH]: JOIN_DIRECTORY, ".permissions": "version: 1\npush_mode: direct\ngrants: {owner: write}\n" });
  assert.equal((await reviewAndCommit(d, { join: true })).status, 200);
  assert.deepEqual(parseDocument(commits[0].files[1].text!).toJS(), { version: 1, push_mode: "direct", grants: { owner: "write", alice: "admin" } });
});

test("web onboarding plans match the gateway contract byte for byte", async t => {
  const fixture = JSON.parse(readFileSync(new URL("../../server/crates/gateway/tests/fixtures/onboarding.json", import.meta.url), "utf8"));
  const input = { username: fixture.username, issuerUrl: fixture.caller.iss, identity: fixture.caller };
  assert.deepEqual(fixture.cases.map(c => c.name), ["empty", "plain", "root_with_comments", "join_identities", "join_users"]);
  for (const { name, operation, before, files } of fixture.cases) {
    await t.test(name, () => {
      const directory = [IDENTITIES_PATH, ".org/users.yaml"].find(path => Object.hasOwn(before, path));
      const root = before[".permissions"];
      assert.equal(operation, directory ? "join" : "commit");
      const planned = directory
        ? planJoinFiles({ ...input, directory: { path: directory, text: before[directory] }, permissionsText: root ?? null }).files
        : planBootstrapFiles({
            ...input, isEmptyRepo: !Object.keys(before).length, hasPermissions: root !== undefined,
            existingAcl: { permFiles: root ? [{ path: ".permissions", text: root }] : [], groupFiles: [] },
          });
      assert.deepEqual(planned, files);
    });
  }
});
