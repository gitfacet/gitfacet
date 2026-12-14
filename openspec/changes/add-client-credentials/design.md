# Design: client credentials for service accounts

## Context

ADR-015 gave agents their own identity: a `type: service` entry in `.org/identities.yaml`, bound to a Clerk machine (`sub: mch_…`), which `workspace_service_accounts` ties to one workspace and repository. The gateway accepts that machine's JWTs (at most one hour) as the HTTP Basic password. Today only a person mints them, from the team settings (`mintServiceToken` in `web/lib/service-accounts.ts`). ADR-015 lists the gap: "Long-running agents need the machine secret key to mint their own (not exposed by the app yet)."

`gfct` already acts as git's credential helper per gateway origin (`cli/src/credential.rs`), renewing interactive tokens with a refresh token when they expire within two minutes.

## Goals / Non-Goals

**Goals**
- A CI job or agent keeps one long-lived credential and only short-lived tokens go over the wire to the gateway.
- One standard shape that security reviewers recognize: OAuth 2.0 client credentials.
- No change to how the gateway checks tokens; it stays stateless.
- Revocation that works at the next request, per secret or per account.

**Non-Goals**
- Federation with CI providers' identity tokens (GitHub Actions, GitLab CI).
- Groups of service accounts; long-lived tokens accepted by the gateway.

## Decisions

### Rights belong to the service account, not to the secret
A client ID identifies one service account; all its secrets act as that account, with the folders granted to it in `.permissions`. Several CI jobs that need the same rights share one account, each with its own named secret so one can be revoked without touching the others. Jobs that need different rights use different service accounts, each with its own client ID. This keeps permissions where they already live (the directory and `.permissions`, reviewed as diffs) and avoids a second permission system attached to credentials.

### GitFacet secrets, hashed, rather than Clerk's machine secret key
- **Chosen:** the web app generates `gfcs_` + 32 random bytes (base64url), shows it once and stores its SHA-256. A fast hash is enough because the secret is random and high-entropy; comparison is constant-time.
- **Rejected: exposing the Clerk machine secret key.** One key per machine (no per-job revocation, no names, no last use), it would put Clerk in every CI configuration, and it would let a key holder call Clerk directly, bypassing the directory check below.

### At most five secrets per account
Enough for rotation (create new, deploy, revoke old) plus a few jobs; a hard cap keeps forgotten secrets visible.

### Client ID `gfc_…`, not the machine id
Stored as a new unique column of `workspace_service_accounts`. Keeps Clerk ids out of customer configuration, so the machine could be replaced later without changing CI secrets.

### Token endpoint in the web app, `POST /api/oauth/token`
The web app already holds the Clerk client, the `workspace_service_accounts` binding and the GitHub read access needed to check the directory. Checks, in order, all answering the same `401 invalid_client`: rate limit, client ID known, secret matches an active secret, binding to an active repository of the workspace, `.org/identities.yaml` at the served head still declares the account with the same `sub`. Only then does it call Clerk (`mintJwt`, 900 or 3600 seconds) and update `last_used_at`. The directory check means removing the entry in Git revokes every secret at once, consistent with ADR-015 ("Revoking a service account is a commit that removes its entry").

The route authenticates itself, so `web/proxy.ts` excludes it from Clerk like `api/internal` and `api/github/webhook`, and `proxy-matcher.test.ts` gains it in the self-authenticated list. Following CLAUDE.md, it returns no repository content.

### Discovery
The gateway's `/.well-known/oauth-protected-resource` gains `gitfacet_token_endpoint` from a new variable `GITFACET_TOKEN_ENDPOINT`. `gfct` already reads this document for interactive sign-in, so CI only needs the gateway address it clones from.

### `gfct`: detect client credentials, renew on demand
`gfct auth login` needs no mode flag. It takes the client ID from `--client-id`, else `GITFACET_CLIENT_ID`, and the secret from `--client-secret`, else `GITFACET_CLIENT_SECRET`. Both present: client credentials. Neither: the interactive sign-in, unchanged. Only one: an error, so a half-configured job fails instead of opening a browser in CI. Because a developer may have the variables set in their shell by accident, the CLI always prints the client ID it uses and its source before the exchange.

It validates the credentials with one exchange and stores, in `hosts.json` (0600) for the exact origin, `mode: client_credentials`, the client ID, the token endpoint and the current token. `git-credential get` returns the cached token if it has more than two minutes left, otherwise exchanges again.

Where the secret lives decides how renewal works:
- **From `GITFACET_CLIENT_SECRET`** (the CI case): never written to disk; renewal reads the variable again. If it is gone (another shell), `get` returns nothing with a clear message.
- **From `--client-secret`** (a developer or a script): stored in `hosts.json`, like `gh` stores its token, otherwise renewal would fail after an hour. The CLI warns that the command line can end up in shell history and process lists; `gfct auth logout` deletes it. When both exist, the variable wins.

## Risks / Trade-offs

- **A leaked secret works until revoked.** Mitigated by per-secret revocation, last-use dates in the settings, and tokens that still live at most an hour once minted.
- **The token endpoint reads GitHub on every exchange** (directory at head). Bounded by `gfct` reusing tokens for up to an hour; cache the directory read briefly if load demands it.
- **Clerk outage** stops new tokens; tokens already minted keep working until expiry, as today.
- **Brute force** on the endpoint: secrets are 256-bit, and attempts are rate limited per client ID and address.

## Migration Plan

Additive. Migration `0004`: `client_id` column (generated for existing service accounts) and `workspace_service_account_secrets` (`id`, `service_account` FK with cascade delete, `name`, `secret_hash`, `created_by`, `created_at`, `last_used_at`). Deploy the web app (endpoint and settings), then set `GITFACET_TOKEN_ENDPOINT` on the gateway, then release `gfct`. Rollback: unset the variable; existing manual tokens are unaffected.

## Open Questions

- Should the owner of a service account see the secrets created by a super-admin, or only their own?
- Default token lifetime for `gfct`: one hour (fewer exchanges) or 15 minutes (shorter exposure)?
