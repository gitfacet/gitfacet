# Proposal

## Why

Clerk is GitFacet's identity provider: web sessions, organizations (workspaces), invitations, Clerk machines for service accounts, and the OIDC issuer that the gateway and `gfct` trust. We want to own the issuer, its signing keys and our user data, and stop paying per active user. Better Auth runs inside the web app on our own Postgres; Better Auth Infrastructure (the hosted `dash()` add-on) adds the dashboard, audit logs and transactional email. No staging or production data has to survive: this is a fresh start.

## What Changes

- **BREAKING** The web app signs people in with Better Auth (email and password, Google, one-time email code) instead of Clerk. Every existing Clerk account, organization and machine is abandoned.
- Workspaces are Better Auth organizations; invitations use its organization plugin and are emailed through Better Auth Infrastructure.
- The web app becomes the OIDC issuer at `<app>/api/auth`: OAuth 2.1 provider with PKCE, rotating refresh tokens, device authorization and dynamic client registration for MCP clients; RS256 keys published at `/api/auth/jwks`. ID tokens carry `email` and `email_verified`, so the gateway's token checks are unchanged.
- Identifiers keep their shapes: users `user_…`, organizations `org_…`, service accounts `mch_…`. Service accounts are no longer Clerk machines: the client credentials endpoint signs their tokens with the issuer's keys.
- `gfct` keeps its flows; it saves the rotated refresh token after every renewal and re-reads the stored one under the lock before renewing.
- MCP bearer tokens are verified locally against the issuer's keys instead of through Clerk.
- **BREAKING** Infrastructure: staging and production drop the Clerk module (forgotten from the state, not deleted at Clerk), its DNS records and the issuer wait; `oss-demo` and `stress`, which run a standalone gateway without the web app, keep their Clerk development instances. CI/CD sets `BETTER_AUTH_SECRET`, `BETTER_AUTH_API_KEY` and the Google OAuth client instead of the Clerk keys, and the gateway's `OIDC_ISSUER` points at the web app.

## Capabilities

### New Capabilities
- `web-auth`: how people sign in to the web app, how workspaces and invitations work, and the OIDC issuer the web app exposes to the gateway, `gfct` and MCP clients.

### Modified Capabilities
- `onboarding-memory-bootstrap`: the admin re-verification uses the workspace organization's roles instead of Clerk's.

## Impact

- `web/`: `lib/server/clerk.ts` replaced by `lib/server/auth.ts`, `proxy.ts`, auth pages and forms, header, onboarding, team settings, MCP authentication, every route that called Clerk, a database migration for Better Auth's tables and the `workspaces.org_id` rename.
- `server/`: comments and test fixtures only; the gateway keeps generic OIDC checks.
- `cli/`: refresh token rotation.
- `infra/`, `.github/workflows/`, `dist/`, `tests/e2e/`: Clerk resources, scripts and secrets replaced.
- New dependencies: `better-auth`, `@better-auth/oauth-provider`, `@better-auth/infra`. Removed: `@clerk/nextjs` and the Clerk Terraform provider.
