# Tasks

## Docs and decision record

- [x] Add ADR-020 and index it in `docs/adr/README.md`.
- [x] Review the managed-storage, tenant-resolution, and onboarding canonical specifications for
      consistent names, security invariants, and public route behavior.
- [x] Record Railway production prerequisites, secret ownership, and storage-organization setup.

## Rust `tenant-saas`

- [x] Extend the internal token response model with optional `upstream_repo`.
- [x] Resolve managed public repository names to upstream storage repositories without exposing the
      upstream name in Git responses or logs.
- [x] Coordinate the 45-minute token cache and refresh behavior with web-issued repo-scoped tokens.
- [ ] Add per-repository `fetch_lock` and `push_lock` integration with persistent `main.git` and
      incremental fetch (tracked on concurrent `feat/facet-engine` branch).

## Database

- [x] Add migration `0007_managed_github_storage.sql` with managed storage fields on
      `workspace_repos`, indexes and constraints for opaque names and provisioning state.
- [x] Add repository-creation and provisioning error/state persistence with safe redaction.
- [x] Verify the migration is additive and supports a future JSON storage pool without another DB
      migration.

## Storage client, queue, and cache

- [x] Implement the `gitfacet-storage` GitHub App client and installation JWT handling.
- [x] Implement repo-scoped read/write token minting and an uncached administration token for create.
- [x] Implement the 2,000-entry LRU, 45-minute TTL, five-minute expiry margin, and singleflight.
- [x] Implement one bounded `InstallationMutationQueue` per installation with spacing, retry-after,
      reset-header, jitter, retry cap, and fail-fast `503` behavior.
- [x] Classify rate-limit `403`, permanent/suspended `403`, and `429` independently.
- [x] Add storage-pool parsing, weighted selection, `acceptNew`, and `maxRepos` enforcement.

## Provisioning and I4

- [x] Provision opaque private repositories with `auto_init: false` and recover an idempotent
      repository-already-exists `422`.
- [x] Write the first `.org/identities.yaml` and `.permissions` atomically through Git Data API.
- [x] Add `provisioning -> ready | failed` transitions and retry-safe error handling.
- [x] Extend `POST /api/internal/repo-token` and its signatures, logs, and tests for `upstream_repo`.
- [x] Ensure creation tokens never reach gateway or commit paths.

## Simplified onboarding UI and routes

- [x] Auto-start managed provisioning on workspace creation and represent pending/failed states.
- [x] Replace onboarding with `Workspace` -> `Team` -> `Done`.
- [x] ~~Show only the stable clone URL and a “Start from an existing repository” section on `Done`.~~ Removed on 17 Dec 2026: `Done` shows only the clone commands.
- [x] Move optional BYO GitHub connection and backup-origin setup to Workspace Settings.
- [x] Keep customer OAuth and BYO App permissions least-privilege and separate from storage App use.

## Verification

- [x] Test opaque naming, no-leak invariants, token scope, and cross-tenant failures.
- [x] Test queue classification, retry bounds, coalescing, and `Retry-After` responses.
- [ ] Test concurrent clone/pull/push coalescing and zero direct upstream polling from `web/`
      (concurrent clone/pull/push coalescing in `FacetEngine` tracked on concurrent `feat/facet-engine` branch).
- [x] Test I4 compatibility for managed and non-managed repositories.
- [x] Test onboarding cutover, failed provisioning recovery, and mock-mode production refusal.
