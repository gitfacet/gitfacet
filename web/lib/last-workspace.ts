// Which workspace a fresh session opens. A new session (after signing in) has no active
// organization; instead of sending someone who already belongs to workspaces to onboarding, we
// open the one this device used last, or the user's first one.

/** Device cookie holding the organization id of the workspace this browser used last. */
export const LAST_WORKSPACE_COOKIE = "gitfacet_last_workspace";

/** One year: the cookie only says which workspace to open, it grants nothing. */
export const LAST_WORKSPACE_MAX_AGE = 365 * 24 * 3600;

/**
 * The organization to activate: the remembered one while the user still belongs to it, else the
 * first of `orgIds` (membership order), or `null` when the user belongs to none.
 */
export function pickWorkspaceOrg(orgIds: readonly string[], remembered: string | null | undefined): string | null {
  if (remembered && orgIds.includes(remembered)) return remembered;
  return orgIds[0] ?? null;
}

/** `Set-Cookie`-style string remembering `orgId` on this device. */
export function lastWorkspaceCookie(orgId: string): string {
  return `${LAST_WORKSPACE_COOKIE}=${encodeURIComponent(orgId)}; Path=/; Max-Age=${LAST_WORKSPACE_MAX_AGE}; SameSite=Lax`;
}
