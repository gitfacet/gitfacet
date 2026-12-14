// Proof of a person's own GitHub write access, offline.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createGitHubClient, GitHubHttpError, type RepoAccess } from "./github-app.ts";
import { ACCESS_COOKIE, accessRefusal, handleAccessCallback, isAccessState, PROOF_COOKIE, returnPath, setupPath, startAccessCheck, verifiedLogin, type AccessDeps } from "./github-access.ts";
import { ACCOUNT_PROOF_COOKIE } from "./github-install.ts";
import { createAccessProof, createAccessState, createAccountProof, createInstallState, verifyAccessProof, verifyInstallState } from "./github-state.ts";

const SECRET = "state-secret-0123456789abcdef0123456789";
const NOW = 1_800_000_000;
const WRITER: RepoAccess = { id: 42, push: true, admin: false, branchProtected: false };
const session = { userId: "user_a", orgId: "org_a" };

function deps(access: RepoAccess | null | Error = WRITER, overrides: Partial<AccessDeps> = {}) {
  const revoked: string[] = [];
  const asked: unknown[] = [];
  const d: AccessDeps = {
    github: {
      exchangeCode: async () => "user-token",
      getUser: async () => ({ id: 9, login: "alice-gh" }),
      getRepoAccess: async (...args) => {
        asked.push(args);
        if (access instanceof Error) throw access;
        return access;
      },
      revokeUserToken: async (t) => void revoked.push(t),
    },
    isOrgAdmin: async () => true,
    findRepo: async (orgId, id) => (orgId === "org_a" && id === "repo_1" ? { id, githubRepo: "acme/brain", githubRepoId: 42, defaultBranch: "main", enabled: true } : null),
    stateSecret: SECRET,
    clientId: "client",
    webUrl: "https://github.example",
    appUrl: "https://app.example",
    nowSec: () => NOW,
    log: () => {},
    ...overrides,
  };
  return { d, revoked, asked };
}

function callback(d: AccessDeps, opts: { code?: string | null; userId?: string; nonce?: string | null } = {}) {
  const { state, nonce } = createAccessState("user_a", "org_a", "repo_1", SECRET, NOW);
  return handleAccessCallback({ code: opts.code === undefined ? "code" : opts.code, state }, { userId: opts.userId ?? "user_a" }, opts.nonce === undefined ? nonce : opts.nonce, d);
}

test("only a workspace admin starts a check, for an enabled repository of their workspace", async () => {
  const { d } = deps();
  const out = await startAccessCheck(session, "repo_1", null, d);
  const url = new URL(out!.redirect);
  assert.equal(`${url.origin}${url.pathname}`, "https://github.example/login/oauth/authorize");
  assert.equal(url.searchParams.get("redirect_uri"), "https://app.example/api/github/callback");
  assert.ok(isAccessState(url.searchParams.get("state")));
  assert.equal(out!.cookies[0].name, ACCESS_COOKIE);

  assert.equal(await startAccessCheck(null, "repo_1", null, d), null);
  assert.equal(await startAccessCheck({ userId: "user_a", orgId: null }, "repo_1", null, d), null);
  assert.equal(await startAccessCheck(session, "repo_2", null, d), null);
  assert.equal(await startAccessCheck(session, "repo_1", null, { ...d, isOrgAdmin: async () => false }), null);
});

test("a writer gets a proof bound to them, the workspace and the repository; the token is revoked", async () => {
  const { d, revoked, asked } = deps();
  const out = await callback(d);
  assert.equal(out.redirect, "/onboarding?step=repos&setup=repo_1");
  assert.deepEqual(asked, [["user-token", "acme/brain", "main"]]);
  assert.deepEqual(revoked, ["user-token"]);
  const proof = out.cookies.find((c) => c.name === PROOF_COOKIE)!;
  assert.equal(proof.path, "/api/org/repos");
  const ok = { secret: SECRET, nowSec: NOW, userId: "user_a", orgId: "org_a", repoId: "repo_1" };
  assert.equal(verifyAccessProof(proof.value, ok)?.g.login, "alice-gh");
  for (const other of [{ userId: "user_b" }, { orgId: "org_b" }, { repoId: "repo_2" }, { nowSec: NOW + 601 }, { secret: "x".repeat(40) }])
    assert.equal(verifyAccessProof(proof.value, { ...ok, ...other }), null, JSON.stringify(other));
});

test("no proof without write access, and the token is still revoked", async () => {
  for (const [access, error] of [
    [null, "no_write_access"],
    [{ ...WRITER, push: false }, "no_write_access"],
    [{ ...WRITER, id: 43 }, "no_write_access"],
    [{ ...WRITER, branchProtected: true }, "branch_protected"],
    [new GitHubHttpError(502, "x"), "github_unavailable"],
  ] as const) {
    const { d, revoked } = deps(access);
    const out = await callback(d);
    assert.equal(out.redirect, `/onboarding?step=repos&setup=repo_1&github_error=${error}`);
    assert.deepEqual(out.cookies.filter((c) => c.name === PROOF_COOKIE).map((c) => [c.value, c.maxAge]), [["", 0]], "an earlier proof is cancelled");
    assert.ok(out.cookies.some((c) => c.name === ACCOUNT_PROOF_COOKIE && c.maxAge === 0), "and the one from connecting GitHub");
    assert.deepEqual(revoked, ["user-token"]);
  }
  assert.equal(accessRefusal({ ...WRITER, admin: true, branchProtected: true }, 42), null, "a GitHub admin controls the protection");
});

test("callback refused: other user, missing cookie, declined, lost workspace role", async () => {
  const { d, asked } = deps();
  for (const out of [await callback(d, { userId: "user_b" }), await callback(d, { nonce: null }), await callback(d, { code: null }), await callback({ ...d, isOrgAdmin: async () => false })])
    assert.ok(!out.cookies.some((c) => c.name === PROOF_COOKIE && c.value), out.redirect);
  assert.equal(asked.length, 0);
});

test("states and proofs are not interchangeable", () => {
  const access = createAccessState("user_a", "org_a", "repo_1", SECRET, NOW);
  assert.equal(verifyInstallState(access.state, { secret: SECRET, nowSec: NOW, cookieNonce: access.nonce, sessionUserId: "user_a" }), null);
  assert.equal(isAccessState(createInstallState("user_a", "org_a", SECRET, NOW).state), false);
  assert.equal(verifyAccessProof(access.state, { secret: SECRET, nowSec: NOW, userId: "user_a", orgId: "org_a", repoId: "repo_1" }), null);
  assert.ok(createAccessProof("user_a", "org_a", "repo_1", { id: 1, login: "a" }, SECRET, NOW).startsWith("p1."));
});

test("getRepoAccess asks GitHub as the person, and reads branch protection and rulesets", async () => {
  const ask = (routes: Record<string, [number, unknown]>) => {
    const auth = new Set<string>();
    const client = createGitHubClient({
      apiUrl: "https://api.example",
      webUrl: "https://github.example",
      fetch: async (url, init) => {
        auth.add((init!.headers as Record<string, string>).Authorization);
        const [status, body] = routes[url.replace("https://api.example/repos/acme/brain", "").split("?")[0]] ?? [500, {}];
        return new Response(JSON.stringify(body), { status });
      },
    });
    return client.getRepoAccess("user-token", "acme/brain", "release/1").then((r) => (assert.deepEqual([...auth], ["Bearer user-token"]), r));
  };
  const writer: [number, unknown] = [200, { id: 42, permissions: { push: true, admin: false } }];
  const B = "/branches/release%2F1";
  const R = "/rules/branches/release%2F1";
  assert.equal(await ask({ "": [404, {}] }), null);
  assert.equal((await ask({ "": [200, { id: 42, permissions: { pull: true } }] }))!.push, false);
  assert.equal((await ask({ "": [200, { id: 42, archived: true, permissions: { push: true } }] }))!.push, false);
  assert.deepEqual(await ask({ "": writer, [B]: [200, { protected: false }], [R]: [200, [{ type: "deletion" }]] }), WRITER);
  assert.equal((await ask({ "": writer, [B]: [200, { protected: true }], [R]: [200, []] }))!.branchProtected, true);
  assert.equal((await ask({ "": writer, [B]: [200, { protected: false }], [R]: [200, [{ type: "pull_request" }]] }))!.branchProtected, true);
  assert.deepEqual(await ask({ "": writer, [B]: [404, {}], [R]: [403, {}] }), WRITER);
  await assert.rejects(ask({ "": writer, [B]: [200, { protected: false }], [R]: [500, {}] }), GitHubHttpError);
});

test("connecting GitHub covers the repositories of that installation only, for that person and workspace", () => {
  const account = createAccountProof("user_a", "org_a", 100, { id: 9, login: "alice-gh" }, SECRET, NOW);
  const target = { userId: "user_a", orgId: "org_a", repoId: "repo_1", installationId: 100 };
  const opts = { secret: SECRET, nowSec: NOW };
  assert.equal(verifiedLogin({ repo: null, account }, target, opts), "alice-gh");
  assert.equal(verifiedLogin({ repo: null, account }, { ...target, repoId: "repo_2" }, opts), "alice-gh");
  for (const other of [{ userId: "user_b" }, { orgId: "org_b" }, { installationId: 101 }]) assert.equal(verifiedLogin({ repo: null, account }, { ...target, ...other }, opts), null, JSON.stringify(other));
  assert.equal(verifiedLogin({ repo: null, account }, target, { ...opts, nowSec: NOW + 1801 }), null);
  assert.equal(verifiedLogin({ repo: null, account }, target, { ...opts, secret: "x".repeat(40) }), null);
  assert.equal(verifiedLogin({ repo: account, account: null }, target, opts), null, "not interchangeable");
  assert.equal(verifiedLogin({ repo: null, account: null }, target, opts), null);
});

test("the check comes back to the page it started from, on success and on refusal", async () => {
  const from = "/acme/settings/team?tab=identities";
  for (const [access, tail] of [[WRITER, ""], [null, "&github_error=no_write_access"]] as const) {
    const { d } = deps(access);
    const out = await startAccessCheck(session, "repo_1", from, d);
    const state = new URL(out!.redirect).searchParams.get("state");
    const end = await handleAccessCallback({ code: "code", state }, { userId: "user_a" }, out!.cookies[0].value, d);
    assert.equal(end.redirect, `${from}&setup=repo_1${tail}`);
  }
  assert.equal(setupPath("repo_1", "/acme/gh/acme/brain"), "/acme/gh/acme/brain?setup=repo_1");
});

test("only GitFacet's own pages are accepted as a return address", () => {
  for (const ok of ["/acme/settings/team?tab=services", "/acme/gh/o/r.x", "/acme/gh/o/r/read"]) assert.equal(returnPath(ok), ok);
  for (const bad of [null, "", "//evil.example/gh/o/r", "https://evil.example/gh/o/r", "/\\evil.example/gh/o/r", "/acme/gh/o/r\n", "/acme/gh/o/r?x=1", "/acme/gh/o/r#x", "/api/github/install", "/acme/settings/team?tab=identities&x=1"])
    assert.equal(returnPath(bad), null, String(bad));
  assert.equal(setupPath("repo_1", "//evil.example"), "/onboarding?step=repos&setup=repo_1");
});
