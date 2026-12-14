# Tasks

## 1. Data

- [x] 1.1 Migration `0004`: unique `client_id` on `workspace_service_accounts` (backfilled for existing rows) and `workspace_service_account_secrets` with cascade delete; verify with the `db` tests
- [x] 1.2 Generate the client ID when a service account is created (`createServiceAccount`)

## 2. Secrets (web)

- [x] 2.1 `web/lib/client-credentials.ts`: create (shown once, SHA-256 stored, cap of five), list (name, creator, dates, never the hash), revoke; same caller rule as `mayMintToken`
- [x] 2.2 Routes under `/api/org/repos/[id]/identities/[name]/secrets`: create, list, revoke; a member without rights gets the opaque not-found answer (test)
- [x] 2.3 Removing a service account deletes its secrets; verify with a test

## 3. Token endpoint (web)

- [x] 3.1 `POST /api/oauth/token`: client credentials grant, HTTP Basic or form body, `expires_in` 900 or 3600, constant-time compare, directory check at head, Clerk `mintJwt`, `last_used_at`
- [x] 3.2 Same `401 invalid_client` body for unknown client, wrong or revoked secret, unbound account and account missing from the directory; no Clerk call in those cases (tests)
- [x] 3.3 Rate limit per client ID and per address; never log the secret or the token
- [x] 3.4 Exclude the route from Clerk in `web/proxy.ts`; add it to the self-authenticated list in `lib/proxy-matcher.test.ts`

## 4. Team settings

- [x] 4.1 Per service account: client ID, secrets list with last use, "Create secret" (shown once with copy button and a CI example), "Revoke"

## 5. Gateway

- [x] 5.1 `identity-oidc`: `gitfacet_token_endpoint` in discovery from `GITFACET_TOKEN_ENDPOINT` (HTTPS required outside loopback); verify with identity-oidc tests

## 6. CLI

- [x] 6.0 Rename the browser sign-in's OAuth client overrides to `--oidc-client-id` / `--oidc-client-secret` (README, messages, tests)
- [x] 6.1 `gfct auth login`: `--client-id` / `--client-secret` flags, else `GITFACET_CLIENT_ID` / `GITFACET_CLIENT_SECRET`; both → client credentials, neither → interactive, one → error; print the client ID and its source
- [x] 6.2 Client-credentials sign-in: discover the endpoint, one exchange, store mode, client ID, endpoint and token; store the secret only when it came from `--client-secret`, with a warning; `logout` deletes it
- [x] 6.3 Credential helper: renew by exchange when under two minutes left, with `GITFACET_CLIENT_SECRET` first, else the stored secret; clear message when neither exists
- [x] 6.4 `gfct auth whoami` shows the mode and client ID; tests for no secret on disk (environment case), stored secret (flag case) and renewal

## 7. Docs and rollout

- [x] 7.1 Docs: "Use GitFacet from CI" with GitHub Actions and GitLab CI examples; update ADR-015 consequences
- [ ] 7.2 Deploy the web app, then the gateways with `GITFACET_TOKEN_ENDPOINT` (set by `infra/envs/{staging,prod}`, applied after `web`), then release `gfct`
- [ ] 7.3 On staging: create a secret, run a CI job longer than one hour that clones and pushes, then revoke the secret and check the next exchange fails
- [ ] 7.4 Add the CI line to the home page terminal
