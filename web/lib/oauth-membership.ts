/** Shared membership guards used by browser identity and OIDC issuance paths. */

export type OidcUser = { id: string; email: string; emailVerified: boolean };

export type WorkspaceMembershipLookup = (userId: string) => Promise<boolean>;

/** Derive the repository identity only while the user has a live workspace membership. */
export async function currentIdentityFromSession(
  session: { user: OidcUser } | null,
  hasActiveMembership: WorkspaceMembershipLookup,
  iss?: string,
): Promise<{ sub: string; emails: string[]; iss?: string } | null> {
  if (!session || !(await hasActiveMembership(session.user.id))) return null;
  return { sub: session.user.id, emails: session.user.emailVerified ? [session.user.email] : [], ...(iss ? { iss } : {}) };
}

/** Reject consent and token issuance for users removed from every workspace. */
export async function requireActiveWorkspaceMembership(userId: string, hasActiveMembership: WorkspaceMembershipLookup): Promise<void> {
  if (!(await hasActiveMembership(userId))) throw new Error("Active workspace membership required");
}

/** Claims callback used by Better Auth immediately before an OIDC ID token is signed. */
export async function oidcIdTokenClaims(user: OidcUser, hasActiveMembership: WorkspaceMembershipLookup): Promise<Record<string, unknown>> {
  await requireActiveWorkspaceMembership(user.id, hasActiveMembership);
  return { email: user.email, email_verified: user.emailVerified };
}

/** Providers allowed to bypass Better Auth's verified-email account-linking check. */
export const trustedAccountLinkingProviders = ["google", "email-otp"] as const;
