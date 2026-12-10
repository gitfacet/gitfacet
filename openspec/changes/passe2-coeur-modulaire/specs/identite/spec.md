## MODIFIED Requirements

### Requirement: Identity building block interface
For each Git request, the gateway SHALL ask the identity building block a single question, with the HTTP Basic user name and password as its only inputs, **before** looking up the served repository. The building block MUST return exactly one of three answers: a person, a refusal (HTTP 401 with `WWW-Authenticate: Basic`), or "unavailable" (HTTP 503 **without** `WWW-Authenticate`, without falling back to another provider). A person SHALL have two fields: `person`, the name used in the permission files (requirement "Shape of the returned identity"), and `external_subject`, a stable identifier at the provider (`sub` in `oidc`, the name itself in `dev`). The building block MUST NOT decide any permission nor read the repository: groups, `@all` and super-admins stay in the core. The reason for a refusal goes to the log, never to the client.

#### Scenario: refusal by the building block (L01, L02)
- **WHEN** a request arrives without an `Authorization` header, or with invalid credentials
- **THEN** the gateway answers HTTP 401 with `WWW-Authenticate: Basic`, and the core reads neither the permissions nor the view

#### Scenario: anonymous on a repository that is not served
- **WHEN** a request without `Authorization` targets a repository the gateway does not serve
- **THEN** the answer is HTTP 401, byte for byte the same as for the served repository, and the repository is not looked up

#### Scenario: identity provider down, token kept
- **GIVEN** the `oidc` provider is active and the address of the issuer's public keys no longer answers when the building block must reload them
- **WHEN** alice runs `git fetch` with a well-formed token
- **THEN** the gateway answers HTTP 503 without `WWW-Authenticate`; `git` does not erase the stored token (it only does so after a 401)

### Requirement: Token checks (oidc provider)
A token MUST be refused (HTTP 401) unless all these checks succeed: RS256 algorithm only (`none` and HMAC refused); valid signature for the designated key; `iss` equal to the issuer; `aud` single and present in `OIDC_AUDIENCES`; `exp` not exceeded by more than 60 s; `iat` not in the future by more than 60 s; lifetime `exp - iat` of at most `OIDC_MAX_LIFETIME_SECS` (default `3600` s / 1 h); `sub` non-empty, of at most 255 bytes, without control characters; if `OIDC_ORG_ID` is defined, `org_id` equal to that value. `OIDC_USER_CLAIM` (default `email`) SHALL choose the claim that gives `person`: with `email`, the part of the address before `@`, lowercased; with another name (for example `preferred_username`), the value of that claim, lowercased. The result is subject to the "Shape of the returned identity" requirement. The checks `email` present, `email_verified` true, `hd` equal to `ORG_DOMAIN` if present and email of the `ORG_DOMAIN` domain MUST apply when the chosen claim is `email` or when `ORG_DOMAIN` is defined. `external_subject` SHALL equal `sub`.

#### Scenario: valid identity
- **WHEN** alice presents a token whose `email` is `Alice@acme.test`, `email_verified` true, with `ORG_DOMAIN=acme.test`
- **THEN** her identity is `alice`, with the value of `sub` as stable identifier

#### Scenario: Clerk user name
- **GIVEN** `OIDC_USER_CLAIM=preferred_username` and `OIDC_ORG_ID=org_acme`, without `ORG_DOMAIN`
- **WHEN** a valid token of `org_acme` carries `preferred_username` = `Alice.M`
- **THEN** her identity is `alice.m`

#### Scenario: refused tokens
- **WHEN** a token signed `alg: none`, a token expired 5 minutes ago, a token whose `aud` is `[client-cli, autre-appli]`, a token without `sub`, or a token of an email `alice@acme-labs.test` is presented
- **THEN** each one is refused with HTTP 401

#### Scenario: foreign Clerk organization
- **GIVEN** `OIDC_ORG_ID=org_acme`
- **WHEN** a valid token whose `org_id` is `org_autre` is presented
- **THEN** it is refused with HTTP 401

### Requirement: Discovery for the CLI (RFC 9728)
With the `oidc` provider, `GET /.well-known/oauth-protected-resource` SHALL answer without authentication a JSON document that contains `resource` (the public address of the gateway, `PUBLIC_URL`, never derived from the request), `authorization_servers` (`[OIDC_ISSUER]`) and, if configured, `gitfacet_cli_client_id` (`OIDC_CLI_CLIENT_ID`, public OAuth client of the CLI) and `gitfacet_cli_client_secret` (`OIDC_CLI_CLIENT_SECRET`, only for a "desktop application" client whose secret is not confidential). The CLI client MUST be among the accepted audiences, since the token it obtains carries `aud` = its identifier. With `dev`, this address MUST answer HTTP 404.

#### Scenario: discovery in oidc
- **GIVEN** `OIDC_ISSUER=https://clerk.acme.test`, `OIDC_CLI_CLIENT_ID=gfct-cli`, `PUBLIC_URL=https://git.acme.test`
- **WHEN** the CLI calls `GET https://git.acme.test/.well-known/oauth-protected-resource`
- **THEN** the answer contains `resource` = `https://git.acme.test`, `authorization_servers` = `["https://clerk.acme.test"]` and `gitfacet_cli_client_id` = `gfct-cli`

#### Scenario: no discovery in dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the answer is HTTP 404
