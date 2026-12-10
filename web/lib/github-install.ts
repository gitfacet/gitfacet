// GitHub App installation: start, callback, and claim flow (§4.3.3 to §4.3.5, SEC-09 §7.1).
import type { GhInstallation, GitHubClient } from "./github-app.ts";
import { createClaim, createInstallState, verifyClaim, verifyInstallState } from "./github-state.ts";
import type { Store, WorkspaceRow } from "./store.ts";
import { isReservedWorkspaceSlug } from "./workspace-paths.ts";

export const INSTALL_COOKIE = "gf_install";
export const CLAIM_COOKIE = "gf_claim";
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
  if (redirect.startsWith("/?")) return `/onboarding${redirect.slice(1)}`;
  return redirect;
}

export type Session = { userId: string; orgId: string | null; orgRole: string | null };

export type CookieOp = { name: string; value: string; maxAge: number; path: string };

export type InstallDeps = {
  store: Store;
  github: Pick<GitHubClient, "exchangeCode" | "getUser" | "listUserInstallations" | "getOrgMembership" | "revokeUserToken">;
  /** Re-verifies in Clerk that the user is `org:admin` of the organization. */
  isClerkOrgAdmin(userId: string, orgId: string): Promise<boolean>;
  getClerkOrg(orgId: string): Promise<{ slug: string | null; name: string }>;
  syncInstallation(installationId: number): Promise<unknown>;
  stateSecret: string;
  appSlug: string;
  webUrl: string;
  nowSec(): number;
  log?: (msg: string) => void;
};

export type Outcome = { redirect: string; cookies: CookieOp[] };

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

/** Step 7: the user administers the installation's GitHub account. */
async function provesAccountAdmin(
  deps: InstallDeps,
  userToken: string,
  ghUser: { id: number; login: string },
  inst: GhInstallation,
): Promise<boolean> {
  const account = inst.account;
  if (!account) return false;
  if (account.type === "User") return account.id === ghUser.id;
  if (account.type === "Organization") {
    const m = await deps.github.getOrgMembership(userToken, account.login);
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

/** Steps 8 and 9: write in a transaction, then sync. */
async function link(
  deps: InstallDeps,
  userId: string,
  orgId: string,
  ghUser: { id: number; login: string },
  inst: GhInstallation,
): Promise<Outcome> {
  const account = inst.account!;
  const org = await deps.getClerkOrg(orgId);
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
  return { redirect: `/?connected=${encodeURIComponent(account.login.toLowerCase())}`, cookies: [] };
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

export async function handleCallback(
  params: CallbackParams,
  session: { userId: string } | null,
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
  if (!st) return fail("state");

  let userToken: string | null = null;
  try {
    // 3. Clerk role, re-verified for the organization in state (not the active org).
    if (!(await deps.isClerkOrgAdmin(st.u, st.o))) return fail("not_admin");
    // 4. Pending approval request: nothing written.
    if (params.setup_action === "request") return { redirect: "/?github=requested", cookies: cleared };
    if (!params.code) return fail("state");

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
      if (!(await provesAccountAdmin(deps, userToken, ghUser, inst))) return fail("not_admin");
      const out = await link(deps, st.u, st.o, ghUser, inst);
      return { ...out, cookies: cleared };
    }

    // §4.3.5: no installation_id, attach via chooser.
    const allowed: { id: number; login: string; type: string }[] = [];
    for (const inst of mine) {
      const existing = await deps.store.getInstallation(inst.id);
      if (existing && existing.status !== "deleted") continue;
      if (inst.account && (await provesAccountAdmin(deps, userToken, ghUser, inst))) {
        allowed.push({ id: inst.id, login: inst.account.login.toLowerCase(), type: inst.account.type });
      }
    }
    if (allowed.length === 0) return fail("none_found");
    const claim = createClaim(st.u, st.o, allowed, { id: ghUser.id, login: ghUser.login }, deps.stateSecret, deps.nowSec());
    return { redirect: "/connect/choose", cookies: [...cleared, { name: CLAIM_COOKIE, value: claim, maxAge: 600, path: "/api/github" }] };
  } catch (err) {
    (deps.log ?? console.error)(`callback: github or clerk unavailable: ${(err as Error).message}`);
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
    if (!(await deps.isClerkOrgAdmin(claim.u, claim.o))) return { status: 403, body: { error: "not_admin" }, cookies: [] };
    const inst = await deps.getAppInstallation(id);
    if (!inst || !inst.account) return { status: 403, body: { error: "forbidden" }, cookies: [] };
    // The installer's GitHub identity was proven on callback and signed in the cookie.
    const out = await link(deps, claim.u, claim.o, claim.g, inst);
    return { status: 200, body: { redirect: out.redirect }, cookies: [clear(CLAIM_COOKIE)] };
  } catch (err) {
    (deps.log ?? console.error)(`claim: unavailable: ${(err as Error).message}`);
    return { status: 503, body: { error: "github_unavailable" }, cookies: [] };
  }
}
