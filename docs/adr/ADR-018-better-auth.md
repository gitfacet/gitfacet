# ADR-018 — Sign-in with Better Auth, the web app as OIDC issuer

## Status

Accepted, December 14, 2026. Implemented by OpenSpec change
[`switch-to-better-auth`](../../openspec/changes/switch-to-better-auth/proposal.md). Replaces the
Clerk parts of ADR-008 for staging and production; ADR-011's generic OIDC gateway is unchanged.

## Context

The web app, the gateway and `gfct` relied on Clerk for accounts, organizations, OAuth and machine
tokens. Each environment needed its own Clerk instance, five DNS records, a bootstrap script and
an issuer wait in the deployment. Clerk machines and longer-lived OAuth tokens also fit service
accounts and client credentials (ADR-015) poorly. The V1 MCP connector is for human user sessions
and does not issue or accept service-account tokens.

## Decision

1. **Better Auth runs inside the web app** (`web/lib/server/auth.ts`), on the web service's
   Postgres. Plugins: organization (workspaces), email OTP, JWT (RS256), OAuth provider, device
   authorization; Better Auth Infrastructure (`dash()`, `sendEmail`) when `BETTER_AUTH_API_KEY`
   is set, for the dashboard, audit logs and email.
2. **The web app is the OIDC issuer**: `https://<web domain>/api/auth`, keys at `/api/auth/jwks`.
   The gateway keeps its generic OIDC checks (ADR-011) with `OIDC_ISSUER` pointing there and
   `OIDC_AUDIENCES=gfct`.
3. **Identifiers keep their shapes**: users `user_…`, organizations `org_…`, machines `mch_…`, so
   `.org/identities.yaml`, the gateway and the internal API need no change beyond the issuer URL.
4. **`gfct` is a trusted public client** (`client_id` `gfct`, PKCE, loopback redirect, device flow,
   no consent screen). ID tokens last one hour; refresh tokens rotate.
5. **Service account tokens are signed by the same keys** (`signJWT`, `sub` = `mch_…`, at most one
   hour), after the client credentials checks of the web app.
6. **MCP clients register dynamically for human user sessions** and get JWT access tokens whose
   audience is the workspace's MCP resource, checked locally. Service accounts are excluded in V1.
   Autonomous agents use Git and `gfct`.
7. **Fresh start**: no Clerk user, organization or machine is migrated; migration
   `0005_better_auth.sql` empties the workspaces.
8. **Infrastructure**: staging and production use Better Auth directly. The open-source demo
   points at the production Better Auth issuer and performs one transient state cleanup of its
   former Clerk module. Stress creates an ephemeral OIDC issuer for each run.

## Consequences

- One fewer vendor per environment for sign-in; secrets per environment are `BETTER_AUTH_SECRET`,
  `BETTER_AUTH_API_KEY` and, optionally, the Google OAuth client.
- The issuer's availability is the web app's: the gateway's `/ready` check needs the web service.
- `BETTER_AUTH_SECRET` also encrypts the signing keys in Postgres: rotating it signs everyone out
  and needs new keys.
- Rolling staging or production back to an image from before this change does not work once the
  migration ran (the schema and the workspaces changed).
- The two-tenant staging E2E minted its tokens from Clerk; it stays off until it uses the web
  app's service accounts.
