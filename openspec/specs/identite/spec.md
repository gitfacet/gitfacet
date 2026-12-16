# identite — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/identite/spec.md`, consolidated on December 16, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) (ADR-005: dual `dev` / OIDC authentication, ADR-015: user and service identities) and the code of `server/modules/identity-dev/src/lib.rs` and `server/modules/identity-oidc/src/lib.rs`. The directory now covers users and service accounts, while the legacy `.org/users.yaml` format remains readable. There is no web sign-in page (sign-in goes through the `gfct` CLI, `cli` capability); the OIDC issuer is generic (Better Auth, Clerk, Google, or another provider); in `dev`, the identity is the HTTP Basic user name. Implementation status: in place in `server/` (`dev` and `oidc` providers, RFC 9728 discovery).

## Purpose

Define how the git-acl gateway establishes who performs a Git operation, without a signing secret of its own and without state. Identity is an interchangeable building block behind a single interface: the gateway hands it the HTTP credentials received from `git` and asks it a single question, "who made this request?". Two providers exist: `dev` for the hermetic E2E suite and local development, `oidc` for any real deployment (Railway).

Service-account JWTs, when enabled by a deployment, have a maximum lifetime of one hour. The gateway does not mint or renew them. Removing a service-account entry from the repository directory revokes it at the next request, even while a previously issued JWT is still within its expiry. Revoking or deleting the database client secret deletes its database row, and each token exchange queries the current database store, so future exchanges fail. It cannot erase a JWT already accepted by the stateless gateway before expiry unless the directory entry is also removed. Service accounts use Git and `gfct` for autonomous work. They do not use the MCP connector in V1, and the connector does not issue service-account tokens.

Terms: the **identity building block** recognizes the bearer of a request; a **provider** (`dev` or `oidc`) is an implementation of it, chosen by `IDENTITY_PROVIDER`. **"Unavailable"** means that the building block cannot decide because a service it depends on does not answer. The **core** is the rest of the gateway (permissions, view, push). HTTP Basic is the standard way `git` sends a user name and a password. OIDC (OpenID Connect) is the standard company sign-in protocol; the **issuer** is the official address of the identity provider (`OIDC_ISSUER`); an **identity token** is a text signed by it in JWT format, which carries in particular `iss` (issuer), `aud` (audience), `exp` (expiry), `iat` (issued at), `email`, `email_verified`, `hd` (Google Workspace domain) and, at Clerk, `org_id`. The **RFC 9728 discovery** is a public document, at the address `/.well-known/oauth-protected-resource`, that tells a client which issuer to use to access the gateway. HTTP codes cited: 401 unauthenticated, 404 not found, 503 service unavailable.

## Requirements

### Requirement: Identity building block interface
For each Git request, the gateway SHALL ask the identity building block a single question, with the HTTP Basic user name and password as its only inputs. The building block MUST return exactly one of three answers: a person (identifier), a refusal (HTTP 401 with `WWW-Authenticate: Basic`), or "unavailable" (HTTP 503 **without** `WWW-Authenticate`, without falling back to another provider). The building block MUST NOT decide any permission nor read the repository: groups, `@all` and repository admins stay in the core. The reason for a refusal goes to the log, never to the client.

#### Scenario: refusal by the building block (L01, L02)
- **WHEN** a request arrives without an `Authorization` header, or with invalid credentials
- **THEN** the gateway answers HTTP 401 with `WWW-Authenticate: Basic`, and the core reads neither the permissions nor the view

#### Scenario: identity provider down, token kept
- **GIVEN** the `oidc` provider is active and the address of the issuer's public keys no longer answers when the building block must reload them
- **WHEN** alice runs `git fetch` with a well-formed token
- **THEN** the gateway answers HTTP 503 without `WWW-Authenticate`; `git` does not erase the stored token (it only does so after a 401)

### Requirement: Shape of the returned identity
The building block SHALL return a directory identity matching `^[a-z0-9][a-z0-9._-]*$` (lowercase letter or digit at the start, then lowercase letters, digits, dots, hyphens or underscores). Human identifiers exclude the reserved `agent-` prefix, while service accounts use that prefix and are resolved from declared entries. Every returned directory identity, including a service account, SHALL be covered by `@all`. Any other value MUST be treated as a refusal.

#### Scenario: refused identifiers (L02)
- **GIVEN** the `dev` provider is active
- **WHEN** a client presents itself as `""`, `Alice`, `élodie`, `agent-ci` or `../bad`
- **THEN** the gateway answers HTTP 401

### Requirement: Name taken from the directory
The building block SHALL return, in addition to the computed identifier, the token issuer (`iss`), the subject (`sub`) and the email if it is verified. The `dev` provider returns no issuer: its identifier is taken as is. Machine identities are resolved only against `type: service` entries. From the required directory `.org/identities.yaml` (or the legacy `.org/users.yaml`) of the state at the last head seen (ADR-012), the gateway SHALL pick as the name, in order: the name of the entry whose (`iss`, `sub`) matches; otherwise the name of the entry without `sub` whose email equals the verified email (pending link, reported in the log with the `sub` to add); otherwise the computed identifier. If that computed identifier is declared in the directory for another person, the gateway MUST answer HTTP 403: another account never inherits the permissions of an assigned name. A state without a directory is invalid: the gateway answers 503 and never falls back to the derived name.

#### Scenario: same local email, other account
- **GIVEN** the directory links `etienne` to the `sub` `user_1` of the gateway's issuer
- **WHEN** a valid token of `etienne@example.test` with the `sub` `user_7` clones the repository
- **THEN** the gateway answers HTTP 403 "identité non reconnue" ("identity not recognized")

#### Scenario: email change
- **GIVEN** the directory links `etienne` to the `sub` `user_1`
- **WHEN** the same person, now `e.dejoie@acme.test` at the provider, clones the repository
- **THEN** they receive etienne's view

#### Scenario: person absent from the directory
- **WHEN** zoe, who is not declared, clones the repository with a valid token
- **THEN** she receives the view of `@all` only

### Requirement: Credentials invisible to the rest of the product
Permission resolution, the filtered view and push control SHALL depend only on the picked name (identifier returned by the building block, or directory name). The password (token) MUST NOT be passed to josh-proxy nor to the upstream repository, nor written to the log.

#### Scenario: same identity, same view, whatever the provider
- **GIVEN** the same repository at the same head
- **WHEN** alice clones once through an instance in `dev` and once through an instance in `oidc` with a valid token of `alice@acme.test`
- **THEN** both clones have the same files and the same commit identifiers

### Requirement: Choice of the identity provider
An instance SHALL use a single provider, chosen by `IDENTITY_PROVIDER`: `oidc` if the variable is absent, otherwise its value, which MUST be exactly `oidc` or `dev`. Any other value MUST stop the process with a non-zero code.

#### Scenario: approximate value refused
- **GIVEN** `IDENTITY_PROVIDER=Dev`, or `IDENTITY_PROVIDER=test`
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code and a message that cites `IDENTITY_PROVIDER`

### Requirement: dev provider, reserved for the E2E suite and local development
With the `dev` provider, the identity SHALL be the HTTP Basic user name, taken as is, without any verification; the password is ignored. The E2E suite sends `Authorization: Basic <user>:<user>`. A name not matching the identity shape MUST be refused (HTTP 401). `dev` never returns "unavailable". It SHALL only be used for the hermetic E2E suite (`tests/e2e/`), local development and demonstrations on a controlled network: anyone who reaches the instance can take any identity there, repository admin included.

#### Scenario: suite identity
- **GIVEN** the `dev` provider is active
- **WHEN** the suite runs `git clone http://claire:claire@passerelle/acme/company-brain.git`
- **THEN** the clone succeeds with the identity `claire` and her permissions

#### Scenario: anyone can take any identity
- **GIVEN** the `dev` provider is active and `etienne` is a repository admin
- **WHEN** any client that reaches the instance presents itself as `etienne`
- **THEN** it obtains etienne's repository admin rights; this is the reason for the following requirements

### Requirement: dev provider never implicit
The `dev` provider MUST NOT be chosen by default, nor as a fallback when `oidc` is misconfigured or the issuer is unreachable. With `dev`, the presence of an `OIDC_*` variable or of `ORG_DOMAIN` MUST stop the startup with a message that names them, so that a production configuration switched by mistake does not start. A production instance (Railway) MUST NOT run in `dev` (`image-deployable` capability).

#### Scenario: production configuration switched to dev by mistake
- **GIVEN** a complete `oidc` configuration in which `IDENTITY_PROVIDER` was changed to `dev`
- **WHEN** the container starts
- **THEN** the process stops with a non-zero code, without serving any request

#### Scenario: unreachable issuer
- **GIVEN** the `oidc` provider is active and the issuer does not answer
- **WHEN** a request arrives with a well-formed token
- **THEN** it receives HTTP 503, never the identity that `dev` would give it

### Requirement: dev provider flagged
With the `dev` provider, the gateway MUST write at startup, in the log, a warning saying that the identity is the HTTP Basic user name, without verification, and that the instance must never be exposed in production. Each operation log line MUST carry the name of the active provider.

#### Scenario: startup in dev
- **WHEN** the container starts with `IDENTITY_PROVIDER=dev`
- **THEN** the log contains the warning and the provider name `dev`

### Requirement: Token presented by git (oidc provider)
With the `oidc` provider, the gateway SHALL read the identity token from the HTTP Basic password and ignore the user name. It MUST accept as its only proof an identity token signed by the configured issuer: no password, no SSH key, no GitHub token, no OAuth access token. It MUST NOT own a signing key of its own.

#### Scenario: token provided by the CLI
- **GIVEN** alice has signed in with `gfct auth login --url https://git.acme.test` (`cli` capability)
- **WHEN** she runs `git clone https://git.acme.test/acme/company-brain.git`
- **THEN** `git` obtains the token through the `gfct` credential helper and the clone succeeds with the identity `alice`

### Requirement: Issuer and public keys (oidc provider)
The issuer `OIDC_ISSUER` MUST be https. At startup, the gateway SHALL read `<issuer>/.well-known/openid-configuration`; if the advertised `issuer` field differs from the configured issuer, the process MUST stop. The public keys (`jwks_uri`) SHALL be kept in memory and reloaded when a token designates an unknown key identifier (`kid`), at most every 30 seconds. Unreachable issuer: the process stays alive, `/ready` answers 503, and a well-formed token receives "unavailable" (503), never a refusal.

#### Scenario: issuer unreachable at startup
- **GIVEN** the issuer does not answer
- **WHEN** the container starts
- **THEN** the process stays alive, `/ready` answers HTTP 503, and the instance becomes ready without a restart as soon as the issuer answers

#### Scenario: key rotation
- **GIVEN** the gateway has the issuer's key A in memory
- **WHEN** the issuer publishes a key B and signs alice's token with B
- **THEN** the gateway reloads the keys and accepts the token

### Requirement: Token checks (oidc provider)
A token MUST be refused (HTTP 401) unless all these checks succeed: RS256 algorithm only (`none` and HMAC refused); valid signature for the designated key; `iss` equal to the issuer; `aud` single and present in `OIDC_AUDIENCES`; `exp` not exceeded by more than 60 s; `iat` not in the future by more than 60 s; lifetime `exp - iat` of at most `OIDC_MAX_LIFETIME_SECS` (default `3600` s / 1 hour); `email` present and `email_verified` true; `hd`, if present, equal to `ORG_DOMAIN` (mandatory with Google); email of the `ORG_DOMAIN` domain; if `OIDC_ORG_ID` is defined, `org_id` equal to that value. The returned identifier SHALL be derived from the part of the email before `@`, lowercased: a valid identifier of at most 64 characters is kept as is; otherwise every run of characters outside `[a-z0-9._-]` becomes `-`, leading `.`, `_` and `-` are dropped, the result is cut to 64 characters, and it is `member` when nothing is left or when it would start with `agent-`. At sign-up, the web app's onboarding derives the first directory name from the email with the same rule (shared test vectors in `server/crates/core/src/person_id_vectors.json`). The members page only proposes a name that the administrator can edit, with a different rule (accents removed, trailing punctuation dropped, cut to 60 characters: `élodie@x` gives `elodie` there, `lodie` at the gateway); the gateway always uses the directory's name. A verified email MUST NOT be refused because of the characters of its local part: the derived identifier is not unique (`a+b` and `a-b` give `a-b`) and only names the account until the directory resolves it ("Name taken from the directory"). Service-account tokens follow the same signature and expiry checks and are capped at one hour.

#### Scenario: valid identity
- **WHEN** alice presents a token whose `email` is `Alice@acme.test`, `email_verified` true, with `ORG_DOMAIN=acme.test`
- **THEN** her identity is `alice`

#### Scenario: email with a plus sign (issue #187)
- **GIVEN** the directory binds `asauvage2-qa` to the `sub` `user_qa` of the gateway's issuer
- **WHEN** a valid token of `ASauvage2+QA@gmail.com` with the `sub` `user_qa` is presented
- **THEN** the token is accepted with the identifier `asauvage2-qa`, and the account gets the rights of the directory entry `asauvage2-qa`
- **AND** a valid token of `asauvage2-qa@gmail.com` with another `sub` gets HTTP 403, never those rights

#### Scenario: refused tokens
- **WHEN** a token signed `alg: none`, a token expired 5 minutes ago, a token whose `aud` is `[client-cli, autre-appli]`, or a token of an email `alice@acme-labs.test` is presented
- **THEN** each one is refused with HTTP 401

#### Scenario: foreign Clerk organization
- **GIVEN** `OIDC_ORG_ID=org_acme`
- **WHEN** a valid token whose `org_id` is `org_autre` is presented
- **THEN** it is refused with HTTP 401

### Requirement: Discovery for the CLI (RFC 9728)
With the `oidc` provider, `GET /.well-known/oauth-protected-resource` SHALL answer without authentication a JSON document that contains `resource` (the public address of the gateway, `PUBLIC_URL` or derived from the request), `authorization_servers` (`[OIDC_ISSUER]`) and, if configured, `gitfacet_cli_client_id` (`OIDC_CLI_CLIENT_ID`, public OAuth client of the CLI) and `gitfacet_cli_client_secret` (`OIDC_CLI_CLIENT_SECRET`, only for a "desktop application" client whose secret is not confidential). The CLI client MUST be in `OIDC_AUDIENCES`, since the token it obtains carries `aud` = its identifier. With `dev`, this address MUST answer HTTP 404.

#### Scenario: discovery in oidc
- **GIVEN** `OIDC_ISSUER=https://clerk.acme.test`, `OIDC_CLI_CLIENT_ID=gfct-cli`, `PUBLIC_URL=https://git.acme.test`
- **WHEN** the CLI calls `GET https://git.acme.test/.well-known/oauth-protected-resource`
- **THEN** the answer contains `resource` = `https://git.acme.test`, `authorization_servers` = `["https://clerk.acme.test"]` and `gitfacet_cli_client_id` = `gfct-cli`

#### Scenario: no discovery in dev
- **GIVEN** `IDENTITY_PROVIDER=dev`
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the answer is HTTP 404

### Requirement: Non-revocable token
An accepted token SHALL stay accepted until its expiry (at most `OIDC_MAX_LIFETIME_SECS`, one hour by default), even if the person leaves the organization in the meantime, since the gateway keeps no state. Permissions, on the other hand, are recomputed on each Git operation. Removing the identity from the required directory therefore revokes access at the next operation. Revoking a database client secret deletes its database row, and each token exchange queries the current database store, so new service-account exchanges fail. A JWT already accepted by the gateway remains valid until its one-hour expiry unless its directory entry is removed. Renewal is done by the CLI (`cli` capability), and autonomous agents renew through `gfct` or their Git credential helper.

#### Scenario: departure during the token's validity
- **GIVEN** julien's account is suspended at the issuer at 10:00, while his token expires at 10:40
- **WHEN** julien runs `git pull` at 10:20, then at 10:42
- **THEN** the first operation is accepted with his current permissions; the second receives HTTP 401 and the CLI can no longer renew the token
