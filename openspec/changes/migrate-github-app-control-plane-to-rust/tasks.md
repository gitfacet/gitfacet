# Implementation tasks

## 1. Rust GitHub App minter

- [x] 1.1 Implement RS256 signing in the private `server/modules/tenant-saas/src/github_app.rs`
  module to keep the App credentials and minter out of the public export. Support both the
  primary and optional storage App key pairs.
- [x] 1.2 Add a single-repository installation-token request constrained by numeric installation
  and repository IDs and the minimum metadata plus contents permissions.
- [x] 1.3 Add bounded in-memory caching and single-flight coalescing with a five-minute expiry
  margin. Tag every entry with `tenant-saas` `purge_gen` and reject stale generations.
- [x] 1.4 Add unit and integration tests proving token values and keys are absent from Debug,
  Display, logs, Postgres writes and serialized responses.

## 2. Metadata-only web endpoint

- [x] 2.1 Implement HMAC-signed `POST /api/internal/repo-access` with the existing timestamp,
  nonce, body digest, replay, constant-time secret and body-size controls.
- [x] 2.2 Return Postgres authorization metadata only as
  `{ workspace_id, workspace_slug, repo, upstream_repo, default_branch, storage_provider,
  installation_id, github_repo_id }`.
  Reject any token, JWT, expiry or private-key field in the response contract.
- [x] 2.3 Preserve opaque authorization failures for unknown, disabled, suspended and
  unauthorized repositories and add tests for each case.
- [x] 2.4 Add route and response scans that fail if `repo-access` emits a GitHub token or calls
  `api.github.com`.

## 3. Resolver and Rust lifecycle operations

- [x] 3.1 Use `/api/internal/repo-access` and build `UpstreamAccess` from the local minter when
  gateway keys are configured. During dual provisioning, retain `/api/internal/repo-token`
  for a missing primary key or a managed repository without a storage App. Set
  `REQUIRE_LOCAL_GITHUB_TOKEN=1` to disable both fallbacks. Mint failures never downgrade.
- [x] 3.2 Validate BYO installations, managed storage shards, human and machine credentials,
  expiry margin, repository scope and purge-generation changes before admitting access.
- [ ] 3.3 Move managed repository provisioning, bootstrap commits and backup worker operations
  from `web/lib/managed-provisioning.ts` and `web/lib/server/github-backup.ts` to Rust internal
  endpoints/workers.
- [ ] 3.4 Move installation sync, detach and webhook invalidation to Rust. Leave only thin web
  forwarding wrappers in `web/lib/server/install-deps.ts` and
  `web/app/api/github/webhook/route.ts` where public session or HMAC handling is required.

## 4. Railway cutover

- [ ] 4.1 Add `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY` to gateway secret variables in
  `infra/envs/staging/main.tf`, deploy and verify health before production.
- [ ] 4.2 Repeat the dual provisioning in `infra/envs/prod/main.tf`, retaining the web
  `/api/internal/repo-token` fallback until the resolver flip is healthy.
- [ ] 4.3 Instrument old-route hits, metadata responses, local mint outcomes, purge-generation
  retries and lifecycle forwarding in both environments.
- [ ] 4.4 Drain and verify zero `/api/internal/repo-token` hits, then remove
  `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY`, `GITHUB_STORAGE_APP_ID` and
  `GITHUB_STORAGE_APP_PRIVATE_KEY` from the web secret maps.

## 5. Removal and enforcement

- [ ] 5.1 Delete `/api/internal/repo-token`, `web/lib/github.ts` and
  `web/lib/server/github-token.ts` after the observation window.
- [ ] 5.2 Remove web GitHub installation-token minting, repository-data clients and storage-App
  credential reads. Keep only metadata authorization and bounded event forwarding.
- [ ] 5.3 Enforce a web egress deny for `api.github.com` and a deployment check that web has zero
  App private keys and zero storage-App private keys.
- [ ] 5.4 Add formal/security regression tests demonstrating the SEC-29 credential/network
  impossibility and that no token crosses F7.

## 6. Verification

- [x] 6.1 Run Rust unit, integration and formal structural checks for the minter, resolver
  and purge generation.
- [x] 6.2 Run `npx -y @fission-ai/openspec validate migrate-github-app-control-plane-to-rust --strict`
  (passed in strict mode).
- [x] 6.3 Run `git diff --check`.
- [ ] 6.4 Run the lifecycle endpoint checks after steps 3.3 and 3.4.
