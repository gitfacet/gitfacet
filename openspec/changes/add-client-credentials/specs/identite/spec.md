# Spec Delta

## ADDED Requirements

### Requirement: Client ID of a service account
Each service account SHALL have a client ID of the form `gfc_` followed by random characters, unique across all workspaces and public. It SHALL be bound, like the account's machine, to one workspace and repository. All secrets of an account SHALL act as that account, with the rights granted to it in `.permissions`.

#### Scenario: two roles, two accounts
- **GIVEN** `agent-docs` may read `docs/` and `agent-deploy` may write `deploy/`
- **WHEN** a job signs in with the client ID of `agent-docs`
- **THEN** it receives what `agent-docs` may read and cannot push to `deploy/`

### Requirement: Client secrets
A client secret SHALL be created only by a super-admin of the repository's directory or by the account's owner. It SHALL be `gfcs_` followed by at least 32 random bytes, returned once at creation, and stored only as its SHA-256 hash with a name, its creator, its creation date and its last use.

#### Scenario: secret shown once
- **GIVEN** etienne is a super-admin and `agent-ci` is a service account
- **WHEN** etienne creates a secret named `github-actions` for `agent-ci`
- **THEN** the answer contains the client ID and the secret, and no later request returns the secret

#### Scenario: member without rights
- **GIVEN** bob is neither a super-admin nor the owner of `agent-ci`
- **WHEN** bob asks to create, list or revoke a secret of `agent-ci`
- **THEN** he receives the same not-found answer as for a service account that does not exist

### Requirement: Secret limit and revocation
A service account SHALL have at most five active secrets. Revoking a secret SHALL delete it. Removing the service account SHALL delete all its secrets.

#### Scenario: sixth secret refused
- **GIVEN** `agent-ci` has five active secrets
- **WHEN** its owner creates another one
- **THEN** the request is refused and asks to revoke a secret first

### Requirement: Token endpoint (client credentials)
The web app SHALL serve `POST /api/oauth/token` without a Clerk session, following RFC 6749 §4.4. It SHALL accept `grant_type=client_credentials` with the client ID and secret in HTTP Basic or in the form body, and an optional `expires_in` of 900 or 3600 (default 3600). On success it SHALL return `access_token` (a Clerk machine JWT for the account's machine), `token_type` and `expires_in`.

#### Scenario: CI job gets a token
- **GIVEN** `agent-ci` has client ID `gfc_1` and a valid secret, and is declared in `.org/identities.yaml`
- **WHEN** a CI job posts `grant_type=client_credentials` with `gfc_1` and its secret
- **THEN** it receives a token valid one hour that the gateway accepts as `agent-ci`

### Requirement: Token endpoint checks
The token endpoint SHALL mint a token only when the secret matches an active secret in constant time, the account is bound to an active repository of its workspace, and `.org/identities.yaml` at the head of the served branch still declares the account with the same machine `sub`. Every other case SHALL answer HTTP 401 `invalid_client`, with the same body whatever the reason, and without calling Clerk.

#### Scenario: account removed from the directory
- **GIVEN** a commit removed `agent-ci` from `.org/identities.yaml`
- **WHEN** a CI job posts a secret of `agent-ci` that was valid before
- **THEN** it receives HTTP 401 `invalid_client` and no call is made to Clerk

#### Scenario: revoked secret
- **WHEN** a CI job posts a secret that its owner has revoked
- **THEN** it receives HTTP 401 `invalid_client`, the same answer as for an unknown client ID

### Requirement: Token endpoint protection
The token endpoint SHALL limit attempts per client ID and per address. It SHALL never write a secret or a token to a log.

#### Scenario: repeated wrong secrets
- **WHEN** an address sends many wrong secrets for `gfc_1` in a short time
- **THEN** further attempts are refused with HTTP 429 until the window passes

### Requirement: Token endpoint in discovery
With the `oidc` provider and `GITFACET_TOKEN_ENDPOINT` set, the discovery document (`/.well-known/oauth-protected-resource`) SHALL also contain `gitfacet_token_endpoint` with that address. The address MUST be HTTPS except on the loopback.

#### Scenario: token endpoint advertised
- **GIVEN** `GITFACET_TOKEN_ENDPOINT=https://app.acme.test/api/oauth/token`
- **WHEN** the CLI calls the discovery address
- **THEN** the answer contains `gitfacet_token_endpoint` = `https://app.acme.test/api/oauth/token`
