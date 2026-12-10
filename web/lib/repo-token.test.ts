// node --test lib/repo-token.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import { isValidRepo, normalizeRepo, resolveRepoToken, type RepoRow, type RepoTokenDeps } from "./repo-token.ts";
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
    findRepoForOrgs: async (repo, orgs) => (repo === "acme/docs" && orgs.includes("org_acme") ? ROW : null),
    getRepoToken: async () => ({ token: "ghs_TESTTOKEN", expiresAt: "2026-12-09T15:04:05Z" }),
    ...over,
  };
}

test("normalizeRepo : saisies humaines", () => {
  assert.equal(normalizeRepo("Acme/Docs"), "acme/docs");
  assert.equal(normalizeRepo("https://github.com/acme/docs.git"), "acme/docs");
  assert.equal(normalizeRepo("acme"), null);
  assert.equal(normalizeRepo("../etc/passwd"), null);
});

test("isValidRepo : SEC-24.3 (E5)", () => {
  assert.ok(isValidRepo("acme/docs"));
  assert.ok(isValidRepo("acme/my.repo_1-x"));
  for (const bad of ["./docs", "../docs", "acme/.", "acme/..", ".acme/docs", "acme/.hidden", "acme/docs.git", "acme.git/docs", "a/b/c", "Acme/Docs", "acme/", `a/${"x".repeat(139)}`]) {
    assert.equal(isValidRepo(bad), false, bad);
  }
  assert.ok(isValidRepo(`a/${"x".repeat(138)}`)); // 140 caractères
});

test("200 : champs exacts de l'interface I4", async () => {
  const r = await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, deps());
  assert.equal(r.status, 200);
  assert.deepEqual(Object.keys(r.body).sort(), ["branch", "expires_at", "repo", "token", "workspace_id", "workspace_slug"]);
  assert.deepEqual(r.body, {
    workspace_id: ROW.workspaceId,
    workspace_slug: "acme",
    repo: "acme/docs",
    branch: "main",
    token: "ghs_TESTTOKEN",
    expires_at: "2026-12-09T15:04:05Z",
  });
});

test("400 : user_id, repo ou refresh mal formés", async () => {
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

test("403 identique et coût constant : inconnu, désactivé, suspendu, non-membre", async () => {
  // Désactivé et suspendu sont filtrés par la requête SQL unique : le faux Postgres répond null.
  const calls = { clerk: 0, pg: 0 };
  const counting = (rowFor: (repo: string, orgs: string[]) => RepoRow | null): RepoTokenDeps =>
    deps({
      listUserOrgIds: async (u) => (calls.clerk++, u === "user_alice" ? ["org_acme"] : []),
      findRepoForOrgs: async (repo, orgs) => (calls.pg++, rowFor(repo, orgs)),
    });
  const cases: [string, RepoTokenDeps, string, string][] = [
    ["inconnu", counting(() => null), "user_alice", "acme/other"],
    ["désactivé", counting(() => null), "user_alice", "acme/docs"],
    ["suspendu", counting(() => null), "user_alice", "acme/docs"],
    ["non-membre", counting((repo, orgs) => (orgs.includes("org_acme") ? ROW : null)), "user_mallory", "acme/docs"],
  ];
  const seen: string[] = [];
  for (const [name, d, user, repo] of cases) {
    const before = { ...calls };
    const r = await resolveRepoToken({ user_id: user, repo }, d);
    assert.deepEqual(r, { status: 403, body: { error: "forbidden" } }, name);
    assert.equal(calls.clerk - before.clerk, 1, `${name} : un appel Clerk`);
    assert.equal(calls.pg - before.pg, 1, `${name} : une requête Postgres`);
    seen.push(JSON.stringify(r));
  }
  assert.equal(new Set(seen).size, 1);
});

test("refresh est transmis au fournisseur de jetons", async () => {
  const seen: boolean[] = [];
  const d = deps({ getRepoToken: async (_r, o) => (seen.push(o.refresh), { token: "ghs_X", expiresAt: "2026-12-09T15:04:05Z" }) });
  await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, d);
  await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs", refresh: true }, d);
  assert.deepEqual(seen, [false, true]);
});

test("503 si Clerk, Postgres ou GitHub échoue ; 403 si GitHub refuse", async () => {
  const quiet = () => {};
  const boom = async () => {
    throw new Error("down");
  };
  assert.equal((await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, deps({ listUserOrgIds: boom }), quiet)).status, 503);
  assert.equal((await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, deps({ findRepoForOrgs: boom }), quiet)).status, 503);
  assert.equal((await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, deps({ getRepoToken: boom }), quiet)).status, 503);
  const forbid = async () => {
    throw new ForbiddenError();
  };
  assert.deepEqual(await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, deps({ getRepoToken: forbid }), quiet), {
    status: 403,
    body: { error: "forbidden" },
  });
});

test("workspace: the lookup is limited to the workspace named by the clone URL", async () => {
  const seen: (string | null)[] = [];
  const d = deps({
    findRepoForOrgs: async (repo, orgs, workspace) => {
      seen.push(workspace);
      return repo === "acme/docs" && orgs.includes("org_acme") && (workspace === null || workspace === "acme") ? ROW : null;
    },
  });
  assert.equal((await resolveRepoToken({ user_id: "user_alice", workspace: "Acme", repo: "acme/docs" }, d)).status, 200);
  assert.equal((await resolveRepoToken({ user_id: "user_alice", workspace: "globex", repo: "acme/docs" }, d)).status, 403);
  assert.equal((await resolveRepoToken({ user_id: "user_alice", repo: "acme/docs" }, d)).status, 200);
  assert.deepEqual(seen, ["acme", "globex", null]);
  for (const bad of ["", "a", "-acme", "ac_me", "a/b", 42, true]) {
    const r = await resolveRepoToken({ user_id: "user_alice", workspace: bad, repo: "acme/docs" }, d);
    assert.equal(r.status, 400, String(bad));
  }
});
