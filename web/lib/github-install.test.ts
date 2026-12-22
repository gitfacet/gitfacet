// Installation callback (§4.3.4) and claim flow (§4.3.5).
import { test } from "node:test";
import assert from "node:assert/strict";
import { ACCOUNT_PROOF_COOKIE, CLAIM_COOKIE, NEXT_COOKIE, handleCallback, handleClaim, keepsNext, parseNext, retarget, startInstall, type ClaimDeps } from "./github-install.ts";
import { createInstallState, verifyAccountProof } from "./github-state.ts";
import { APP_PERMISSIONS, type GhInstallation } from "./github-app.ts";
import { memoryStore } from "./testing/memory-store.ts";

const SECRET = "state-secret-0123456789abcdef0123456789";
const NOW = 1_800_000_000;
const ORG_INST: GhInstallation = {
  id: 100,
  account: { id: 500, login: "Acme", type: "Organization" },
  repository_selection: "selected",
  html_url: "https://github.com/organizations/acme/settings/installations/100",
  suspended_at: null,
};
const USER_INST: GhInstallation = { id: 101, account: { id: 900, login: "alice", type: "User" }, repository_selection: "all", html_url: "https://x", suspended_at: null };

type Membership = Awaited<ReturnType<ClaimDeps["github"]["getOrgMembership"]>>;
type Opts = {
  installations?: GhInstallation[];
  role?: string;
  /** Overrides the membership GitHub reports, by organization login. */
  membership?: Record<string, Membership>;
  orgAdmin?: boolean;
  ghUserId?: number;
  failExchange?: boolean;
};

function setup(o: Opts = {}) {
  const store = memoryStore();
  const synced: number[] = [];
  const revoked: string[] = [];
  const deps: ClaimDeps = {
    store,
    github: {
      exchangeCode: async (code) => {
        if (o.failExchange) throw new Error("github down");
        return `ghu_${code}`;
      },
      getUser: async () => ({ id: o.ghUserId ?? 900, login: "alice" }),
      listUserInstallations: async () => o.installations ?? [ORG_INST, USER_INST],
      getOrgMembership: async (_token, login) =>
        o.membership && login in o.membership ? o.membership[login] : { state: "active", role: o.role ?? "admin" },
      revokeUserToken: async (t) => void revoked.push(t),
    },
    isOrgAdmin: async () => o.orgAdmin ?? true,
    getOrg: async () => ({ slug: "acme", name: "Acme" }),
    syncInstallation: async (id) => void synced.push(id),
    stateSecret: SECRET,
    appSlug: "gitfacet",
    clientId: "client",
    appUrl: "https://app.example",
    webUrl: "https://github.com",
    nowSec: () => NOW,
    log: () => {},
    getAppInstallation: async (id) => [ORG_INST, USER_INST].find((i) => i.id === id) ?? null,
  };
  const { state, nonce } = createInstallState("user_alice", "org_acme", SECRET, NOW);
  return { store, deps, synced, revoked, state, nonce };
}

const params = (state: string, extra: Partial<Record<string, string | null>> = {}) => ({
  code: "c0de",
  state,
  installation_id: "100",
  setup_action: "install",
  ...extra,
});

test("start: admin only, sets state and cookie", () => {
  const { deps } = setup();
  assert.deepEqual(startInstall({ userId: "user_a", orgId: "org_a", orgRole: "org:member" }, deps), { status: 403 });
  assert.deepEqual(startInstall({ userId: "user_a", orgId: null, orgRole: null }, deps), { status: 403 });
  const out = startInstall({ userId: "user_a", orgId: "org_a", orgRole: "org:admin" }, deps);
  assert.ok("redirect" in out && out.redirect.startsWith("https://github.com/apps/gitfacet/installations/new?state=v1."));
  assert.ok("cookies" in out && out.cookies[0].name === "gf_install" && out.cookies[0].maxAge === 600);
});

test("return to onboarding: cookie set or cleared, redirects rewritten", () => {
  const { deps } = setup();
  const admin = { userId: "user_a", orgId: "org_a", orgRole: "org:admin" };
  const onb = startInstall(admin, deps, "onboarding");
  assert.ok("cookies" in onb);
  assert.deepEqual(onb.cookies.find((c) => c.name === NEXT_COOKIE), { name: NEXT_COOKIE, value: "onboarding", maxAge: 1800, path: "/api/github" });
  const dash = startInstall(admin, deps);
  assert.ok("cookies" in dash && dash.cookies.find((c) => c.name === NEXT_COOKIE)?.maxAge === 0);

  assert.equal(parseNext("onboarding"), "onboarding");
  for (const raw of [null, "", "/evil", "https://evil.com", "dashboard"]) assert.equal(parseNext(raw), null, String(raw));

  assert.equal(retarget("/?connected=acme", "onboarding"), "/onboarding?step=github&connected=acme");
  assert.equal(retarget("/?github=requested", "onboarding"), "/onboarding?github=requested");
  assert.equal(retarget("/?connected=acme", null), "/?connected=acme");
  assert.equal(retarget("/", "onboarding"), "/onboarding");
  assert.equal(retarget("/connect/choose", "onboarding"), "/connect/choose");
  assert.equal(retarget("/sign-in", "onboarding"), "/sign-in");
  assert.equal(retarget("/?github_error=state", null), "/?github_error=state");
});

test("happy path: workspace and installation written, synced, token revoked", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?connected=acme");
  assert.equal(s.store.state.workspaces.length, 1);
  assert.equal(s.store.state.workspaces[0].orgId, "org_acme");
  assert.equal(s.store.state.installations[0].installationId, 100);
  assert.equal(s.store.state.installations[0].accountLogin, "acme");
  assert.deepEqual(s.synced, [100]);
  assert.deepEqual(s.revoked, ["ghu_c0de"]);
  assert.ok(out.cookies.some((c) => c.name === "gf_install" && c.maxAge === 0));
  const proof = out.cookies.find((c) => c.name === ACCOUNT_PROOF_COOKIE)!;
  assert.equal(proof.path, "/api/org/repos");
  assert.equal(verifyAccountProof(proof.value, { secret: SECRET, nowSec: NOW, userId: "user_alice", orgId: "org_acme", installationId: 100 })?.g.login, "alice");
});

test("installation_id absent from user list -> refused, no writes", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state, { installation_id: "999" }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("non-admin member of GitHub organization -> refused", async () => {
  const s = setup({ role: "member" });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("personal account of another GitHub user -> refused", async () => {
  const s = setup({ ghUserId: 1 });
  const out = await handleCallback(params(s.state, { installation_id: "101" }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
});

test("non-admin of the organization -> refused", async () => {
  const s = setup({ orgAdmin: false });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("installation already linked to another organization -> refused", async () => {
  const s = setup();
  const other = await s.store.upsertWorkspace("org_other", "other", "Other");
  await s.store.linkInstallation(other, {
    installationId: 100, accountId: 500, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected",
    htmlUrl: "x", installedByUserId: "user_bob", installedByGithubId: 1, installedByGithubLogin: "bob",
  });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=already_linked");
  assert.equal(s.store.state.installations.find((i) => i.installationId === 100)?.workspaceId, other.id);
  assert.deepEqual(s.synced, []);
});

const UPDATE = { code: null, state: null, installation_id: "100", setup_action: "update" };
const LINK = {
  installationId: 100, accountId: 500, accountLogin: "acme", accountType: "Organization", repositorySelection: "selected",
  htmlUrl: "x", installedByUserId: "user_bob", installedByGithubId: 1, installedByGithubLogin: "bob",
} as const;

test("update without state: the workspace's own installation is synced", async () => {
  const s = setup();
  await s.store.linkInstallation(await s.store.upsertWorkspace("org_acme", "acme", "Acme"), LINK);
  const alice = { userId: "user_alice", orgId: "org_acme" };
  assert.equal((await handleCallback(UPDATE, alice, { install: null }, s.deps)).redirect, "/?connected=acme");
  assert.deepEqual(s.synced, [100]);

  const member = { ...s.deps, isOrgAdmin: async () => false };
  assert.equal((await handleCallback(UPDATE, alice, { install: null }, member)).redirect, "/?github_error=not_admin");
  assert.deepEqual(s.synced, [100]);
});

test("update without state, any other installation: GitHub sign-in first, then already_linked or the chooser", async () => {
  const s = setup({ installations: [ORG_INST] });
  const alice = { userId: "user_alice", orgId: "org_acme" };
  const writes = s.store.state.writes;
  const out = await handleCallback({ ...UPDATE, code: "untrusted" }, alice, { install: null }, s.deps);
  const url = new URL(out.redirect);
  assert.equal(url.pathname, "/login/oauth/authorize");
  assert.deepEqual(s.revoked, [], "a code without state is never exchanged");
  assert.equal(s.store.state.writes, writes);

  const back = () => handleCallback({ code: "c0de", state: url.searchParams.get("state"), installation_id: null, setup_action: null }, alice, { install: out.cookies[0].value }, s.deps);
  assert.equal((await back()).redirect, "/connect/choose");
  await s.store.linkInstallation(await s.store.upsertWorkspace("org_other", "other", "Other"), LINK);
  assert.equal((await back()).redirect, "/?github_error=already_linked");
});

test("install with an unusable state: GitHub sign-in first, nothing written, then the chooser", async () => {
  const alice = { userId: "user_alice", orgId: "org_acme" };
  const cases: [string, (s: ReturnType<typeof setup>) => [ReturnType<typeof params>, string | null]][] = [
    ["no state", (s) => [params("", { state: null }), s.nonce]],
    ["cookie replaced by a second click", (s) => [params(s.state), "another-nonce"]],
    ["expired", (s) => [params(createInstallState("user_alice", "org_acme", SECRET, NOW - 601, s.nonce).state), s.nonce]],
  ];
  for (const [name, make] of cases) {
    const s = setup({ installations: [ORG_INST] });
    const [query, nonce] = make(s);
    const out = await handleCallback(query, alice, { install: nonce }, s.deps);
    const url = new URL(out.redirect, "https://app.test");
    assert.equal(url.pathname, "/login/oauth/authorize", name);
    assert.deepEqual(s.revoked, [], `${name}: the code is never exchanged`);
    assert.equal(s.store.state.writes, 0, name);
    const back = await handleCallback({ code: "c0de", state: url.searchParams.get("state"), installation_id: null, setup_action: null }, alice, { install: out.cookies[0].value }, s.deps);
    assert.equal(back.redirect, "/connect/choose", name);

    const member = await handleCallback(query, alice, { install: nonce }, { ...s.deps, isOrgAdmin: async () => false });
    assert.equal(member.redirect, "/?github_error=not_admin", name);
  }
});

test("install without a code: GitHub sign-in for the organization in state", async () => {
  const s = setup({ installations: [ORG_INST] });
  const out = await handleCallback(params(s.state, { code: null }), { userId: "user_alice", orgId: "org_other" }, { install: s.nonce }, s.deps);
  const url = new URL(out.redirect, "https://app.test");
  assert.equal(url.pathname, "/login/oauth/authorize");
  const payload = JSON.parse(Buffer.from(url.searchParams.get("state")!.split(".")[1], "base64url").toString());
  assert.equal(payload.o, "org_acme");
  assert.equal(s.store.state.writes, 0);
});

test("declined GitHub sign-in ends with an error, not another round trip", async () => {
  const s = setup();
  const declined = params(s.state, { code: null, installation_id: null, setup_action: null });
  assert.equal((await handleCallback(declined, { userId: "user_alice", orgId: "org_acme" }, { install: s.nonce }, s.deps)).redirect, "/?github_error=state");
  assert.equal((await handleCallback(declined, { userId: "user_alice", orgId: "org_acme" }, { install: null }, s.deps)).redirect, "/?github_error=state");
});

test("setup_action=request -> no writes", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state, { setup_action: "request", installation_id: null, code: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github=requested");
  assert.equal(s.store.state.writes, 0);
});

test("invalid state, missing session, GitHub down", async () => {
  const s = setup();
  const signIn = params(s.state, { installation_id: null, setup_action: null });
  assert.equal((await handleCallback(signIn, { userId: "user_eve" }, { install: s.nonce }, s.deps)).redirect, "/?github_error=state");
  assert.equal((await handleCallback(signIn, { userId: "user_alice" }, { install: null }, s.deps)).redirect, "/?github_error=state");
  // Someone else's install link: Eve proves her own GitHub accounts, for her own workspace.
  const eve = new URL((await handleCallback(params(s.state), { userId: "user_eve", orgId: "org_eve" }, { install: s.nonce }, s.deps)).redirect);
  const payload = JSON.parse(Buffer.from(eve.searchParams.get("state")!.split(".")[1], "base64url").toString());
  assert.deepEqual([payload.u, payload.o], ["user_eve", "org_eve"]);
  assert.deepEqual(s.revoked, []);
  assert.equal(s.store.state.writes, 0);
  assert.equal((await handleCallback(params(s.state), null, { install: s.nonce }, s.deps)).redirect, "/sign-in");
  const down = setup({ failExchange: true });
  assert.equal((await handleCallback(params(down.state), { userId: "user_alice" }, { install: down.nonce }, down.deps)).redirect, "/?github_error=github_unavailable");
  assert.equal(down.store.state.writes, 0);
});

test("without installation_id: signed chooser, then link via /api/github/claim", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state, { installation_id: null, setup_action: "update" }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/connect/choose");
  const cookie = out.cookies.find((c) => c.name === CLAIM_COOKIE)!;
  assert.ok(!cookie.value.includes("ghu_"));
  assert.equal(s.store.state.writes, 0);

  assert.equal((await handleClaim({ installation_id: 999 }, { userId: "user_alice" }, cookie.value, s.deps)).status, 403);
  assert.equal((await handleClaim({ installation_id: 100 }, { userId: "user_eve" }, cookie.value, s.deps)).status, 403);
  assert.equal((await handleClaim({ installation_id: 100 }, { userId: "user_alice" }, null, s.deps)).status, 403);
  const ok = await handleClaim({ installation_id: 100 }, { userId: "user_alice" }, cookie.value, s.deps);
  assert.equal(ok.status, 200);
  assert.ok(ok.cookies.some((c) => c.name === ACCOUNT_PROOF_COOKIE && c.value));
  assert.equal(s.store.state.installations[0].installationId, 100);
  assert.deepEqual(s.synced, [100]);
});

test("without installation_id and nothing administrable -> none_found", async () => {
  const s = setup({ role: "member", ghUserId: 1 });
  const out = await handleCallback(params(s.state, { installation_id: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=none_found");
});

test("no account proof unless the person administers the GitHub account and it was linked", async () => {
  const refused = [setup({ role: "member", ghUserId: 1 }), setup({ orgAdmin: false }), setup({ installations: [] }), setup({ failExchange: true })];
  for (const s of refused) {
    const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
    assert.match(out.redirect, /github_error/);
    assert.ok(!out.cookies.some((c) => c.name === ACCOUNT_PROOF_COOKIE), out.redirect);
  }
});

test("organization admin proven by GitHub -> linked", async () => {
  const s = setup({ membership: { Acme: { state: "active", role: "admin" } } });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?connected=acme");
  assert.equal(s.store.state.installations.length, 1);
});

test("not a member of the GitHub organization (404) -> not_admin", async () => {
  const s = setup({ membership: { Acme: null } });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("App missing Members: read (403) -> app_permissions, not not_admin, nothing written", async () => {
  const s = setup({ membership: { Acme: APP_PERMISSIONS } });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=app_permissions");
  assert.equal(s.store.state.writes, 0);
  assert.ok(!out.cookies.some((c) => c.name === ACCOUNT_PROOF_COOKIE));
  assert.deepEqual(s.revoked, ["ghu_c0de"]);
  assert.equal(retarget(out.redirect, "onboarding"), "/onboarding?github_error=app_permissions");
});

test("chooser: only organizations GitHub wouldn't check -> app_permissions", async () => {
  const s = setup({ installations: [ORG_INST], membership: { Acme: APP_PERMISSIONS } });
  const out = await handleCallback(params(s.state, { installation_id: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=app_permissions");
  assert.ok(!out.cookies.some((c) => c.name === CLAIM_COOKIE));
});

test("chooser: an unchecked organization is left out and the page says why", async () => {
  const s = setup({ membership: { Acme: APP_PERMISSIONS } });
  const out = await handleCallback(params(s.state, { installation_id: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/connect/choose?github_error=app_permissions");
  // The return to onboarding survives the chooser, notice or not.
  assert.equal(retarget(out.redirect, "onboarding"), out.redirect);
  assert.ok(keepsNext(out.redirect) && keepsNext("/connect/choose") && keepsNext("https://github.com/login/oauth/authorize?x=1"));
  for (const r of ["/", "/?connected=acme", "/?github_error=app_permissions", "/connect/chooser", "/sign-in"]) assert.ok(!keepsNext(r), r);
  const cookie = out.cookies.find((c) => c.name === CLAIM_COOKIE)!;
  assert.equal((await handleClaim({ installation_id: 100 }, { userId: "user_alice" }, cookie.value, s.deps)).status, 403);
  assert.equal((await handleClaim({ installation_id: 101 }, { userId: "user_alice" }, cookie.value, s.deps)).status, 200);
});

test("chooser: a non-member organization stays none_found", async () => {
  const s = setup({ installations: [ORG_INST], membership: { Acme: null } });
  const out = await handleCallback(params(s.state, { installation_id: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=none_found");
});
