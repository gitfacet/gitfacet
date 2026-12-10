# ADR-005 — Authentication: `dev` and `oidc` providers, sign-in through the `gfct` CLI

**Status:** accepted, December 9, 2026. Replaces the "web sign-in page" and the Google-only provider of the `mvp-phase-1` proposal.

## Context

`git` can only send a user name and a password (HTTP Basic). The gateway must know who makes the request, without keeping state or owning a signing key. We also need a mode with no external dependency for the E2E suite and local development.

## Decision

1. **One identity building block, two providers**, chosen by `IDENTITY_PROVIDER` (default `oidc`):
   - `oidc`: the password is an identity token signed by the company issuer (Clerk, Google or other). Checks: RS256 algorithm, signature, issuer, audience (`OIDC_AUDIENCES`), expiry, lifetime of at most 1 h, verified email of the `ORG_DOMAIN` domain, organization `OIDC_ORG_ID` if defined. The identity is the part of the email before `@`.
   - `dev`: the identity is the HTTP Basic user name, without verification. Reserved for the E2E suite and local development.
2. **Only three answers**: person, refusal (401), unavailable (503, without fallback). `git` only erases the stored token after a 401.
3. **`dev` never implicit**: never by default nor as a fallback; with `dev`, any `OIDC_*` or `ORG_DOMAIN` variable stops the startup; warning at startup and provider name in every log line.
4. **Sign-in through the `gfct` CLI**, in the manner of `gh auth login`: `gfct auth login --url <gateway>` reads the `/.well-known/oauth-protected-resource` discovery (RFC 9728 standard: public document that gives the issuer and the CLI's OAuth client, field `gitfacet_cli_client_id`), opens the sign-in in the browser with PKCE S256 (protection against theft of the sign-in code), callback on `127.0.0.1`, then configures `git` to use `gfct` as the credential helper for that address only. Automatic token renewal.
5. **No web sign-in page** on the gateway; the discovery answers 404 in `dev`.

## Consequences

- The rest of the gateway only sees an identifier; changing provider does not change permissions.
- A token stays valid until it expires (at most 1 h) even after someone leaves: permissions, on the other hand, are recomputed on every request.
- `logout` and `whoami` remain to be written in the CLI.
- Specifications: [`identite`](../../openspec/specs/identite/spec.md), [`cli`](../../openspec/specs/cli/spec.md).

## Rejected alternatives

- **Web page that displays a token to copy**: manual handling, token exposed in the clipboard.
- **SSH keys or GitHub tokens**: the gateway would have to manage a key directory, contrary to "no state".
- **Tokens signed by the gateway**: a signing key to protect and rotate.
- **Automatic fallback to `dev` if the issuer is unreachable**: anyone would become super-admin during an outage.
