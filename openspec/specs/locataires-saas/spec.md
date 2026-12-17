# locataires-saas — specification

## Purpose
Define multi-organization SaaS repository resolution, caching and workspace isolation.

The SaaS gateway serves service accounts through Git and `gfct`. The MCP connector is not a
service-account transport in V1 and does not mint machine tokens. Removing a service-account
directory entry revokes access on the next gateway request. Revoking or deleting its database
client secret deletes its database row. Each token exchange queries the current database store,
so future exchanges fail, while an already accepted one-hour JWT remains valid until expiry
unless the directory entry is removed.

## Requirements

### Requirement: Resolution by the control plane
For each identified request, the SaaS gateway MUST normalize the repository (two segments, lowercase) and check that the person's subject matches `^user_[A-Za-z0-9]+$`; otherwise it SHALL answer as for an unknown repository, without any network call. It SHALL then call `POST {GITFACET_CONTROL_URL}/api/internal/repo-token` with `Authorization: Bearer <INTERNAL_API_SECRET>`, `X-Gitfacet-Timestamp`, `X-Gitfacet-Nonce`, and `X-Gitfacet-Signature`. The signature is an HMAC-SHA256 over `METHOD\npath_and_query\ntimestamp\nnonce\nsha256(body)` and the timestamp MUST be within +/- 60 seconds. Single-use replay rejection is enforced per web process instance in a bounded in-memory window (multi-replica deployments require a shared replay store). The body is `{"user_id", "repo", "refresh"}`, unless its caches answer (next requirement). The answers from `web` MUST be handled as follows:

| Answer from `web` | Result |
|---|---|
| 200 (`workspace_id`, `repo` identical to the request, valid `branch`, `token`, `expires_at`) | repository served with this token |
| 403 | unknown repository (404) and negative cache entry |
| 400 | unknown repository (404) and `error` line in the log |
| 401 | unavailable (503) and `ALERT` (shared secret mismatch, invalid/missing request signature, clock skew, or replay) |
| 503, timeout exceeded, network error, unreadable answer | unavailable (503) |

`GITFACET_CONTROL_URL` MUST be an https origin, except for a `.railway.internal` host, a local host or `GITFACET_CONTROL_ALLOW_HTTP=1`. `INTERNAL_API_SECRET` MUST be at least 32 characters long, otherwise the gateway refuses to start. `INTERNAL_API_SIGNING_REQUIRED` defaults to `1`. During a zero-downtime gateway rollout it MAY be set to `0` on web, then restored to `1` after all gateways sign requests.

#### Scenario: each person reads their organization's repository (M01)
- **GIVEN** alice is a member of organization A, bob of organization B
- **WHEN** alice clones repository A and bob repository B
- **THEN** both clones succeed with the content of their repository, and nothing from the other repository

#### Scenario: control plane stopped (M12)
- **GIVEN** the control plane no longer answers
- **WHEN** `/ready` is called, then alice requests a repository absent from the caches
- **THEN** `/ready` answers 503, and the request receives 503, neither 401 nor 404

### Requirement: In-memory caches
The SaaS gateway MUST keep two caches in memory only: memberships, per `(subject, repository)`, 10,000 entries at most, for `GITFACET_MEMBERSHIP_TTL_SECS` (default 60, from 1 to 300) if positive and 10 s at most if negative; upstream tokens, per `(workspace, repository)`, 2,000 entries at most, for the shorter of `GITFACET_TOKEN_TTL_SECS` (default 2700, 45 min at most) and `expires_at` minus 5 min. The token cache MUST NOT be consulted without a fresh positive membership. Two simultaneous requests for the same key SHALL share a single network call. Tokens MUST NOT be written to disk or to the log, and the type that carries it has no textual representation.

#### Scenario: removal of a member (M10)
- **GIVEN** `GITFACET_MEMBERSHIP_TTL_SECS=2` and alice reads repository A
- **WHEN** alice is removed from organization A in the control plane
- **THEN** alice receives 404 on repository A within 3 s at most

#### Scenario: no token in the log
- **WHEN** the multi-tenant suite has played all its scenarios
- **THEN** the gateway log contains neither `ghs_` nor `Bearer ` followed by a token

### Requirement: Upstream token renewed after a refusal
When the upstream reports an access refusal (401 or 403), the gateway MUST answer 502 (never 401, which would make `git` erase the person's token), remove the workspace token from its cache and request the next one with `"refresh": true`.

#### Scenario: upstream credentials changed (M11)
- **GIVEN** the upstream credentials of repository A have changed and the gateway still has the old token in cache
- **WHEN** alice runs two operations on A, the control plane providing the new token on a renewal request
- **THEN** the first one receives 502, the control plane then receives a request with `"refresh": true`, and the second one succeeds

### Requirement: Isolation between organizations
A repository that is unknown, belongs to another organization, is disabled or whose installation is suspended MUST receive 404 with the body `git-acl: repository not found or access denied`, with identical code, headers and body in all these cases. Without credentials, the answer MUST be 401, identical whatever the requested repository, and the control plane MUST NOT be called. Each upstream repository MUST only be read with the token of its own workspace, and no view SHALL serve an object of another repository.

#### Scenario: repository of another organization (M02)
- **WHEN** alice requests repository B, then a repository that does not exist
- **THEN** both answers are 404, with identical code, headers and body

#### Scenario: without credentials (M03)
- **WHEN** repository A, then a non-existent repository, are requested without credentials
- **THEN** both answers are identical 401s, and the control plane has received no call

#### Scenario: commit of another repository (M05)
- **WHEN** bob requests on repository B the head commit of repository A
- **THEN** the request is refused and no object of A is served

#### Scenario: credentials seen by the upstream (M06)
- **WHEN** alice has cloned A and bob has cloned B
- **THEN** the upstream log shows that each repository was only read with its own credentials

### Requirement: Multi-organization configuration
The `gitfacet-saas` binary MUST refuse to start if `OIDC_ORG_ID` has a value (membership is checked by the control plane, repository by repository), and if `IDENTITY_PROVIDER=dev` while the image was built without the `identity-dev` feature (message `module not included in this image: identity-dev`). A missing mandatory variable MUST stop the startup with a message that names it, without displaying any secret.

#### Scenario: production image run in dev mode
- **WHEN** `docker run --rm -e IDENTITY_PROVIDER=dev gitfacet-saas:test` is run
- **THEN** the container stops with a non-zero code and the output contains `module not included in this image: identity-dev`

### Requirement: managed repository resolution includes a private upstream mapping

The existing I4 request and authentication rules remain in force. For a managed repository,
`POST /api/internal/repo-token` MUST return `repo` exactly equal to the requested normalized
`<workspace_slug>/<repo_slug>` and MAY return `upstream_repo` as
`<storage_org>/<storage_repo_name>`. `upstream_repo` MUST be returned only to the authenticated
SaaS gateway, MUST be validated against the workspace row, and MUST be used for upstream fetch and
push operations. It MUST NOT be exposed by Git Smart HTTP, browser APIs, web pages, commit URLs, or
MCP output. For customer-owned repositories, the field MUST be omitted.

#### Scenario: managed response preserves the public repository

- **GIVEN** a signed request for `acme/workspace`
- **WHEN** the control plane resolves a ready managed row
- **THEN** its response contains `repo: acme/workspace`
- **AND** the trusted gateway receives the private `upstream_repo` mapping

#### Scenario: invalid upstream mapping fails closed

- **GIVEN** I4 returns an upstream organization or opaque name that does not match the row
- **WHEN** `tenant-saas` validates the response
- **THEN** it rejects the response as unavailable
- **AND** it does not fetch or push any upstream repository

### Requirement: managed public-name routes resolve to the workspace repository

The gateway MUST normalize and authorize the public two-segment `<workspace_slug>/<repo_slug>`
name using the existing membership and isolation rules. It MUST route managed upstream operations
through `upstream_repo`, while keeping token caches keyed by the workspace and public repository.
The existing 45-minute token cache, five-minute expiry safety margin, membership-before-token rule,
401/403 refresh behavior, and identical 404 isolation responses remain unchanged.

#### Scenario: public route does not reveal storage identity

- **GIVEN** a ready managed repository with an opaque storage name
- **WHEN** a member fetches the public repository
- **THEN** the gateway fetches the mapped upstream repository
- **AND** Git responses contain only the public repository contract

### Requirement: FacetEngine cache purge
The SaaS gateway MUST expose an authenticated `POST /internal/cache-purge` endpoint for the web
control plane. Authentication uses HMAC-SHA256 over the method, path, timestamp, nonce and body
digest. Timestamps MUST be checked with overflow-safe arithmetic and nonces MUST be single-use
within the 60-second window. Tenant and repository identifiers MUST use the validated Git path
grammar and reject traversal or symlink components.

A repository purge MUST remove `main.git` and `facets.git` atomically with respect to repository
creation and active readers. A busy disk purge is retryable, while all in-memory state is evicted
immediately, including FacetEngine indexes, policy and ACL snapshots, gateway heads and views, and
SaaS memberships and upstream tokens. Tenant uninstall purges every repository in the workspace.
Missing paths are idempotent. Webhook and detach handlers MUST use bounded concurrent purges and log
structured warnings without secrets when purge configuration is unavailable.

#### Scenario: a busy reader still loses cached authorization
- **WHEN** a signed repository purge arrives while a reader is active
- **THEN** the gateway returns a retryable busy status, removes all matching RAM entries, and does
  not delete the repository until a later purge runs without active readers

#### Scenario: managed and BYO paths are independent
- **WHEN** a workspace purges one managed slug or one BYO `owner/repository`
- **THEN** only the matching `(workspace_id, repo)` membership and token state is evicted
