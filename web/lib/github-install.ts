// GitHub App installation: start, callback, and claim flow (§4.3.3 to §4.3.5, SEC-09 §7.1).
import { APP_PERMISSIONS, type GhInstallation, type GitHubClient } from "./github-app.ts";
import { ACCOUNT_PROOF_TTL_SEC, createAccountProof, createClaim, createInstallState, verifyClaim, verifyInstallState } from "./github-state.ts";
import type { Store, WorkspaceRow } from "./store.ts";
import { isReservedWorkspaceSlug } from "./workspace-paths.ts";

export const INSTALL_COOKIE = "gf_install";
export const CLAIM_COOKIE = "gf_claim";
/** The person who just connected a GitHub account administers it: no second check per repository. */
export const ACCOUNT_PROOF_COOKIE = "gf_account_proof";
/** Where to return after installing: `onboarding`, otherwise the dashboard. */
export const NEXT_COOKIE = "gf_next";

export type NextPage = "onboarding";

export function parseNext(raw: string | null | undefined): NextPage | null {
  return raw === "onboarding" ? "onboarding" : null;
}

/**
 * Sends the user back to onboarding instead of the dashboard when the install started there.
 * Only redirects to `/` (with or without a query) are rewritten; `/connect/choose` and
 * `/sign-in` are left as they are.
 */
export function retarget(redirect: string, next: NextPage | null): string {
  if (next !== "onboarding") return redirect;
  if (redirect === "/") return "/onboarding";
  // A new connection lands on the GitHub step, which shows it, rather than on the first unfinished
  // step: repositories chosen on GitHub are enabled at once, which would skip straight to Team.
  if (redirect.startsWith("/?connected=")) return `/onboarding?step=github&${redirect.slice(2)}`;
  if (redirect.startsWith("/?")) return `/onboarding${redirect.slice(1)}`;
  return redirect;
}

/**
 * Whether the return choice must survive this redirect: the chooser (with or without a notice in
 * its query) and another trip to GitHub still need it; every other outcome ends the install.
 */
export function keepsNext(redirect: string): boolean {
  return redirect === "/connect/choose" || redirect.startsWith("/connect/choose?") || /^https?:/.test(redirect);
}

export type Session = { userId: string; orgId: string | null; orgRole: string | null };

export type CookieOp = { name: string; value: string; maxAge: number; path: string };

export type InstallDeps = {
  store: Store;
  github: Pick<GitHubClient, "exchangeCode" | "getUser" | "listUserInstallations" | "getOrgMembership" | "revokeUserToken">;
  /** Re-verifies that the user is `org:admin` of the organization. */
  isOrgAdmin(userId: string, orgId: string): Promise<boolean>;
  getOrg(orgId: string): Promise<{ slug: string | null; name: string }>;
  syncInstallation(installationId: number): Promise<unknown>;
  stateSecret: string;
  appSlug: string;
  clientId: string;
  webUrl: string;
  /** Public origin of the app: the callback registered on the GitHub App is under it. */
  appUrl: string;
  nowSec(): number;
  log?: (msg: string) => void;
};

export type Outcome = { redirect: string; cookies: CookieOp[] };

/** GitHub's sign-in page for the App; it comes back to its single callback with a code and `state`. */
export function authorizeUrl(deps: { webUrl: string; clientId: string; appUrl: string }, state: string): string {
  const query = new URLSearchParams({
    client_id: deps.clientId,
    redirect_uri: `${deps.appUrl.replace(/\/+$/, "")}/api/github/callback`,
    state,
    allow_signup: "false",
  });
  return `${deps.webUrl.replace(/\/+$/, "")}/login/oauth/authorize?${query}`;
}

const clear = (name: string): CookieOp => ({ name, value: "", maxAge: 0, path: "/api/github" });

// ---------------------------------------------------------------------------
// Start
// ---------------------------------------------------------------------------

export function startInstall(
  session: Session | null,
  deps: Pick<InstallDeps, "stateSecret" | "appSlug" | "webUrl" | "nowSec">,
  next: NextPage | null = null,
): { status: 403 } | Outcome {
  if (!session?.orgId || session.orgRole !== "org:admin") return { status: 403 };
  const { state, nonce } = createInstallState(session.userId, session.orgId, deps.stateSecret, deps.nowSec());
  const url = `${deps.webUrl.replace(/\/+$/, "")}/apps/${encodeURIComponent(deps.appSlug)}/installations/new?state=${encodeURIComponent(state)}`;
  return {
    redirect: url,
    cookies: [
      { name: INSTALL_COOKIE, value: nonce, maxAge: 600, path: "/api/github" },
      // Always written: an install started from the dashboard clears an earlier choice.
      { name: NEXT_COOKIE, value: next ?? "", maxAge: next ? 1800 : 0, path: "/api/github" },
    ],
  };
}

// ---------------------------------------------------------------------------
// Proofs
// ---------------------------------------------------------------------------

/**
 * Step 7: the user administers the installation's GitHub account. `app_permissions` when GitHub
 * refused to tell, because the App lacks the organization permission `Members: read`.
 */
async function provesAccountAdmin(
  deps: InstallDeps,
  userToken: string,
  ghUser: { id: number; login: string },
  inst: GhInstallation,
): Promise<boolean | typeof APP_PERMISSIONS> {
  const account = inst.account;
  if (!account) return false;
  if (account.type === "User") return account.id === ghUser.id;
  if (account.type === "Organization") {
    const m = await deps.github.getOrgMembership(userToken, account.login);
    if (m === APP_PERMISSIONS) return APP_PERMISSIONS;
    return !!m && m.state === "active" && m.role === "admin";
  }
  return false;
}

export function slugify(raw: string | null, fallback: string): string {
  let s = (raw ?? "").toLowerCase().replace(/[^a-z0-9-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 39);
  // The slug is the first segment of the workspace's URLs (/<slug>/...): never an app route.
  if (s.length < 2 || isReservedWorkspaceSlug(s) || !/^[a-z0-9]/.test(s)) {
    s = `org-${fallback.toLowerCase().replace(/[^a-z0-9]/g, "").slice(-12)}`;
  }
  return s;
}

/** Steps 8 and 9: write in a transaction, then sync. The caller has passed `provesAccountAdmin`. */
async function link(
  deps: InstallDeps,
  userId: string,
  orgId: string,
  ghUser: { id: number; login: string },
  inst: GhInstallation,
): Promise<Outcome> {
  const account = inst.account!;
  const org = await deps.getOrg(orgId);
  const result = await deps.store.withTransaction(async (tx) => {
    const ws: WorkspaceRow = await tx.upsertWorkspace(orgId, slugify(org.slug, orgId), org.name);
    return tx.linkInstallation(ws, {
      installationId: inst.id,
      accountId: account.id,
      accountLogin: account.login.toLowerCase(),
      accountType: account.type === "User" ? "User" : "Organization",
      repositorySelection: inst.repository_selection === "all" ? "all" : "selected",
      htmlUrl: inst.html_url,
      installedByUserId: userId,
      installedByGithubId: ghUser.id,
      installedByGithubLogin: ghUser.login,
    });
  });
  if (result === "already_linked") return { redirect: "/?github_error=already_linked", cookies: [] };
  try {
    await deps.syncInstallation(inst.id);
  } catch (err) {
    (deps.log ?? console.error)(`callback: sync of ${inst.id} failed: ${(err as Error).message}`);
  }
  const proof = createAccountProof(userId, orgId, inst.id, ghUser, deps.stateSecret, deps.nowSec());
  return {
    redirect: `/?connected=${encodeURIComponent(account.login.toLowerCase())}`,
    cookies: [{ name: ACCOUNT_PROOF_COOKIE, value: proof, maxAge: ACCOUNT_PROOF_TTL_SEC, path: "/api/org/repos" }],
  };
}

// ---------------------------------------------------------------------------
// GitHub callback
// ---------------------------------------------------------------------------

export type CallbackParams = {
  code: string | null;
  state: string | null;
  installation_id: string | null;
  setup_action: string | null;
};

/**
 * Whether GitHub is coming back from its installation pages. Its sign-in page never sends
 * `setup_action`, so restarting from here through sign-in cannot loop.
 */
const fromInstallPage = (params: CallbackParams): boolean =>
  params.setup_action === "update" || (params.setup_action === "install" && !!params.installation_id);

/** One more trip to GitHub, to its sign-in page, with a fresh `state`. */
function signInFirst(userId: string, orgId: string, deps: InstallDeps): Outcome {
  const { state, nonce } = createInstallState(userId, orgId, deps.stateSecret, deps.nowSec());
  return { redirect: authorizeUrl(deps, state), cookies: [{ name: INSTALL_COOKIE, value: nonce, maxAge: 600, path: "/api/github" }] };
}

/**
 * GitHub's installation pages can come back without a usable `state`: the settings page of an App
 * that is already installed drops it, choosing repositories can outlast it, and a second click on
 * Connect replaces its cookie. Nothing in that URL is trusted: an installation of the active
 * workspace is only synced, anything else goes through GitHub sign-in to prove who asks.
 */
async function handleUnproven(params: CallbackParams, session: { userId: string; orgId?: string | null }, deps: InstallDeps): Promise<Outcome> {
  const { userId, orgId } = session;
  try {
    if (!orgId || !(await deps.isOrgAdmin(userId, orgId))) return { redirect: "/?github_error=not_admin", cookies: [] };
    const id = /^[0-9]{1,18}$/.test(params.installation_id ?? "") ? Number(params.installation_id) : null;
    const known = id === null ? null : await deps.store.getInstallation(id);
    if (known && known.status !== "deleted" && known.orgId === orgId) {
      await deps.syncInstallation(known.installationId);
      return { redirect: `/?connected=${encodeURIComponent(known.accountLogin)}`, cookies: [] };
    }
  } catch (err) {
    (deps.log ?? console.error)(`callback: update: ${(err as Error).message}`);
    return { redirect: "/?github_error=github_unavailable", cookies: [] };
  }
  return signInFirst(userId, orgId, deps);
}

export async function handleCallback(
  params: CallbackParams,
  session: { userId: string; orgId?: string | null } | null,
  cookies: { install: string | null },
  deps: InstallDeps,
): Promise<Outcome> {
  if (!session) return { redirect: "/sign-in", cookies: [] };
  const cleared = [clear(INSTALL_COOKIE)];
  const fail = (code: string): Outcome => ({ redirect: `/?github_error=${code}`, cookies: cleared });

  // 2. state
  const st = verifyInstallState(params.state, {
    secret: deps.stateSecret,
    nowSec: deps.nowSec(),
    cookieNonce: cookies.install,
    sessionUserId: session.userId,
  });
  if (!st) return fromInstallPage(params) ? handleUnproven(params, session, deps) : fail("state");

  let userToken: string | null = null;
  try {
    // 3. Organization role, re-verified for the organization in state (not the active org).
    if (!(await deps.isOrgAdmin(st.u, st.o))) return fail("not_admin");
    // 4. Pending approval request: nothing written.
    if (params.setup_action === "request") return { redirect: "/?github=requested", cookies: cleared };
    // Installed, but GitHub sent no authorization code: ask for one, for the organization in state.
    if (!params.code) return fromInstallPage(params) ? signInFirst(st.u, st.o, deps) : fail("state");

    // 5. and 6. Code exchange and access proof.
    userToken = await deps.github.exchangeCode(params.code);
    const ghUser = await deps.github.getUser(userToken);
    const mine = await deps.github.listUserInstallations(userToken);

    const rawId = params.installation_id;
    if (rawId) {
      const id = /^[0-9]{1,18}$/.test(rawId) ? Number(rawId) : NaN;
      const inst = mine.find((i) => i.id === id);
      if (!inst) return fail("not_admin");
      // 7. GitHub account administration check.
      const proof = await provesAccountAdmin(deps, userToken, ghUser, inst);
      if (proof === APP_PERMISSIONS) return fail(APP_PERMISSIONS);
      if (proof !== true) return fail("not_admin");
      const out = await link(deps, st.u, st.o, ghUser, inst);
      return { ...out, cookies: [...cleared, ...out.cookies] };
    }

    // §4.3.5: no installation_id, attach via chooser.
    const allowed: { id: number; login: string; type: string }[] = [];
    let linked = false;
    let unchecked = false;
    for (const inst of mine) {
      const existing = await deps.store.getInstallation(inst.id);
      if (!inst.account) continue;
      const proof = await provesAccountAdmin(deps, userToken, ghUser, inst);
      if (proof === APP_PERMISSIONS) unchecked = true;
      else if (proof) {
        if (existing && existing.status !== "deleted") linked = true;
        else allowed.push({ id: inst.id, login: inst.account.login.toLowerCase(), type: inst.account.type });
      }
    }
    // An organization GitHub wouldn't let us check is the likelier target than one already linked.
    if (allowed.length === 0) return fail(unchecked ? APP_PERMISSIONS : linked ? "already_linked" : "none_found");
    const claim = createClaim(st.u, st.o, allowed, { id: ghUser.id, login: ghUser.login }, deps.stateSecret, deps.nowSec());
    // Some organizations couldn't be checked: the chooser says why they are missing.
    const choose = unchecked ? `/connect/choose?github_error=${APP_PERMISSIONS}` : "/connect/choose";
    return { redirect: choose, cookies: [...cleared, { name: CLAIM_COOKIE, value: claim, maxAge: 600, path: "/api/github" }] };
  } catch (err) {
    (deps.log ?? console.error)(`callback: github or auth unavailable: ${(err as Error).message}`);
    return fail("github_unavailable");
  } finally {
    // 10. Best-effort revocation; the token is never stored.
    if (userToken) await deps.github.revokeUserToken(userToken).catch(() => undefined);
  }
}

// ---------------------------------------------------------------------------
// Claim via chooser
// ---------------------------------------------------------------------------

export type ClaimDeps = InstallDeps & {
  /** Re-fetches the installation as the app (the user token has been revoked). */
  getAppInstallation(installationId: number): Promise<GhInstallation | null>;
};

/** List of accounts offered on /connect/choose (read from the signed cookie). */
export function claimCandidates(
  session: { userId: string } | null,
  claimCookie: string | null,
  deps: Pick<InstallDeps, "stateSecret" | "nowSec">,
): { id: number; login: string; type: string }[] | null {
  if (!session) return null;
  const claim = verifyClaim(claimCookie, { secret: deps.stateSecret, nowSec: deps.nowSec(), sessionUserId: session.userId });
  return claim ? claim.a.filter((a) => claim.i.includes(a.id)) : null;
}

export async function handleClaim(
  body: unknown,
  session: { userId: string } | null,
  claimCookie: string | null,
  deps: ClaimDeps,
): Promise<{ status: number; body: Record<string, unknown>; cookies: CookieOp[] }> {
  if (!session) return { status: 401, body: { error: "unauthorized" }, cookies: [] };
  const claim = verifyClaim(claimCookie, { secret: deps.stateSecret, nowSec: deps.nowSec(), sessionUserId: session.userId });
  if (!claim) return { status: 403, body: { error: "forbidden" }, cookies: [clear(CLAIM_COOKIE)] };
  const id = (body as { installation_id?: unknown } | null)?.installation_id;
  if (typeof id !== "number" || !claim.i.includes(id)) return { status: 403, body: { error: "forbidden" }, cookies: [] };
  try {
    if (!(await deps.isOrgAdmin(claim.u, claim.o))) return { status: 403, body: { error: "not_admin" }, cookies: [] };
    const inst = await deps.getAppInstallation(id);
    if (!inst || !inst.account) return { status: 403, body: { error: "forbidden" }, cookies: [] };
    // The installer's GitHub identity was proven on callback and signed in the cookie.
    const out = await link(deps, claim.u, claim.o, claim.g, inst);
    return { status: 200, body: { redirect: out.redirect }, cookies: [clear(CLAIM_COOKIE), ...out.cookies] };
  } catch (err) {
    (deps.log ?? console.error)(`claim: unavailable: ${(err as Error).message}`);
    return { status: 503, body: { error: "github_unavailable" }, cookies: [] };
  }
}
