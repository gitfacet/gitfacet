# Add client credentials for service accounts

## Why

Service accounts (ADR-015, `add-service-accounts`) can only use tokens that a person creates by hand in the team settings, valid 15 minutes or 1 hour. That works for a one-off run but not for CI or a long-running agent: a token stored as a CI secret is dead within the hour, and nothing can create a new one without a person. CI jobs and agents need a credential they can keep, which only ever travels as short-lived tokens. The standard answer is the OAuth 2.0 client credentials grant (RFC 6749 §4.4): a client ID and a secret, exchanged for an access token.

## What Changes

- Each service account gets a **client ID** (`gfc_…`, public) and up to five **client secrets** (`gfcs_…`). A super-admin or the account's owner creates a secret from the team settings; it is shown once, stored only as a hash, named, and revocable on its own.
- New **token endpoint** on the web app, `POST /api/oauth/token` (`grant_type=client_credentials`). It checks the secret, the account's workspace and repository binding, and that the account is still in `.org/identities.yaml` at the head of the served branch, then returns a Clerk machine JWT valid at most one hour. The gateway checks that token exactly as it does today.
- The gateway's discovery document (`/.well-known/oauth-protected-resource`) advertises the token endpoint as `gitfacet_token_endpoint`.
- **`gfct auth login`** signs in with client credentials when it finds a client ID and a secret: from `--client-id` / `--client-secret`, else from `GITFACET_CLIENT_ID` / `GITFACET_CLIENT_SECRET`. With neither, it signs in interactively as before. It checks the credentials with one exchange and configures git. Its credential helper then gets a new token whenever the cached one expires within two minutes, so jobs longer than an hour keep working. A secret from the environment is never written to disk; one passed with `--client-secret` is kept in `hosts.json` (0600) so renewal works.
- **BREAKING (CLI):** the browser sign-in's OAuth client overrides become `--oidc-client-id` / `--oidc-client-secret`, freeing `--client-id` / `--client-secret` for client credentials. They are only needed when a gateway does not advertise its CLI client.
- Removing a service account, or its entry from the directory, stops the exchange at the next request; revoking one secret stops only that secret.

## Capabilities

### Modified Capabilities
- `identite`: client ID and secrets for service accounts, the token endpoint, and `gitfacet_token_endpoint` in discovery (added requirements only).
- `cli`: client-credentials sign-in and on-demand renewal in the credential helper.

## Out of scope

- Federation with CI providers' own identity tokens (GitHub Actions, GitLab CI): a possible next step, with its own change.
- Groups of service accounts.
- The home page terminal: it mentions environment variables only once this change ships.

## Impact

`web/lib/service-accounts.ts` and a new `web/lib/client-credentials.ts`; a migration adding `client_id` to `workspace_service_accounts` and a `workspace_service_account_secrets` table; routes under `/api/org/repos/[id]/identities/…/secrets` and `POST /api/oauth/token`; `web/proxy.ts` (the token endpoint authenticates itself, so it is excluded from Clerk) and `web/lib/proxy-matcher.test.ts`; the team settings page; `server/modules/identity-oidc` (discovery field, new variable `GITFACET_TOKEN_ENDPOINT`); `cli/src` (login mode, store, credential helper); docs.
