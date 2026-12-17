# Design

## Scope and trust boundaries

Managed GitHub storage is a control-plane capability of `web/`, with the SaaS gateway remaining the
only Git Smart HTTP path. The product/CI organization (`gitfacet`) and its customer-facing GitHub
OAuth and optional BYO App credentials are independent of the storage organization (`gitfacet-repos`)
and the `gitfacet-storage` App. The storage App is installed only in storage organizations and has
`Administration: Read & write`, `Contents: Read & write`, and `Metadata: Read-only`. It has no
installation, OAuth, or repository access in customer organizations or in `gitfacet/gitfacet`.

Storage repository names are internal identifiers. On the first insert into `workspace_repos`,
the service generates a lowercase Crockford ULID with the form
`r-<26-char-lowercase-crockford-ulid>` and validates `^r-[0-9a-hjkmnp-tv-z]{26}$`. The name is
not derived from a workspace, tenant, or repository slug. GitHub creation sends `private: true` and
`auto_init: false`, and no name or tenant metadata is put in commit #1. The storage name, storage
organization, installation ID, repository ID, and installation token are excluded from browser
responses, web pages, commit URLs, and MCP output. Logs and errors use a stable public repository
identifier or a redacted correlation ID.

The public repository identity is `<workspace_slug>/<repo_slug>`, with `repo_slug = "workspace"`
when omitted. The clone URL is
`https://git.gitfacet.com/<workspace_slug>/<repo_slug>.git`. The web reader serves
`/<workspace>/<repo>` and `/<workspace>/<repo>/read/...`. A request to
`/<workspace>/<repo>/info/refs` receives a 308 redirect to the canonical route. Public route
resolution must never reveal whether a different upstream repository exists.

## Railway prerequisites and configuration

Production setup creates the `gitfacet-repos` organization, creates the `gitfacet-storage` App,
loads its private key into the Railway `web` service, installs it only in each selected storage
organization, and verifies that the App cannot read customer organizations or `gitfacet/gitfacet`.
The web service receives these exact variables:

| Variable | Purpose |
|---|---|
| `GITHUB_STORAGE_APP_ID` | Storage App numeric ID |
| `GITHUB_STORAGE_APP_PRIVATE_KEY` | Storage App PEM, single-line PEM with `\\n`, or base64 PEM |
| `GITHUB_STORAGE_ORG` | Day 1 storage organization, normally `gitfacet-repos` |
| `GITHUB_STORAGE_INSTALLATION_ID` | Day 1 installation ID for that organization |
| `GITHUB_STORAGE_POOL` | Optional Day N JSON pool, described below |
| `GITHUB_STORAGE_MODE` | `github`, `mock`, or `disabled`, production refuses `mock` |
| `GITHUB_STORAGE_MUTATION_CONCURRENCY` | Queue concurrency override |
| `GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS` | Queue spacing override |
| `GITHUB_STORAGE_MAX_RETRIES` | Bounded mutation retry count |

`github` is the production mode. `disabled` is an explicit mode for deployments that do not offer
managed storage. `mock` is available for local and test environments and MUST fail startup when the
environment is production. Missing credentials in `github` mode fail startup without printing a
secret. Storage credentials are held in memory only where possible and are never returned or logged.

Day 1 chooses the single configured organization and installation. Day N enables a JSON array in
`GITHUB_STORAGE_POOL`, for example:

```json
[
  {"org":"gitfacet-repos-eu","installationId":"123","weight":2,"acceptNew":true,"maxRepos":10000},
  {"org":"gitfacet-repos-us","installationId":"456","weight":1,"acceptNew":true,"maxRepos":10000}
]
```

Each entry has `org`, `installationId`, `weight`, `acceptNew`, and `maxRepos`. Selection is weighted
among entries that accept new repositories and have capacity. Existing rows retain their selected
organization and installation. The pool is configuration-only, so enabling it requires no database
migration.

## Database migration `0007_managed_github_storage.sql`

The additive migration extends `workspace_repos` with:

```sql
storage_provider text not null default 'byo_github',
repo_slug text,
storage_org text,
storage_installation_id bigint,
storage_repo_name text,
storage_repo_id bigint,
provisioning_state text not null default 'ready',
provisioning_error text
```

The implementation MUST add checks and indexes appropriate to the existing schema. In particular,
`storage_provider` is constrained to `managed_github` or `byo_github`;
`provisioning_state` includes `provisioning`, `ready`, and `failed`; managed rows require
a non-null `repo_slug` (defaulting to `'workspace'` on insert) and the opaque `storage_repo_name`
while `byo_github` rows leave `repo_slug` and storage columns `NULL`;
and `repo_slug` is unique per workspace among managed rows (`UNIQUE (workspace_id, repo_slug) WHERE storage_provider = 'managed_github'`). The migration preserves existing
customer rows and makes no assumption that a storage organization is globally unique. Errors are
short, sanitized operator-facing summaries and never contain tokens, private keys, or upstream
response bodies. `storage_repo_id` is retained for API lookup and reconciliation, while
`storage_repo_name` remains internal and is never serialized to a client.

Workspace creation inserts a managed row with an opaque name and a selected storage pool entry in
`provisioning`. A worker or request-triggered reconciler transitions it to `ready` after successful
creation and the atomic initial commit, or to `failed` with a redacted error. Retries are safe and
must not generate a second public repository identity.

## GitHub client and token scope

The web client signs a short-lived GitHub App JWT with `GITHUB_STORAGE_APP_PRIVATE_KEY`, then calls
`POST /app/installations/{installation_id}/access_tokens`. Every gateway write or web read token
contains exactly one repository in `repositories` and only these permissions:

```json
{
  "repositories": ["r-01ar3a4..."],
  "permissions": {"contents": "write", "metadata": "read"}
}
```

Read operations use `contents: read` instead of `write`. The repository-creation token is minted
with `administration: write` and `metadata: read`, is uncached, is used only for the create call,
and is destroyed after the call. It is never sent to the gateway and never used for a Git Data
commit. After creation, all reads, writes, and commits use repository-scoped tokens.

The app must reject any request whose selected storage organization or installation does not match
the row. A token response, structured log, exception, trace attribute, and metric label must not
contain the token value. The public `repo` in I4 remains the requested `<workspace_slug>/<repo_slug>`.
For `storage_provider = managed_github`, I4 additionally returns
`upstream_repo = <storage_org>/<storage_repo_name>` to the trusted gateway only. It must not be
forwarded to Git clients, browser JSON, web pages, commit URLs, or MCP.

## Token caches and GitHub rate limits

GitHub's installation REST quota is approximately 5,000–12,500 requests/hour. `web/` maintains a
bounded LRU keyed by `(storage_installation_id, storage_repo_name, access_kind)` with at most 2,000
entries. Each entry expires at the earlier of 45 minutes and the upstream expiry minus five minutes.
A singleflight map coalesces concurrent mint requests for the same key. A failed mint does not
populate the cache. `server/modules/tenant-saas` keeps its existing 45-minute token cache and
coordinates refresh with the I4 expiry and web's five-minute safety margin. A gateway upstream
401/403 invalidates its workspace token and asks I4 for a fresh token. It returns 502 to Git clients
for an upstream refusal, preserving the existing credential behavior.

Secondary anti-abuse limits are approximately 100 concurrent requests, 80 mutative requests per minute, and 500 content-creating requests per hour. They are handled by one `InstallationMutationQueue` per installation. The queue has
bounded depth, default concurrency 1, and default minimum spacing 1,000 ms. The settings are
bounded by the Railway variables above. It classifies responses as follows:

- A rate-limit `403` has `Retry-After`, `x-ratelimit-remaining: 0`, or a documented rate-limit
  message. It is retryable and remains distinct from a permanent or suspended `403`.
- `429` is retryable and is tracked separately from `403`.
- A permanent, suspended, permission, validation, or authentication `403` fails without retrying.

Retryable work honors `Retry-After` first, then `x-ratelimit-reset`, and otherwise uses exponential
backoff with jitter. Wait time is capped by a bounded `maxRetryWaitMs` derived from
`GITHUB_STORAGE_MAX_RETRIES` and queue policy. When the cap is reached, the caller receives `503`
with a suitable `Retry-After`, and the queue remains bounded. Queue depth and retry counters are
safe metrics without repository names or token values.

Provisioning minimizes calls. It creates the private repository, reads its ID/default branch as
needed, and writes `.org/identities.yaml` plus `.permissions` in one Git Data API commit. A create
`422` that means repository already exists is recovered by locating the exact opaque name in the
selected organization and verifying it is private and owned by the storage installation. Any other
`422` fails provisioning. The state machine is idempotent: `provisioning` can retry, `ready` is
stable, and `failed` can be retried with a new attempt without changing the opaque name.

## FacetEngine and Smart HTTP coordination

The gateway's `FacetEngine` owns the persistent local `main.git` for each served repository. It
uses the I4 `upstream_repo` only to configure the upstream fetch/push target and performs incremental
`git fetch`. It never reconstructs an upstream from a public slug. Each repository has a
`fetch_lock` and a `push_lock` with singleflight behavior. Concurrent clones and pulls wait on one
fetch and then read the local repository, so N requests result in zero or one upstream GitHub call.
Pushes coalesce the upstream synchronization step and serialize branch movement as required by the
existing gateway policy. `web/` never polls GitHub upstream for clone, pull, or push status.

## I4 contract and managed resolution

The signed request body remains `{"user_id","repo","refresh"}`. The trusted response for a
managed repository is:

```json
{
  "workspace_id": "00000000-0000-0000-0000-000000000001",
  "workspace_slug": "acme",
  "repo": "acme/workspace",
  "upstream_repo": "gitfacet-repos/r-01ar3a4...",
  "branch": "main",
  "token": "<repo-scoped token>",
  "expires_at": "2026-12-16T12:00:00Z"
}
```

`repo` must equal the request after the existing two-segment lowercase normalization. `upstream_repo`
is optional and appears only for managed rows. The gateway rejects a response with a mismatched
public repository, invalid branch, expired token, or an upstream repository that does not match the
selected row. Unknown, disabled, cross-tenant, or suspended repositories retain identical 404
behavior. The gateway's membership cache is checked before the token cache, and neither cache is
written to disk.

## Security and no-leak invariants

- Every installation token is limited to one storage repository and one access kind.
- Creation tokens never enter gateway, commit, or Git Smart HTTP code.
- Storage names, organization names, installation IDs, repository IDs, tokens, and upstream URLs
  never appear in browser APIs, HTML, Git URLs, commit messages, Git client errors, or MCP output.
- Public route status and body remain indistinguishable for unknown, disabled, cross-tenant, and
  suspended repositories.
- Storage App credentials are distinct from `GITHUB_OAUTH_*` and `GITHUB_APP_*` and are never used
  to prove a customer's GitHub identity.
- Customer BYO GitHub remains least privilege and never receives `administration: write`.
- A provisioning failure cannot expose a partially initialized repository through a public route.
  The row remains unavailable until the atomic first commit succeeds.

## Onboarding cutover

Creating a workspace starts managed provisioning automatically. The onboarding state machine has
exactly three steps:

1. `Workspace` collects the workspace name and creates the workspace and managed row.
2. `Team` invites or adds members through Better Auth. No GitHub connection is required.
3. `Done` displays the stable clone URL and a “Start from an existing repository” section with these instructions:
   `git remote set-url origin https://git.gitfacet.com/<workspace_slug>/<repo_slug>.git`, then pull
   and push as appropriate.

While provisioning is pending, `Done` shows a retryable state without displaying storage details.
A failed state offers a retry that preserves the same public slug and opaque repository identity.
Optional BYO GitHub is moved to Workspace Settings as a Phase 2 backup origin. It remains separate
from managed storage, uses the existing customer OAuth/App credentials, and cannot alter the
storage App's installation or permissions. The onboarding-memory-bootstrap capability continues to
cover explicit bootstrap for customer-owned repositories, but it no longer gates managed workspace
creation.
