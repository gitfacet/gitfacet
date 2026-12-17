// node --test lib/repo-token.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isValidMachineId,
  isValidRepo,
  normalizeRepo,
  resolveRepoToken,
  type RepoRow,
  type RepoTokenDeps,
} from "./repo-token.ts";
import { ForbiddenError } from "./errors.ts";

const ROW: RepoRow = {
  workspaceId: "8a6f0c2e-0000-4000-8000-000000000001",
  workspaceSlug: "acme",
  githubRepo: "acme/docs",
  githubRepoId: 42,
  installationId: 7,
  defaultBranch: "main",
};

function deps(over: Partial<RepoTokenDeps> = {}): RepoTokenDeps {
  return {
    listUserOrgIds: async (u) => (u === "user_alice" ? ["org_acme"] : []),
    findRepoForOrgs: async (repo, orgs) =>
      repo === "acme/docs" && orgs.includes("org_acme") ? ROW : null,
    findRepoForMachine: async () => null,
    getRepoToken: async () => ({
      token: "ghs_TESTTOKEN",
      expiresAt: "2026-12-09T15:04:05Z",
    }),
    ...over,
  };
}

test("normalizeRepo: human inputs", () => {
  assert.equal(normalizeRepo("Acme/Docs"), "acme/docs");
  assert.equal(normalizeRepo("https://github.com/acme/docs.git"), "acme/docs");
  assert.equal(normalizeRepo("acme"), null);
  assert.equal(normalizeRepo("../etc/passwd"), null);
});

test("isValidRepo: SEC-24.3 (E5)", () => {
  assert.ok(isValidRepo("acme/docs"));
  assert.ok(isValidRepo("acme/my.repo_1-x"));
  for (const bad of [
    "./docs",
    "../docs",
    "acme/.",
    "acme/..",
    ".acme/docs",
    "acme/.hidden",
    "acme/docs.git",
    "acme.git/docs",
    "a/b/c",
    "Acme/Docs",
    "acme/",
    `a/${"x".repeat(139)}`,
  ]) {
    assert.equal(isValidRepo(bad), false, bad);
  }
  assert.ok(isValidRepo(`a/${"x".repeat(138)}`)); // 140 characters
});

test("machine ids use the strict format", () => {
  assert.equal(isValidMachineId("mch_agent1"), true);
  assert.equal(isValidMachineId("mch_"), false);
  assert.equal(isValidMachineId("user_agent1"), false);
  assert.equal(isValidMachineId(`mch_${"a".repeat(256)}`), false);
});

test("machine resolution uses only the repository ownership query", async () => {
  let lookups = 0;
  let machine = 0;
  const d = deps({
    listUserOrgIds: async () => (
      lookups++,
      (() => {
        throw new Error("must not look up organizations");
      })()
    ),
    findRepoForMachine: async (id, repo, workspace) => {
      machine++;
      return id === "mch_agent1" && repo === "acme/docs" && workspace === "acme"
        ? ROW
        : null;
    },
  });
  const ok = await resolveRepoToken(
    { user_id: "mch_agent1", workspace: "acme", repo: "acme/docs" },
    d,
  );
  assert.equal(ok.status, 200);
  assert.equal(lookups, 0);
  assert.equal(machine, 1);
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "mch_other", workspace: "globex", repo: "acme/docs" },
        d,
      )
    ).status,
    403,
  );
  assert.equal(machine, 2);
});

test("200: exact fields of interface I4", async () => {
  const r = await resolveRepoToken(
    { user_id: "user_alice", repo: "acme/docs" },
    deps(),
  );
  assert.equal(r.status, 200);
  assert.deepEqual(Object.keys(r.body).sort(), [
    "branch",
    "expires_at",
    "repo",
    "token",
    "workspace_id",
    "workspace_slug",
  ]);
  assert.deepEqual(r.body, {
    workspace_id: ROW.workspaceId,
    workspace_slug: "acme",
    repo: "acme/docs",
    branch: "main",
    token: "ghs_TESTTOKEN",
    expires_at: "2026-12-09T15:04:05Z",
  });
});

test("400: malformed user_id, repo, or refresh", async () => {
  for (const input of [
    { user_id: "alice", repo: "acme/docs" },
    { user_id: "user_alice" },
    { user_id: "user_alice", repo: "acme/../x" },
    { user_id: "user_alice", repo: "acme/.git" },
    { user_id: "user_alice", repo: 3 },
    { user_id: "user_alice", repo: "acme/docs", refresh: "yes" },
  ]) {
    const r = await resolveRepoToken(input, deps());
    assert.equal(r.status, 400, JSON.stringify(input));
    assert.equal((r.body as { error: string }).error, "invalid_request");
  }
});

test("identical 403 and constant cost: unknown, disabled, suspended, non-member", async () => {
  // Disabled and suspended are filtered by the single SQL query: fake Postgres returns null.
  const calls = { orgs: 0, pg: 0 };
  const counting = (
    rowFor: (repo: string, orgs: string[]) => RepoRow | null,
  ): RepoTokenDeps =>
    deps({
      listUserOrgIds: async (u) => (
        calls.orgs++,
        u === "user_alice" ? ["org_acme"] : []
      ),
      findRepoForOrgs: async (repo, orgs) => (calls.pg++, rowFor(repo, orgs)),
    });
  const cases: [string, RepoTokenDeps, string, string][] = [
    ["unknown", counting(() => null), "user_alice", "acme/other"],
    ["disabled", counting(() => null), "user_alice", "acme/docs"],
    ["suspended", counting(() => null), "user_alice", "acme/docs"],
    [
      "non-member",
      counting((repo, orgs) => (orgs.includes("org_acme") ? ROW : null)),
      "user_mallory",
      "acme/docs",
    ],
  ];
  const seen: string[] = [];
  for (const [name, d, user, repo] of cases) {
    const before = { ...calls };
    const r = await resolveRepoToken({ user_id: user, repo }, d);
    assert.deepEqual(r, { status: 403, body: { error: "forbidden" } }, name);
    assert.equal(
      calls.orgs - before.orgs,
      1,
      `${name}: one organization lookup`,
    );
    assert.equal(calls.pg - before.pg, 1, `${name}: one Postgres query`);
    seen.push(JSON.stringify(r));
  }
  assert.equal(new Set(seen).size, 1);
});

test("refresh is forwarded to the token provider", async () => {
  const seen: boolean[] = [];
  const d = deps({
    getRepoToken: async (_r, o) => (
      seen.push(o.refresh),
      { token: "ghs_X", expiresAt: "2026-12-09T15:04:05Z" }
    ),
  });
  await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, d);
  await resolveRepoToken(
    { user_id: "user_alice", repo: "acme/docs", refresh: true },
    d,
  );
  assert.deepEqual(seen, [false, true]);
});

test("503 if the auth store, Postgres, or GitHub fails; 403 if GitHub forbids", async () => {
  const quiet = () => {};
  const boom = async () => {
    throw new Error("down");
  };
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "user_alice", repo: "acme/docs" },
        deps({ listUserOrgIds: boom }),
        quiet,
      )
    ).status,
    503,
  );
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "user_alice", repo: "acme/docs" },
        deps({ findRepoForOrgs: boom }),
        quiet,
      )
    ).status,
    503,
  );
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "user_alice", repo: "acme/docs" },
        deps({ getRepoToken: boom }),
        quiet,
      )
    ).status,
    503,
  );
  const forbid = async () => {
    throw new ForbiddenError();
  };
  assert.deepEqual(
    await resolveRepoToken(
      { user_id: "user_alice", repo: "acme/docs" },
      deps({ getRepoToken: forbid }),
      quiet,
    ),
    {
      status: 403,
      body: { error: "forbidden" },
    },
  );
});

test("workspace: the lookup is limited to the workspace named by the clone URL", async () => {
  const seen: (string | null)[] = [];
  const d = deps({
    findRepoForOrgs: async (repo, orgs, workspace) => {
      seen.push(workspace);
      return repo === "acme/docs" &&
        orgs.includes("org_acme") &&
        (workspace === null || workspace === "acme")
        ? ROW
        : null;
    },
  });
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "user_alice", workspace: "Acme", repo: "acme/docs" },
        d,
      )
    ).status,
    200,
  );
  assert.equal(
    (
      await resolveRepoToken(
        { user_id: "user_alice", workspace: "globex", repo: "acme/docs" },
        d,
      )
    ).status,
    403,
  );
  assert.equal(
    (await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, d))
      .status,
    200,
  );
  assert.deepEqual(seen, ["acme", "globex", null]);
  for (const bad of ["", "a", "-acme", "ac_me", "a/b", 42, true]) {
    const r = await resolveRepoToken(
      { user_id: "user_alice", workspace: bad, repo: "acme/docs" },
      d,
    );
    assert.equal(r.status, 400, String(bad));
  }
});

test("managed GitHub response exposes the public slug and opaque upstream repository", async () => {
  const managed: RepoRow = {
    ...ROW,
    storageProvider: "managed_github",
    githubRepo: "acme/workspace",
    upstreamRepo: "gitfacet-repos/r-0123456789abcdefghjkmnpqrs",
  };
  const result = await resolveRepoToken(
    { user_id: "user_alice", repo: "acme/workspace" },
    deps({
      findRepoForOrgs: async () => managed,
    }),
  );
  assert.equal(result.status, 200);
  assert.equal(result.body.repo, "acme/workspace");
  assert.equal(
    result.body.upstream_repo,
    "gitfacet-repos/r-0123456789abcdefghjkmnpqrs",
  );
});

test("managed GitHub tokens fail closed when upstream repository metadata is invalid", async () => {
  for (const upstreamRepo of [undefined, "gitfacet-repos/not-opaque"]) {
    const result = await resolveRepoToken(
      { user_id: "user_alice", repo: "acme/docs" },
      deps({
        findRepoForOrgs: async () => ({
          ...ROW,
          storageProvider: "managed_github",
          upstreamRepo,
        }),
      }),
    );
    assert.equal(result.status, 503);
  }
});

test("byo GitHub responses omit upstream_repo", async () => {
  const result = await resolveRepoToken(
    { user_id: "user_alice", repo: "acme/docs" },
    deps(),
  );
  assert.equal(result.status, 200);
  assert.equal("upstream_repo" in result.body, false);
});
