## 1. Better Auth server

- [x] 1.1 Add `better-auth`, `@better-auth/oauth-provider`, `@better-auth/infra`; remove `@clerk/nextjs`
- [x] 1.2 `lib/server/auth.ts`: Better Auth with Postgres, email and password, Google, email OTP, organization, JWT (RS256), OAuth provider, device authorization, `dash()` when `BETTER_AUTH_API_KEY` is set; id shapes `user_…` / `org_…`
- [x] 1.3 Migration `0005_better_auth.sql`: Better Auth tables, `workspaces.clerk_org_id` renamed `org_id`, Clerk-only data dropped
- [x] 1.4 Handler `/api/auth/[...all]`, issuer metadata routes, seeded trusted `gfct` client

## 2. Web app

- [x] 2.1 `lib/server/clerk.ts` replaced by `lib/server/session.ts` with the same exports backed by Better Auth
- [x] 2.2 `proxy.ts`: session cookie check, fail-closed matcher kept; proxy matcher test updated
- [x] 2.3 Sign-in, sign-up, email code and Google forms; header account menu and workspace switcher
- [x] 2.4 Onboarding, team invitations and roles through the organization plugin
- [x] 2.5 Service accounts without Clerk machines; client credentials tokens signed by the JWT plugin
- [x] 2.6 MCP bearer verification against the local JWKS; dynamic client registration
- [x] 2.7 Remove every remaining Clerk import; tests pass

## 3. Gateway and gfct

- [x] 3.1 Gateway and tenant resolver: comments and fixtures name a generic issuer; behavior unchanged
- [x] 3.2 `gfct` credential helper refreshes under the store lock and saves the rotated refresh token (existing test `refresh_persists_new_tokens` covers it)
- [x] 3.3 End-to-end locally: `gfct auth login` against the web app's issuer returns an RS256 ID token (`aud` gfct, verified email); refresh rotates
- [ ] 3.4 On staging: `gfct auth login` and `git clone` through the gateway (the gateway only accepts an https issuer, so this needs the deployment)

## 4. Infrastructure and CI/CD

- [x] 4.1 Staging and prod: Clerk module forgotten (`removed` block), Clerk DNS records dropped, Better Auth variables on the web service, gateway issuer `<app>/api/auth`; oss-demo and stress keep Clerk
- [x] 4.2 Workflows: Better Auth secrets instead of Clerk keys; issuer wait and smoke test against `<app>/api/auth`
- [x] 4.3 E2E and local env scripts, example env files and docs updated; ADR for the switch
- [ ] 4.4 Push the branch, open the PR, list the secrets to set
- [ ] 4.5 After the first apply on Better Auth: drop the `clerk` provider and `CLERK_SECRET_KEY` from staging and prod; rebuild the two-tenant E2E tokens on the web app before `STAGING_E2E_ENABLED`
