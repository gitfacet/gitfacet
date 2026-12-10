// Retour d'installation (§4.3.4) et rattachement par choix (§4.3.5).
import { test } from "node:test";
import assert from "node:assert/strict";
import { CLAIM_COOKIE, NEXT_COOKIE, handleCallback, handleClaim, parseNext, retarget, startInstall, type ClaimDeps } from "./github-install.ts";
import { createInstallState } from "./github-state.ts";
import type { GhInstallation } from "./github-app.ts";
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

type Opts = { installations?: GhInstallation[]; role?: string; clerkAdmin?: boolean; ghUserId?: number; failExchange?: boolean };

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
      getOrgMembership: async () => ({ state: "active", role: o.role ?? "admin" }),
      revokeUserToken: async (t) => void revoked.push(t),
    },
    isClerkOrgAdmin: async () => o.clerkAdmin ?? true,
    getClerkOrg: async () => ({ slug: "acme", name: "Acme" }),
    syncInstallation: async (id) => void synced.push(id),
    stateSecret: SECRET,
    appSlug: "gitfacet",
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

test("démarrage : administrateur seulement, state et cookie posés", () => {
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

  assert.equal(retarget("/?connected=acme", "onboarding"), "/onboarding?connected=acme");
  assert.equal(retarget("/", "onboarding"), "/onboarding");
  assert.equal(retarget("/connect/choose", "onboarding"), "/connect/choose");
  assert.equal(retarget("/sign-in", "onboarding"), "/sign-in");
  assert.equal(retarget("/?github_error=state", null), "/?github_error=state");
});

test("cas nominal : espace de travail, installation écrits, synchronisation, jeton révoqué", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?connected=acme");
  assert.equal(s.store.state.workspaces.length, 1);
  assert.equal(s.store.state.workspaces[0].clerkOrgId, "org_acme");
  assert.equal(s.store.state.installations[0].installationId, 100);
  assert.equal(s.store.state.installations[0].accountLogin, "acme");
  assert.deepEqual(s.synced, [100]);
  assert.deepEqual(s.revoked, ["ghu_c0de"]);
  assert.ok(out.cookies.some((c) => c.name === "gf_install" && c.maxAge === 0));
});

test("installation_id absent de la liste de l'utilisateur → refus, aucune écriture", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state, { installation_id: "999" }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("membre non administrateur de l'organisation GitHub → refus", async () => {
  const s = setup({ role: "member" });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("compte personnel d'un autre utilisateur GitHub → refus", async () => {
  const s = setup({ ghUserId: 1 });
  const out = await handleCallback(params(s.state, { installation_id: "101" }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
});

test("non administrateur de l'organisation Clerk → refus", async () => {
  const s = setup({ clerkAdmin: false });
  const out = await handleCallback(params(s.state), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=not_admin");
  assert.equal(s.store.state.writes, 0);
});

test("installation déjà rattachée à une autre organisation → refus", async () => {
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

test("setup_action=request → aucune écriture", async () => {
  const s = setup();
  const out = await handleCallback(params(s.state, { setup_action: "request", installation_id: null, code: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github=requested");
  assert.equal(s.store.state.writes, 0);
});

test("state invalide, sans session, GitHub en panne", async () => {
  const s = setup();
  assert.equal((await handleCallback(params(s.state), { userId: "user_eve" }, { install: s.nonce }, s.deps)).redirect, "/?github_error=state");
  assert.equal((await handleCallback(params(s.state), { userId: "user_alice" }, { install: null }, s.deps)).redirect, "/?github_error=state");
  assert.equal((await handleCallback(params(s.state), null, { install: s.nonce }, s.deps)).redirect, "/sign-in");
  const down = setup({ failExchange: true });
  assert.equal((await handleCallback(params(down.state), { userId: "user_alice" }, { install: down.nonce }, down.deps)).redirect, "/?github_error=github_unavailable");
  assert.equal(down.store.state.writes, 0);
});

test("sans installation_id : choix signé, puis rattachement par /api/github/claim", async () => {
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
  assert.equal(s.store.state.installations[0].installationId, 100);
  assert.deepEqual(s.synced, [100]);
});

test("sans installation_id et rien d'administrable → none_found", async () => {
  const s = setup({ role: "member", ghUserId: 1 });
  const out = await handleCallback(params(s.state, { installation_id: null }), { userId: "user_alice" }, { install: s.nonce }, s.deps);
  assert.equal(out.redirect, "/?github_error=none_found");
});
