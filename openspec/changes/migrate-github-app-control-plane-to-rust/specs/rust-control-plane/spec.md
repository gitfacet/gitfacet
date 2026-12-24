# rust-control-plane — specification delta

## Purpose

Define the Phase 2 GitHub App control-plane boundary in which the formally verified Rust
`server/` binary is the sole GitHub credential holder, installation-token minter and repository
data caller, while `web/` remains a Postgres/Better Auth metadata control plane.

## ADDED Requirements

### Requirement: Rust is the sole GitHub App data-plane owner

The Rust `server/` binary SHALL be the sole holder of `GITHUB_APP_PRIVATE_KEY` and
`GITHUB_STORAGE_APP_PRIVATE_KEY`, the sole creator of RS256 GitHub App JWTs, the sole minter of
installation tokens and the sole caller of `api.github.com` for repository data. `web/` MUST have
no such private keys, token-minting capability or outbound route to `api.github.com` after the
cutover.

#### Scenario: a web deployment is inspected after cutover

- **GIVEN** the staging or production Railway deployment has completed Step 8
- **WHEN** its secret inventory and egress policy are checked
- **THEN** web contains neither private-key variable, cannot reach `api.github.com`, and only the
  Rust gateway contains the GitHub App credentials

### Requirement: Signed repository writes name the authenticated caller

`POST /internal/repo/commit` and `POST /internal/repo/bootstrap` SHALL write the author and committer
of their commit from the authenticated caller, by the rule that applies to a push (`controle-push`
capability, "Author and committer set by the gateway"). A request that contains an `author` or
`committer` field MUST be refused before any read or write of the repository.

#### Scenario: a request names another author

- **GIVEN** a correctly signed commit request from alice
- **WHEN** it contains an `author` or `committer` field, whatever its value
- **THEN** the gateway answers 400 and the repository is unchanged

#### Scenario: a web commit names its author

- **WHEN** alice saves a file she can write
- **THEN** the upstream commit has alice's directory name and verified email as author and committer

### Requirement: An onboarding commit names only the entry it proves

An onboarding commit is written before the directory lists its author. It SHALL carry the name of the
only directory entry it adds, and MUST be refused unless that entry is bound to the authenticated
issuer and subject.

#### Scenario: a member joins

- **GIVEN** a directory that does not list jane
- **WHEN** her signed onboarding commit adds an entry bound to another subject
- **THEN** it is refused with the code `unauthorized`
- **WHEN** it adds only the entry `jane`, bound to her own issuer and subject
- **THEN** the commit is recorded under `jane` with her verified email

#### Scenario: a fixed-repository deployment starts without a person

- **GIVEN** a fixed-repository deployment, and a repository without any policy file
- **WHEN** a signed request without an authenticated subject creates a directory
- **THEN** it is accepted only if that directory is empty, and the commit is recorded under
  `gitfacet[bot]`, a name that no directory entry can hold

### Requirement: Signed repository writes are audited

Each signed write that reaches a verdict SHALL be recorded in one `gitfacet::audit` event, with the
operation `commit` or `onboarding`. A client that disconnects MUST NOT interrupt the write nor remove
its event.

#### Scenario: a web commit is recorded

- **WHEN** alice saves a file she can write
- **THEN** one audit event names alice, with the upstream heads before and after, and no path, message
  or e-mail field

#### Scenario: the client leaves

- **GIVEN** a signed commit that is being written
- **WHEN** the client closes the connection
- **THEN** the commit reaches the upstream branch and its audit event is emitted

### Requirement: Signed repository writes do not reveal hidden files

A signed commit SHALL be checked on the paths it requests, before any comparison with the upstream
tree. A path the caller cannot write MUST get the refusal of a push (`unauthorized`), identical
whether the file is missing, hidden, a symbolic link that is not shown to the caller, or already
holds the requested text.

#### Scenario: a hidden file is probed

- **GIVEN** `secret/flag.txt` exists and bob cannot read `secret/`
- **WHEN** bob requests its deletion, or a write with its exact content, alone or with a change he may
  make
- **THEN** he gets the refusal of a missing path in `secret/`, and nothing is written

### Requirement: Rust mints scoped and fresh installation tokens

`server/modules/upstream-github` SHALL create RS256 App JWTs and request installation tokens
scoped to exactly one numeric GitHub repository with the minimum required metadata and contents
permissions. Tokens SHALL be held in bounded in-memory cache entries, rejected within five
minutes of expiry, and tagged with the `purge_gen` generation from the M5a purge path. A cache hit
with an old generation MUST be discarded.

#### Scenario: token cache crosses a purge

- **GIVEN** a token was minted at generation `g` and a purge advances `purge_gen` to `g+1`
- **WHEN** a request asks for that installation and repository
- **THEN** Rust discards the old entry and mints or fetches a token tagged `g+1`

#### Scenario: token is near expiry

- **GIVEN** GitHub reports an installation token with five minutes or less remaining
- **WHEN** the resolver considers using it
- **THEN** it treats the entry as unavailable and obtains a fresh token instead

### Requirement: Web exposes metadata-only repository access

`web` SHALL expose HMAC-signed `POST /api/internal/repo-access` for the gateway. A successful
response MUST contain authorization metadata exactly as
`{ workspace_id, installation_id, github_repo_id, upstream_repo, default_branch }`. It MUST NOT
contain a GitHub token, JWT, token expiry, private key or GitHub API payload. The endpoint SHALL
retain timestamp, nonce, body-digest, replay, constant-time secret and no-store protections.

#### Scenario: authorized repository metadata

- **GIVEN** an authenticated subject is authorized in Postgres for `owner/repository`
- **WHEN** the gateway sends a valid HMAC request to `/api/internal/repo-access`
- **THEN** web returns the workspace, installation, numeric repository, upstream path and default
  branch, with no credential field

#### Scenario: unauthorized or unavailable repository

- **GIVEN** the repository is unknown, disabled, suspended, unauthorized or its dependency is
  unavailable
- **WHEN** the gateway calls the metadata endpoint
- **THEN** web returns the existing opaque denial or unavailable response and never calls GitHub
  or includes a token

### Requirement: The SaaS resolver mints locally

`ControlPlaneResolver` SHALL call `/api/internal/repo-access` instead of
`/api/internal/repo-token`. It SHALL validate the returned workspace, repository, branch and
numeric IDs, verify BYO installation binding, managed-storage shard binding, human or machine
credential rules, token expiry margin and current `purge_gen`, then mint the token through
`upstream-github`. It MUST reject any token supplied by web.

#### Scenario: valid human or machine access

- **GIVEN** a valid identity, an authorized metadata response and a current purge generation
- **WHEN** `ControlPlaneResolver` resolves a Git request
- **THEN** it mints a local single-repository token and returns an `UpstreamAccess` built from
  Rust memory only

#### Scenario: stale in-flight response

- **GIVEN** a purge advances the generation while metadata lookup or token minting is in flight
- **WHEN** the response completes
- **THEN** the resolver discards it and retries or fails under the newer generation without
  exposing the stale token

### Requirement: Railway cutover is ordered and reversible

`infra/envs/staging/main.tf` SHALL be cut over before `infra/envs/prod/main.tf`. Both SHALL
follow the eight steps of ADR-028: Rust minter, metadata endpoint, dual gateway provisioning,
resolver flip, managed storage and backup migration, installation lifecycle migration, old-route
drain and secret removal, then deletion and zero-call enforcement. The old web route MUST remain
available as a rollback fallback until zero traffic has been observed.

#### Scenario: staging precedes production

- **GIVEN** the Rust minter and metadata endpoint pass staging checks
- **WHEN** the deployment sequence proceeds
- **THEN** staging receives gateway `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY` first, production
  is changed only after staging health and zero-token-crossing checks pass, and the web fallback
  is retained until the resolver flip is healthy

#### Scenario: old route is drained

- **GIVEN** both environments use Rust-local minting
- **WHEN** the observation window records zero `/api/internal/repo-token` hits
- **THEN** the four App and storage-App credential names are removed from web, followed by deletion
  of the old route and web token modules

### Requirement: Managed storage and lifecycle operations are Rust-owned

Managed repository provisioning, bootstrap commits, backup workers, installation sync, detach and
webhook-driven invalidation SHALL execute through Rust internal endpoints or workers. Web MAY keep
thin Better Auth, HMAC verification and forwarding wrappers, but MUST perform no GitHub API call
and MUST forward no token.

#### Scenario: webhook invalidates an installation

- **GIVEN** web receives a bounded webhook with a valid GitHub HMAC
- **WHEN** it forwards the event to Rust
- **THEN** Rust performs the GitHub reads and cache invalidation, including the `purge_gen`
  advance, while web returns no token and stores no GitHub credential

### Requirement: SEC-29 and SEC-07 trust-boundary properties

After Step 8, the system SHALL make SEC-29 physically impossible at the credential and network
level because web lacks private keys, cannot mint installation tokens and cannot reach GitHub
repository APIs. The F7 gateway-to-web exchange SHALL carry authorization metadata only, so the
SEC-07 static/HMAC token-delivery risk over public web ingress is eliminated because no GitHub
token crosses F7. These properties MUST be enforced by deployment secret and egress policy in
addition to tests or lint.

#### Scenario: F7 is observed during an access request

- **GIVEN** the gateway resolves an authorized repository after the cutover
- **WHEN** traffic between gateway and web is inspected
- **THEN** it contains the HMAC metadata request and metadata response only, and no GitHub token,
  JWT or private key crosses the boundary
