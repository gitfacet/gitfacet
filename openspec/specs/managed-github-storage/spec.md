# managed-github-storage — canonical specification

> Canonical specification added on December 16, 2026 from `openspec/changes/managed-github-storage/`.

## Purpose

Define isolated GitHub-backed storage for managed GitFacet workspaces, including repository
identity, provisioning, token scope, rate-limit handling, gateway coordination, and onboarding.

## Requirements

### Requirement: isolated storage organization and app

Managed repositories MUST be created only in a dedicated storage organization such as
`gitfacet-repos`, isolated from the `gitfacet` product and CI organization. The `gitfacet-storage`
GitHub App MUST be installed only on storage organization(s) and MUST have exactly
`Administration: Read & write`, `Contents: Read & write`, and `Metadata: Read-only` for this
capability. It MUST have zero access to customer organizations and `gitfacet/gitfacet`. Storage
credentials MUST remain separate from `GITHUB_OAUTH_*` and customer BYO `GITHUB_APP_*` credentials.

#### Scenario: storage app cannot cross the trust boundary

- **GIVEN** the Storage App is installed in `gitfacet-repos` and a customer GitHub App is installed in a customer organization
- **WHEN** managed provisioning creates or reads a repository
- **THEN** the request uses only the Storage App installation
- **AND** no token or API call can address the customer organization or `gitfacet/gitfacet`

### Requirement: opaque private repository identity

A managed row MUST receive a storage repository name on its first database insert. The name MUST
match `^r-[0-9a-hjkmnp-tv-z]{26}$`, use lowercase Crockford ULID characters, and be independent of
workspace, tenant, and repository slugs. GitHub creation MUST set `private: true` and
`auto_init: false`. Tenant or workspace names MUST NOT occur in the GitHub name or commit #1.
Storage names MUST NOT be exposed in browser APIs, web pages, commit URLs, or MCP output.

#### Scenario: first insert creates an opaque name

- **GIVEN** a workspace has no managed repository row
- **WHEN** the row is inserted
- **THEN** it stores one generated name matching the opaque-name expression
- **AND** a retry reuses that name instead of creating a second identity

#### Scenario: private repository has no tenant metadata

- **WHEN** provisioning creates the storage repository and its first commit
- **THEN** GitHub receives `private: true` and `auto_init: false`
- **AND** the repository name and commit #1 contain no workspace or tenant name

### Requirement: stable public repository contract

During onboarding, the user MAY choose both a public organization handle `<workspace_slug>` and an
initial repository name `<repo_slug>`, with `repo_slug` defaulting to `workspace`. The handle MUST
be validated against the gateway URL grammar without a forced random suffix, and both values MUST
be unique or valid within their respective namespaces. The underlying storage repository remains
generated and opaque as `r-<ULID>` inside `gitfacet-repos`.

The public repository identity MUST be `<workspace_slug>/<repo_slug>`. The clone URL MUST be
`https://git.gitfacet.com/<workspace_slug>/<repo_slug>.git`. Web reads MUST use
`/<workspace>/<repo>` and `/<workspace>/<repo>/read/...`. `/<workspace>/<repo>/info/refs` MUST return
HTTP 308 to the canonical route. Public responses MUST never include the upstream storage name.

#### Scenario: managed clone uses the public name

- **GIVEN** a ready managed repository for workspace `acme` with the default slug
- **WHEN** a client clones `https://git.gitfacet.com/acme/workspace.git`
- **THEN** the gateway resolves `acme/workspace`
- **AND** upstream synchronization uses the internal storage repository without exposing it

### Requirement: repository-scoped token minting

Every gateway write and web read token MUST be minted with
`POST /app/installations/{installation_id}/access_tokens`, one storage repository in
`repositories`, and `metadata: read` plus either `contents: read` or `contents: write`. A repository
creation token MAY use `administration: write` and `metadata: read`, but MUST be uncached, MUST NOT
be sent to the gateway, and MUST NOT be used for commits.

#### Scenario: token cannot read a second repository

- **GIVEN** a gateway token was minted for storage repository `r-abc`
- **WHEN** code attempts to use it for `r-def`
- **THEN** the request is rejected before GitHub access
- **AND** no cross-tenant object is served

#### Scenario: creation token is isolated

- **WHEN** a new managed repository is provisioned
- **THEN** the administration token is used only for repository creation
- **AND** the first commit uses a repository-scoped contents token

### Requirement: idempotent provisioning and first commit

Managed provisioning MUST persist `provisioning`, `ready`, or `failed`. It MUST create a private
repository with an opaque name and commit `.org/identities.yaml` and `.permissions` atomically
through Git Data API before entering `ready`. A create `422` meaning repository already exists MUST
recover by locating and verifying the exact opaque repository. Other validation or permission errors
MUST enter `failed` without exposing upstream response bodies.

#### Scenario: provisioning reaches ready

- **GIVEN** a managed row in `provisioning`
- **WHEN** repository creation and the atomic first commit succeed
- **THEN** the row becomes `ready`
- **AND** the public clone route becomes available

#### Scenario: concurrent provisioning is safe

- **GIVEN** two workers provision the same row
- **WHEN** one receives repository-already-exists while the other is committing
- **THEN** the workers reconcile the same opaque repository
- **AND** only one valid initial state is published

### Requirement: bounded token cache and singleflight

`web/` MUST maintain a bounded LRU of repo-scoped tokens with at most 2,000 entries, a maximum
45-minute TTL, and a five-minute safety margin before `expires_at`. Concurrent requests for the same
installation, repository, and access kind MUST share one mint call. `tenant-saas` MUST coordinate its
45-minute token cache with this policy.

#### Scenario: concurrent reads share a token call

- **GIVEN** 50 requests need the same repo-scoped read token and no valid cache entry exists
- **WHEN** they arrive concurrently
- **THEN** one access-token request is sent to GitHub
- **AND** all requests use the resulting token or receive the same bounded failure

#### Scenario: expiry safety margin

- **GIVEN** a token expires in four minutes
- **WHEN** a request consults the cache
- **THEN** the entry is treated as expired and renewed

### Requirement: installation mutation queue and retry classification

Secondary GitHub anti-abuse limits are approximately 100 concurrent requests, 80 mutative requests per minute, and 500 content-creating requests per hour. Each storage installation MUST have a bounded `InstallationMutationQueue` with default concurrency
1 and default spacing 1,000 ms. It MUST classify rate-limit `403` separately from permanent or
suspended `403`, and classify `429` separately. Retryable responses MUST honor `Retry-After` or
`x-ratelimit-reset`, then exponential backoff with jitter, up to bounded `maxRetryWaitMs`. When the
bound is reached, the operation MUST fail with `503` and `Retry-After`.

#### Scenario: secondary limit is retried

- **GIVEN** GitHub returns `403`, `x-ratelimit-remaining: 0`, and `Retry-After: 2`
- **WHEN** a queued mutation is processed
- **THEN** the queue waits according to the header and bounded retry policy
- **AND** it does not classify the response as a permanent suspension

#### Scenario: permanent forbidden fails fast

- **GIVEN** GitHub returns a permission or suspended `403` without rate-limit indicators
- **WHEN** a mutation is processed
- **THEN** it fails without retrying as a rate-limit event
- **AND** no storage secret or upstream response body is returned

### Requirement: coordinated Git synchronization

The gateway MUST use `FacetEngine`'s persistent local `main.git` and incremental fetch. Each
repository MUST coalesce concurrent work with `fetch_lock` and `push_lock`. `web/` MUST NOT poll
GitHub upstream directly for clone, pull, or push status.

#### Scenario: concurrent clones coalesce upstream fetches

- **GIVEN** N clients clone the same stale managed repository concurrently
- **WHEN** the gateway serves the requests
- **THEN** zero or one upstream GitHub fetch is performed
- **AND** all clients read from the coordinated local repository

### Requirement: multi-organization pool

The database MUST store `storage_provider`, `repo_slug`, `storage_org`,
`storage_installation_id`, `storage_repo_name`, `storage_repo_id`, `provisioning_state`, and
`provisioning_error`. Day 1 MUST support `GITHUB_STORAGE_ORG` and
`GITHUB_STORAGE_INSTALLATION_ID`. A later `GITHUB_STORAGE_POOL` JSON array MUST support `weight`,
`acceptNew`, and `maxRepos` without a database migration. Existing rows MUST remain pinned to their
selected organization and installation.

#### Scenario: pool selects only eligible organizations

- **GIVEN** one pool entry has `acceptNew: false` and another has capacity
- **WHEN** a new workspace is created
- **THEN** selection ignores the first entry and chooses an eligible entry by weight
- **AND** the selected organization and installation are persisted on the row

### Requirement: I4 private upstream mapping

`POST /api/internal/repo-token` MUST preserve `repo` as the requested public
`<workspace_slug>/<repo_slug>`. For `managed_github`, it MUST return optional
`upstream_repo` as `<storage_org>/<storage_repo_name>` to the trusted gateway. The gateway MUST use
that field for upstream fetches and pushes. The field MUST NOT be returned to browsers, Git clients,
web pages, commit URLs, or MCP outputs.

#### Scenario: managed I4 response maps upstream

- **GIVEN** a signed I4 request for `acme/workspace`
- **WHEN** the repository is ready and managed
- **THEN** the response contains `repo: acme/workspace` and an internal `upstream_repo`
- **AND** `tenant-saas` routes upstream operations through that mapping

#### Scenario: customer repository keeps the old contract

- **GIVEN** a customer-owned repository
- **WHEN** I4 returns its token
- **THEN** `repo` and all existing fields remain unchanged
- **AND** `upstream_repo` is omitted

### Requirement: no-leak and isolation behavior

Unknown, disabled, cross-tenant, and suspended repositories MUST have identical public 404
responses. Storage identifiers, installation IDs, tokens, and upstream URLs MUST NOT occur in logs,
errors, browser payloads, Git output, or MCP output. The Storage App and customer OAuth/App tokens
MUST NOT be interchangeable.

#### Scenario: cross-tenant request is indistinguishable

- **WHEN** a user requests another tenant's managed slug and then an unknown slug
- **THEN** both requests return the same 404 status, headers, and body
- **AND** the response does not reveal the storage repository name

### Requirement: simplified managed onboarding

Workspace creation MUST let the user choose the public organization handle and initial repository
name while starting private managed-repository provisioning automatically. Onboarding MUST
have exactly `Workspace`, `Team`, and `Done` steps. `Done` MUST show the stable clone URL and only the commands to clone it
(`gfct auth login --url` followed by `git clone`). Optional customer BYO
GitHub MUST be moved to Workspace Settings as an outbound backup destination and MUST NOT be required for
managed onboarding.

#### Scenario: managed workspace completes onboarding

- **GIVEN** a new workspace and successful provisioning
- **WHEN** the owner completes `Workspace` and `Team`
- **THEN** `Done` shows the public clone URL and the commands to clone it, and nothing else to copy
- **AND** it does not show the storage organization or opaque storage name

#### Scenario: provisioning is pending

- **GIVEN** provisioning has not completed
- **WHEN** the owner reaches `Done`
- **THEN** the UI shows a retryable pending state
- **AND** it does not disclose upstream details or treat the state as a cross-tenant 404

### Requirement: explicit one-way backups of migrated repositories

GitFacet Storage MUST remain the only served origin of a migrated repository. An operator MAY
enable asynchronous export of the complete Git history reachable from `main` to its original
private repository. Migration or linking an installation alone MUST NOT enable export.

#### Scenario: a restricted commit reaches the backup

- **GIVEN** a ready managed repository and an approved private destination on the same workspace's backup-only installation
- **WHEN** a write to managed `main` changes a restricted file or an access policy
- **THEN** a copy starts right after the write, without delaying it, and pushes the full commit and its ancestors without applying facet filters
- **AND** the destination has the same commit ID, including `.org/` and `.permissions`
- **AND** the managed write succeeds independently of backup availability

#### Scenario: a copy fails or main changes during one

- **WHEN** a copy fails, or a restart interrupts it
- **THEN** it is tried again until it succeeds
- **AND** a change of `main` during a copy starts another one after it
- **AND** nothing runs once the copy is up to date, until `main` changes again

#### Scenario: an admin sets up a backup

- **WHEN** a workspace admin binds a managed repository to a new, empty private repository
- **THEN** the first copy of `main` starts right away, without waiting for a commit
- **AND** Settings follows it until it succeeds or fails

#### Scenario: a backup changes independently

- **WHEN** the external repository receives a push or its installation gains access to more repositories
- **THEN** GitFacet MUST NOT fetch any external commits or create serving repositories from that installation
- **AND** a divergent destination or a ref changed during transfer MUST NOT be overwritten
- **AND** admins can see the last successful copy, inspect failures and request another copy in Settings

#### Scenario: an external connection becomes unsafe or is removed

- **WHEN** the destination becomes public, changes identity or owner, or its installation loses access
- **THEN** the worker MUST stop exporting to it and expose a paused or failed status
- **AND** detaching that installation MUST remove its backup bindings without deleting managed data or external copies
