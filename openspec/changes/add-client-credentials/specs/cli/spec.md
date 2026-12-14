# Spec Delta

## ADDED Requirements

### Requirement: Choice of client-credentials sign-in
`gfct auth login --url <gateway>` SHALL sign in with client credentials when it has both a client ID and a secret, and interactively when it has neither. The client ID SHALL come from `--client-id`, else `GITFACET_CLIENT_ID`; the secret from `--client-secret`, else `GITFACET_CLIENT_SECRET`. Having only one of the two MUST fail without changing anything, naming the missing value. Before the exchange, the CLI SHALL print which client ID it uses and where it came from.

#### Scenario: variables set, no flag
- **GIVEN** `GITFACET_CLIENT_ID` and `GITFACET_CLIENT_SECRET` hold valid credentials of `agent-ci`
- **WHEN** a CI job runs `gfct auth login --url https://git.acme.test` then `git clone https://git.acme.test/acme/company.git`
- **THEN** the CLI says it signs in as client `gfc_1` from `GITFACET_CLIENT_ID`, opens no browser, and the clone has the permissions of `agent-ci`

#### Scenario: flags win over variables
- **GIVEN** `GITFACET_CLIENT_ID=gfc_1` is set
- **WHEN** one runs `gfct auth login --url https://git.acme.test --client-id gfc_2 --client-secret gfcs_…`
- **THEN** the CLI signs in as `gfc_2`

#### Scenario: secret missing
- **GIVEN** `GITFACET_CLIENT_ID` is set and no secret is given
- **WHEN** one runs `gfct auth login --url https://git.acme.test`
- **THEN** it fails, says `--client-secret` or `GITFACET_CLIENT_SECRET` is missing, and leaves the `git` configuration unchanged

#### Scenario: neither set
- **WHEN** alice runs `gfct auth login --url https://git.acme.test` with no client ID anywhere
- **THEN** the interactive sign-in starts as before

### Requirement: Client-credentials exchange
For a client-credentials sign-in, the CLI SHALL take the token endpoint from `gitfacet_token_endpoint` in the gateway's discovery document, check the credentials with one exchange, then configure `git` as the interactive sign-in does. It SHALL never open a browser or wait for input.

#### Scenario: gateway without a token endpoint
- **GIVEN** the discovery document has no `gitfacet_token_endpoint`
- **WHEN** a job signs in with client credentials
- **THEN** it fails and says the gateway does not offer client credentials

### Requirement: Where the client secret is kept
For a client-credentials sign-in, the CLI SHALL store for the gateway's exact origin the client ID, the token endpoint and the current token. A secret read from `GITFACET_CLIENT_SECRET` MUST NOT be written to any file. A secret given with `--client-secret` SHALL be stored in `hosts.json` (0600), so that renewal works without the flag, and the CLI SHALL warn that a secret on the command line can appear in shell history and process lists.

#### Scenario: secret from the environment
- **GIVEN** a CI job signed in with `GITFACET_CLIENT_SECRET`
- **WHEN** one searches the CLI's folder and the `git` configuration for the secret
- **THEN** it is found nowhere

#### Scenario: secret from the flag
- **WHEN** a developer signs in with `--client-secret`
- **THEN** the CLI warns about shell history, and `gfct auth logout` removes the stored secret

### Requirement: Renewal with client credentials
For a client-credentials sign-in, when the stored token expires in less than 2 minutes, `gfct auth git-credential get` SHALL exchange the secret for a new token, taking `GITFACET_CLIENT_SECRET` if set at that moment, else the stored secret. Without either, or if the exchange is refused, it MUST return nothing and say which secret is needed.

#### Scenario: long CI job
- **GIVEN** a CI job signed in with client credentials 70 minutes ago and `GITFACET_CLIENT_SECRET` is still set
- **WHEN** the job runs `git push`
- **THEN** the CLI exchanges the secret for a new token and the push succeeds

## MODIFIED Requirements

### Requirement: Credential helper
`gfct auth git-credential get` SHALL return the identity token only if the protocol, host and port requested by `git` are exactly those of a stored gateway. For an interactive sign-in, if the token expires in less than 2 minutes, the CLI SHALL renew it with the refresh token; without one, it MUST return nothing and invite the user to sign in again. `erase` SHALL erase the token only if it is the one `git` reports as refused, which `git` does after a 401, never a 503.

#### Scenario: transparent renewal
- **GIVEN** alice's token expires in 1 minute and a refresh token is stored
- **WHEN** she runs `git fetch`
- **THEN** the CLI obtains a new token, stores it and returns it to `git`

#### Scenario: gateway unavailable
- **GIVEN** the gateway answers 503 because the issuer is unreachable
- **WHEN** alice runs `git fetch`
- **THEN** `git` fails without calling `erase` and the token stays stored

### Requirement: Sign-in through discovery
`gfct auth login --url <gateway>` SHALL read `GET <gateway>/.well-known/oauth-protected-resource` and take from it the issuer (`authorization_servers[0]`), the CLI's OAuth client (`gitfacet_cli_client_id`) and, if present, its public secret. If the gateway advertises nothing, the CLI MUST stop with a message that suggests `--issuer` and `--oidc-client-id`, which, if both are given, replace the discovery. The issuer MUST be https. The CLI SHALL then read `<issuer>/.well-known/openid-configuration`.

#### Scenario: sign-in without options
- **GIVEN** the gateway `https://git.acme.test` advertises `authorization_servers = ["https://clerk.acme.test"]` and `gitfacet_cli_client_id = "gfct-cli"`
- **WHEN** alice runs `gfct auth login --url https://git.acme.test`
- **THEN** the CLI opens the sign-in page of `https://clerk.acme.test` for the client `gfct-cli`

#### Scenario: gateway without discovery
- **GIVEN** a gateway in `IDENTITY_PROVIDER=dev`
- **WHEN** `gfct auth login --url http://localhost:8080` is run
- **THEN** the CLI stops with a non-zero code and a message that cites `--issuer` and `--oidc-client-id`

### Requirement: OAuth client declared at the issuer
The CLI client SHALL be a public client (without a confidential secret), with PKCE, a callback address on the loopback `http://127.0.0.1/callback` whatever the port, and renewal allowed. Its identifier MUST be in the gateway's `OIDC_AUDIENCES`. With Google, it is a "desktop application" client, whose non-confidential secret is published through `OIDC_CLI_CLIENT_SECRET` or passed with `--oidc-client-secret`.

#### Scenario: client absent from OIDC_AUDIENCES
- **GIVEN** `OIDC_AUDIENCES` does not contain the identifier of the CLI client
- **WHEN** alice signs in then runs `git fetch`
- **THEN** the gateway refuses the token with HTTP 401
