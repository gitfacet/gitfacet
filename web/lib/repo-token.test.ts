// node --test lib/repo-token.test.ts
import { createHash, createHmac, randomUUID } from "node:crypto";
import { handleRepoAccessRequest } from "./internal-api.ts";
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  isValidMachineId,
  isValidRepo,
  normalizeRepo,
  resolveRepoAccess,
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

const internalSecret = "test-internal-secret-0123456789abcdef";
function accessRequest(user: string, timestamp = Math.floor(Date.now() / 1000)) {
  const path = "/api/internal/repo-access";
  const nonce = randomUUID();
  const body = JSON.stringify({ user_id: user, workspace: "acme", repo: "acme/docs" });
  const digest = createHash("sha256").update(body).digest("hex");
  const mac = createHmac("sha256", internalSecret)
    .update(["POST", path, timestamp, nonce, digest].join("\n")).digest("hex");
  return new Request("https://web.test" + path, {
    method: "POST",
    body,
    headers: {
      authorization: "Bearer " + internalSecret,
      "content-type": "application/json",
      "x-gitfacet-timestamp": String(timestamp),
      "x-gitfacet-nonce": nonce,
      "x-gitfacet-signature": "sha256=" + mac,
    },
  });
}

test("repo-access returns only the authorized member or machine binding and rejects replay", async () => {
  const upstream = "gitfacet-repos/r-0123456789abcdefghjkmnpqrs";
  let mints = 0;
  const d = deps({
    findRepoForMachine: async (id, repo, workspace) =>
      id === "mch_agent" && repo === ROW.githubRepo && workspace === "acme"
        ? { ...ROW, storageProvider: "managed_github", upstreamRepo: upstream }
        : null,
    getRepoToken: async () => { mints++; throw new Error("unexpected mint"); },
  });
  const env = { current: internalSecret };
  for (const user of ["user_alice", "mch_agent"]) {
    const req = accessRequest(user);
    const res = await handleRepoAccessRequest(req.clone(), d, env);
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("cache-control"), "no-store");
    const text = await res.text();
    assert.doesNotMatch(text, /token|expires_at|ghs_|PRIVATE KEY|eyJ/);
    assert.deepEqual(JSON.parse(text), {
      workspace_id: ROW.workspaceId,
      workspace_slug: "acme",
      repo: "acme/docs",
      upstream_repo: user === "mch_agent" ? upstream : "acme/docs",
      default_branch: "main",
      storage_provider: user === "mch_agent" ? "managed_github" : "byo_github",
      installation_id: 7,
      github_repo_id: 42,
    });
    assert.equal((await handleRepoAccessRequest(req, d, env)).status, 401);
  }
  assert.equal(mints, 0);
});

test("repo-access requires a fresh signature bound to the exact route before any lookup", async () => {
  const unsigned = accessRequest("user_alice");
  for (const key of ["timestamp", "nonce", "signature"]) unsigned.headers.delete("x-gitfacet-" + key);
  const wrongPath = accessRequest("user_alice");
  const requests = [
    unsigned,
    accessRequest("user_alice", 1),
    new Request("https://web.test/api/internal/repo-token", wrongPath),
  ];
  let lookups = 0;
  const d = deps({ listUserOrgIds: async () => { lookups++; return []; } });
  for (const req of requests) {
    const response = await handleRepoAccessRequest(req, d, { current: internalSecret, signingRequired: false });
    assert.equal(response.status, 401);
  }
  assert.equal(lookups, 0);
});

test("repo-access and repo-token have identical opaque authorization denials", async () => {
  for (const [reason, user, d] of [
    ["unknown", "user_alice", deps({ findRepoForOrgs: async () => null })],
    ["disabled", "user_alice", deps({ findRepoForOrgs: async () => null })],
    ["suspended", "user_alice", deps({ findRepoForOrgs: async () => null })],
    ["unprovisioned", "user_alice", deps({ findRepoForOrgs: async () => null })],
    ["missing id", "user_alice", deps({ findRepoForOrgs: async () => ({ ...ROW, installationId: 0 }) })],
    ["wrong tenant", "user_alice", deps({ findRepoForOrgs: async () => ({ ...ROW, workspaceSlug: "other" }) })],
    ["non-member", "user_mallory", deps()],
    ["unauthorized machine", "mch_other", deps()],
  ] as const) {
    const input = { user_id: user, workspace: "acme", repo: "acme/docs" };
    const result = await resolveRepoAccess(input, d);
    assert.deepEqual(result, { status: 403, body: { error: "forbidden" } }, reason);
    assert.deepEqual(result, await resolveRepoToken(input, d), reason);
  }
});

test("repo-access keeps untrusted credentials out of database arguments, errors and logs", async () => {
  const credential = "ghs_sentinel_do_not_log";
  const input = {
    user_id: "user_alice", repo: "acme/docs", workspace: "acme",
    token: credential, github_token: credential, private_key: credential,
  };
  const queries: unknown[][] = [];
  const logs: unknown[][] = [];
  const d = deps({
    findRepoForOrgs: async (...args) => {
      queries.push(args);
      throw new Error(credential);
    },
  });
  const result = await resolveRepoAccess(input, d, (...args) => logs.push(args));
  assert.deepEqual(queries, [["acme/docs", ["org_acme"], "acme"]]);
  assert.deepEqual(result, { status: 503, body: { error: "unavailable" } });
  assert.deepEqual(logs, [["repository authorization unavailable"]]);
  const success = await resolveRepoAccess(input, deps({
    findRepoForOrgs: async () => ({ ...ROW, token: credential, private_key: credential }),
  }));
  assert.equal(success.status, 200);
  assert.ok(!JSON.stringify(success).includes(credential));
});
