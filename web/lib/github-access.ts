// Proof that the signed-in person can write to a repository with their own GitHub account.
// The GitHub App's installation says nothing about the person, so GitHub is asked with a user token
// (OAuth round trip through /api/github/callback). The token is revoked right away; what remains is
// a signed cookie, valid ten minutes, for this person, this workspace and this repository.
// Connecting a GitHub account proves more (the person administers it) and spares them this check.
import type { RepoAccess } from "./github-app.ts";
import { ACCOUNT_PROOF_COOKIE, authorizeUrl, type CookieOp, type Outcome } from "./github-install.ts";
import { ACCESS_STATE_PREFIX, createAccessProof, createAccessState, STATE_TTL_SEC, verifyAccessProof, verifyAccessState, verifyAccountProof } from "./github-state.ts";

export const ACCESS_COOKIE = "gf_access";
export const PROOF_COOKIE = "gf_access_proof";

type Repo = { id: string; githubRepo: string; githubRepoId: number; defaultBranch: string; enabled: boolean };

export type AccessDeps = {
  github: {
    exchangeCode(code: string): Promise<string>;
    getUser(userToken: string): Promise<{ id: number; login: string }>;
    getRepoAccess(userToken: string, githubRepo: string, branch: string): Promise<RepoAccess | null>;
    revokeUserToken(userToken: string): Promise<void>;
  };
  isOrgAdmin(userId: string, orgId: string): Promise<boolean>;
  findRepo(orgId: string, id: string): Promise<Repo | null>;
  stateSecret: string;
  clientId: string;
  webUrl: string;
  /** Public origin of the app: the callback registered on the GitHub App is under it. */
  appUrl: string;
  nowSec(): number;
  log?: (msg: string) => void;
};

/** Pages that offer "Add yourself": the team settings, a repository and its reader. */
const RETURN_PATH = /^\/[a-z0-9-]+\/(?:settings\/team\?tab=(?:services|identities)|gh\/[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+(?:\/read)?)$/;

/** `from` when it is one of those pages, else `null`: never a path the caller made up. */
export const returnPath = (from: string | null | undefined): string | null => (from && RETURN_PATH.test(from) ? from : null);

/** Back where the check was started, on this repository's setup. Onboarding is the default. */
export function setupPath(repoId: string, from?: string | null, error?: string): string {
  const page = returnPath(from) ?? "/onboarding?step=repos";
  return `${page}${page.includes("?") ? "&" : "?"}setup=${encodeURIComponent(repoId)}${error ? `&github_error=${error}` : ""}`;
}

export const isAccessState = (state: string | null) => !!state?.startsWith(`${ACCESS_STATE_PREFIX}.`);

const clearProofs = [PROOF_COOKIE, ACCOUNT_PROOF_COOKIE].map((name): CookieOp => ({ name, value: "", maxAge: 0, path: "/api/org/repos" }));
const clearState: CookieOp = { name: ACCESS_COOKIE, value: "", maxAge: 0, path: "/api/github" };

/** The caller's GitHub login if they proved they can write to this repository, one way or the other. */
export function verifiedLogin(
  cookies: { repo: string | null; account: string | null },
  target: { userId: string; orgId: string; repoId: string; installationId: number },
  opts: { secret: string; nowSec: number },
): string | null {
  const proof = verifyAccessProof(cookies.repo, { ...target, ...opts }) ?? verifyAccountProof(cookies.account, { ...target, ...opts });
  return proof?.g.login ?? null;
}

/** Sends a workspace admin to GitHub to prove their own access; `null` when there is nothing to prove. */
export async function startAccessCheck(session: { userId: string; orgId: string | null } | null, repoId: string, from: string | null, deps: AccessDeps): Promise<Outcome | null> {
  if (!session?.orgId || !(await deps.isOrgAdmin(session.userId, session.orgId))) return null;
  const repo = await deps.findRepo(session.orgId, repoId);
  if (!repo?.enabled) return null;
  const { state, nonce } = createAccessState(session.userId, session.orgId, repo.id, deps.stateSecret, deps.nowSec(), returnPath(from));
  return {
    redirect: authorizeUrl(deps, state),
    cookies: [{ name: ACCESS_COOKIE, value: nonce, maxAge: STATE_TTL_SEC, path: "/api/github" }],
  };
}

/**
 * Can this person change the served branch themselves? GitFacet commits as the App, which may be
 * allowed to bypass branch rules: a collaborator who needs a review must not skip it through us.
 */
export function accessRefusal(access: RepoAccess | null, githubRepoId: number): "no_write_access" | "branch_protected" | null {
  if (!access || access.id !== githubRepoId || !access.push) return "no_write_access";
  return access.branchProtected && !access.admin ? "branch_protected" : null;
}

export async function handleAccessCallback(
  params: { code: string | null; state: string | null },
  session: { userId: string } | null,
  nonce: string | null,
  deps: AccessDeps,
): Promise<Outcome> {
  if (!session) return { redirect: "/sign-in", cookies: [] };
  const st = verifyAccessState(params.state, { secret: deps.stateSecret, nowSec: deps.nowSec(), cookieNonce: nonce, sessionUserId: session.userId });
  if (!st) return { redirect: "/?github_error=access_expired", cookies: [clearState] };
  // Any refusal also cancels an earlier proof: the latest answer counts.
  const back = (error: string | undefined, proofs: CookieOp[] = clearProofs): Outcome => ({ redirect: setupPath(st.r, st.b, error), cookies: [clearState, ...proofs] });
  // The person declined on GitHub.
  if (!params.code) return back("access_declined");

  let userToken: string | null = null;
  try {
    if (!(await deps.isOrgAdmin(st.u, st.o))) return back("not_admin");
    const repo = await deps.findRepo(st.o, st.r);
    if (!repo?.enabled) return back("access_expired");
    userToken = await deps.github.exchangeCode(params.code);
    const ghUser = await deps.github.getUser(userToken);
    const refusal = accessRefusal(await deps.github.getRepoAccess(userToken, repo.githubRepo, repo.defaultBranch), repo.githubRepoId);
    if (refusal) return back(refusal);
    const proof = createAccessProof(st.u, st.o, repo.id, { id: ghUser.id, login: ghUser.login }, deps.stateSecret, deps.nowSec());
    return back(undefined, [{ name: PROOF_COOKIE, value: proof, maxAge: STATE_TTL_SEC, path: "/api/org/repos" }]);
  } catch (err) {
    (deps.log ?? console.error)(`access check: ${(err as Error).message}`);
    return back("github_unavailable");
  } finally {
    if (userToken) await deps.github.revokeUserToken(userToken).catch(() => undefined);
  }
}
