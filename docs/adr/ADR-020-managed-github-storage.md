# ADR-020 — Managed GitHub storage and simplified SaaS onboarding

## Status

Accepted, December 16, 2026. Defines the managed GitHub storage boundary and replaces the
customer-owned repository as the default SaaS onboarding path. It extends the tenant resolution
contract described by the `locataires-saas` specification and complements ADR-018, ADR-019, and
the onboarding-memory-bootstrap decision.

## Context

GitFacet needs a private Git upstream for every managed workspace. Using the product repository or
the same GitHub organization for customer data would couple customer content to product CI and
would make an installation compromise span unrelated trust domains. Giving the customer-facing
GitHub App repository-administration rights would also make a customer organization an unnecessary
control-plane dependency.

The SaaS gateway currently receives a token for the requested public repository name. Managed
storage adds an opaque upstream repository, asynchronous provisioning, and many workspaces sharing
one or more GitHub App installations. GitHub's primary installation quota and secondary anti-abuse
limits therefore need explicit caches, queues, retry behavior, and Git coordination. The first-run
experience must expose the stable GitFacet URL while keeping the storage repository name and tenant
identity private.

## Decision

1. **Separate storage organization and app.** Managed repositories live in a dedicated GitHub
   organization named `gitfacet-repos`, isolated from the `gitfacet` product and CI organization.
   The dedicated Storage GitHub App is named `gitfacet-storage` and is installed only on storage
   organization(s). It has `Administration: Read & write`, `Contents: Read & write`, and
   `Metadata: Read-only`. It has zero access to customer organizations and to `gitfacet/gitfacet`.
   Customer GitHub OAuth (`GITHUB_OAUTH_*`) and an optional customer BYO GitHub App
   (`GITHUB_APP_*`) remain separate credentials and trust boundaries.

2. **Opaque private repository identity.** On the first database insert, a managed repository
   gets a lowercase Crockford ULID name `r-<26-char-lowercase-crockford-ulid>`, matching
   `^r-[0-9a-hjkmnp-tv-z]{26}$`. GitHub creation uses `private: true` and `auto_init: false`.
   Tenant, workspace, and repository slugs never appear in the GitHub repository name or commit #1.
   The storage name is never exposed in browser APIs, web pages, commit URLs, or MCP output.
   Customer-facing identity is `<workspace_slug>/<repo_slug>`, with default `repo_slug` equal to
   `workspace`. The clone URL is
   `https://git.gitfacet.com/<workspace_slug>/<repo_slug>.git`, web routes are
   `/<workspace>/<repo>` and `/<workspace>/<repo>/read/...`. `/<workspace>/<repo>/info/refs`
   returns a 308 redirect to the canonical route.

3. **Repo-scoped installation tokens.** Every gateway write or web read token is minted with
   `POST /app/installations/{installation_id}/access_tokens` and a body containing the one storage
   repository plus `contents: write` or `contents: read` and `metadata: read`. A repository-creation
   token has `administration: write` and `metadata: read`, is uncached, is never sent to the gateway,
   and is never used for commits. No token is valid for another tenant's repository.

4. **I4 upstream mapping.** `POST /api/internal/repo-token` keeps `repo` equal to the requested
   `<workspace_slug>/<repo_slug>` and, for a `managed_github` repository, returns optional
   `upstream_repo` as `<storage_org>/<storage_repo_name>`. `server/modules/tenant-saas` caches
   the token and uses `upstream_repo` for upstream fetch and push operations. Non-managed
   repositories preserve the existing contract and omit the field.

5. **Primary and secondary rate controls.** For the 5,000–12,500 requests/hour installation
   limit, `web/` uses a bounded LRU cache keyed by installation and storage repository. Entries
   have a 45-minute maximum TTL and a five-minute safety margin before token expiry, with at most
   2,000 entries. Singleflight coalesces concurrent token requests. `tenant-saas` coordinates its
   own 45-minute token cache with this policy.

   For secondary limits (about 100 concurrent requests, 80 mutative requests/minute, and 500
   content-creating requests/hour), each installation has an `InstallationMutationQueue` with
   bounded depth, default concurrency 1, and default spacing 1,000 ms. A rate-limit `403` is
   identified by `Retry-After`, `x-ratelimit-remaining: 0`, or a rate-limit message. It is kept
   separate from permanent or suspended `403`. `429` is classified separately. The queue honors
   `Retry-After` and `x-ratelimit-reset`, applies exponential backoff with jitter, and fails fast
   at bounded `maxRetryWaitMs` with `503` and `Retry-After`. Provisioning is idempotent and uses
   `provisioning -> ready | failed`. A `422` repository-already-exists response is recovered by
   reading and verifying the existing opaque repository. The minimum call set is used, and the
   first commit atomically writes `.org/identities.yaml` and `.permissions` through Git Data API.

6. **Git Smart HTTP coordination.** `FacetEngine` keeps a persistent local `main.git` and performs
   incremental `git fetch`. Per-repository `fetch_lock` and `push_lock` coalesce concurrent work,
   so N simultaneous clones or pulls produce zero or one upstream GitHub call. `web/` never polls
   upstream directly. It delegates repository synchronization to the gateway path.

7. **Pool from day one.** `workspace_repos` stores `storage_provider`, `repo_slug`, `storage_org`,
   `storage_installation_id`, `storage_repo_name`, `storage_repo_id`, `provisioning_state`, and
   `provisioning_error`. Day 1 selects the organization and installation from
   `GITHUB_STORAGE_ORG` and `GITHUB_STORAGE_INSTALLATION_ID`. Day N may select from
   `GITHUB_STORAGE_POOL`, a JSON array of entries with `weight`, `acceptNew`, and `maxRepos`,
   without a database migration.

8. **Railway configuration.** `web/` accepts exactly these managed-storage variables:
   `GITHUB_STORAGE_APP_ID`, `GITHUB_STORAGE_APP_PRIVATE_KEY`, `GITHUB_STORAGE_ORG`,
   `GITHUB_STORAGE_INSTALLATION_ID`, `GITHUB_STORAGE_POOL`, `GITHUB_STORAGE_MODE` (one of
   `github`, `mock`, or `disabled`. `mock` is refused in production),
   `GITHUB_STORAGE_MUTATION_CONCURRENCY`, `GITHUB_STORAGE_MUTATION_MIN_INTERVAL_MS`, and
   `GITHUB_STORAGE_MAX_RETRIES`. Storage secrets are never logged, returned, or sent to a client.

9. **Simplified onboarding.** On workspace creation the control plane automatically provisions a
   private managed repository. Onboarding has exactly three steps, `Workspace`, `Team`, and `Done`.
   `Done` shows the stable clone URL and a “Start from an existing repository” section using
   `git remote set-url origin <clone-url>`, followed by pull and push. Optional customer BYO GitHub
   moves to Workspace Settings as an optional outbound backup destination.

   > **Update (17 Dec 2026):** the “Start from an existing repository” recipe has been removed. A
   > workspace no longer starts from an existing repository: existing code arrives as commits added
   > on top of the history of the workspace's repository. `Done` shows only the commands to clone it.

10. **One-way backups after migration.** The managed repository stays canonical. An operator can
    bind its original private GitHub repository by numeric ID and reserve the installation for
    backups. The worker pushes the full history of `main` asynchronously, with no user-level
    projection. Readers of that GitHub repository can read every restricted file and its history.
    Never serve from, import commits from, or overwrite divergent changes on that copy. See the
    [migration runbook](../runbooks/migrate-byo-to-managed-storage.md) for opt-in and recovery.
    Other installations serving legacy repositories are outside this conversion.

    > **Update (23 Dec 2026):** a workspace admin can also bind any managed repository to a new, empty
    > private GitHub repository, without reserving the installation. Because the copy holds every
    > restricted file, that admin must be able to read every path of `main`, at setup and again
    > before each copy, as for webhooks ([ADR-032](ADR-032-scoped-webhooks-and-audit-log.md)).

## Consequences

- Product CI and customer data have separate GitHub organizations, installations, permissions, and
  failure domains.
- Public GitFacet names remain stable while storage names and upstream topology stay private.
- Provisioning can be asynchronous and temporarily return `503`, so the UI and clients must show a
  retryable state rather than treating a missing upstream as an authorization failure.
- The storage app has a broad permission inside its dedicated organization. Organization membership,
  repository naming, token scoping, and audit logs must therefore be reviewed as production controls.
- Token caches, queue metrics, and local Git locks add operational state. Bounded limits and
  fail-fast behavior prevent one installation or repository from exhausting a web replica.
- Existing customer GitHub OAuth and BYO App integrations remain available, but they no longer
  determine the default workspace storage or onboarding path.

## Rejected alternatives

- **Store customer repositories in `gitfacet` or the product CI organization.** This couples
  customer data to product automation and creates an avoidable cross-tenant blast radius.
- **Use the customer GitHub App for managed provisioning.** Customer installations are not a
  trustworthy shared storage control plane and would require administration rights in customer orgs.
- **Expose storage repository names.** Names reveal internal tenancy and make future storage-pool
  moves observable. Stable workspace/repository routes already provide the required user contract.
- **Mint installation-wide tokens and rely on route checks.** A token that can read multiple
  repositories would turn a routing bug into a cross-tenant data disclosure.
- **Poll GitHub from every web clone or token request.** This amplifies GitHub secondary limits and
  bypasses the gateway's persistent local cache and locking model.
- **Keep BYO GitHub as the first onboarding step.** It makes a customer integration mandatory for
  the managed product and exposes unnecessary OAuth and administration complexity.

## References

- [ADR-018 — Better Auth](ADR-018-better-auth.md)
- [ADR-019 — Repository admins from root permissions](ADR-019-repository-admins-from-root-permissions.md)
- [`docs/design/agent-load-and-github-throttling.md`](../design/agent-load-and-github-throttling.md)
- [`openspec/specs/managed-github-storage/spec.md`](../../openspec/specs/managed-github-storage/spec.md)
- [`openspec/specs/locataires-saas/spec.md`](../../openspec/specs/locataires-saas/spec.md)
- [`openspec/specs/onboarding-memory-bootstrap/spec.md`](../../openspec/specs/onboarding-memory-bootstrap/spec.md)
