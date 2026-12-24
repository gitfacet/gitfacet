# ADR-028 — Rust GitHub App control plane

## Status

**Proposed, December 21, 2026.** This decision defines Phase 2 of the GitFacet backend
migration to Rust. It completes SEC-07 §3 after Phase 1 removes repository content, ACL, commit
and bootstrap GitHub calls from `web/`.

## Context

The current SaaS boundary still places GitHub App credentials and repository-data operations in
the Next.js service. `web/lib/server/github-token.ts` parses `GITHUB_APP_PRIVATE_KEY`, mints
installation tokens and calls the GitHub client. `web/lib/server/install-deps.ts` wires that
client into installation and repository-access flows. `web/lib/server/github-backup.ts`,
`web/lib/managed-provisioning.ts` and `web/app/api/github/webhook/route.ts` also depend on
GitHub or storage-App operations. `server/modules/tenant-saas/src/lib.rs` consequently asks
`web` for a GitHub token through `POST /api/internal/repo-token`.

This makes the public web ingress part of the GitHub token trust boundary. A static internal
secret protects a route that can return installation tokens, and a web compromise can reach
repository data even when the formally verified Rust binary is the intended data-plane
boundary. The deployment declarations in `infra/envs/prod/main.tf` and
`infra/envs/staging/main.tf` currently put `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY`,
`GITHUB_STORAGE_APP_ID` and `GITHUB_STORAGE_APP_PRIVATE_KEY` in the web service maps. The
shared Railway wiring in `infra/modules/railway/main.tf` has no separate Rust App credential
contract.

Phase 1 removes repository content, ACL, commit and bootstrap GitHub calls from `web/`. Phase 2
must remove the remaining control-plane dependency without downtime in either Railway
environment. It must preserve authorization in Postgres and Better Auth while making the
verified Rust `server/` binary the only component that can hold GitHub App keys, mint
installation tokens or call `api.github.com` for repository data.

## Decision

GitFacet adopts a Rust-owned GitHub App control plane.

### Target trust boundary

`web/` is a pure UI/BFF and Postgres/Better Auth control plane. It SHALL have no
`GITHUB_APP_PRIVATE_KEY` and no `GITHUB_STORAGE_APP_PRIVATE_KEY`, SHALL not mint GitHub
installation tokens, and SHALL not call `api.github.com` for repository data. The formally
verified Rust `server/` binary is the sole holder of GitHub App private keys and the sole
GitHub data-plane caller. Deployment policy also denies the web service an outbound route to
`api.github.com` after the cutover, so the boundary is enforced by credentials and network
reachability rather than by a lint or test convention.

The web service may continue to authenticate Better Auth sessions, authorize against Postgres,
verify webhook HMACs and forward control-plane events. Such forwarding carries metadata or an
event envelope only. No GitHub token may appear in a web request, response, log, cache, database
row or serialized job payload.

### Signed repository writes

From Phase 1 on, `web/` asks the gateway to write a commit through the HMAC-signed
`/internal/repo/commit` and `/internal/repo/bootstrap` routes. The signature authenticates the web
service. It does not let that service choose who wrote: the gateway sets the author and committer from
the authenticated caller, by the same rule as for a push (Q-67, Q-68 in the
[decision review](revue-decisions.md)), refuses a request that names them, checks the caller's own
permissions on each requested path, and records the write in the
[audit event](../observability.md#audit-event).

### Zero-downtime Railway cutover

The same ordered sequence is applied to staging and then production. Each step is backwards
compatible with the preceding step, and the previous path remains available until its traffic
has been observed to be zero.

1. **Rust token minter.** Extend `server/modules/upstream-github` with RS256 GitHub App JWT
   creation and a scoped single-repository installation-token minter. Cache tokens in memory,
   reject use inside a five-minute expiry margin, and tag every cache entry with the `purge_gen`
   generation maintained by `tenant-saas` M5a purge handling. The minter validates the numeric
   installation and repository IDs, requested repository identity and token expiry before
   returning an `UpstreamAccess` value.
2. **Metadata-only access endpoint.** Add HMAC-signed `POST /api/internal/repo-access` to
   `web`. After the normal Better Auth/Postgres authorization, it returns only
   `{ workspace_id, installation_id, github_repo_id, upstream_repo, default_branch }`.
   It returns no GitHub token, token expiry or credential material. Requests use the existing
   timestamp, nonce and body-digest HMAC contract, and unknown, disabled, suspended and
   unauthorized repositories remain opaque denials.
3. **Dual provisioning.** In `infra/envs/staging/main.tf`, then in
   `infra/envs/prod/main.tf`, add `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY` to
   `gateway_secret_variables` for the Rust gateway while retaining the web
   `/api/internal/repo-token` path as a rollback fallback. Do not remove the existing web
   values during this step. The Rust service receives its own key material through the
   `infra/modules/railway/main.tf` gateway secret map.
4. **Resolver flip.** Change `server/modules/tenant-saas` to call `/api/internal/repo-access`
   and mint the token locally through `upstream-github`. The resolver verifies the Postgres
   authorization metadata, BYO installation access, managed-storage shard credentials,
   machine credentials, the five-minute expiry margin and the response's `purge_gen` before
   admitting an upstream request. A stale generation discards the response and retries under
   the new generation.
5. **Managed storage and backups.** Move `GITHUB_STORAGE_APP_*` credential use, managed
   repository provisioning and the worker currently implemented in
   `web/lib/github-backup.ts` to Rust-owned internal endpoints and workers. Web wrappers may
   retain session and Postgres orchestration, but Rust performs every GitHub repository
   creation, bootstrap commit and backup token operation.
6. **Installation lifecycle.** Move installation sync, detach, token invalidation and
   webhook-driven invalidation behind authenticated Rust internal endpoints. Keep thin web
   forwarding wrappers where a public Better Auth or GitHub webhook route is required. Web
   verifies the webhook HMAC and forwards the bounded event envelope. Rust performs all GitHub
   reads and invalidates its generation-tagged caches.
7. **Drain and remove web secrets.** For each environment, observe zero successful and failed
   hits on `/api/internal/repo-token` over the agreed observation window, then remove
   `GITHUB_APP_ID`, `GITHUB_APP_PRIVATE_KEY`, `GITHUB_STORAGE_APP_ID` and
   `GITHUB_STORAGE_APP_PRIVATE_KEY` from the web Railway secret maps. Keep the metadata-only
   endpoint and its HMAC secret until all Rust callers and lifecycle wrappers are healthy.
8. **Delete the fallback.** Delete `/api/internal/repo-token`, `web/lib/github.ts` and
   `web/lib/server/github-token.ts`. Enforce a repository-wide invariant that `web/` contains
   zero `api.github.com` calls and no GitHub installation-token minting code. The web service
   egress policy and secret inventory are checked during deployment so a regression cannot
   restore this trust boundary accidentally.

### Formal security properties

This decision reduces the trusted computing base for repository confidentiality to the formally
verified Rust server, its key-loading path, the HMAC metadata adapter and the external GitHub
service. Next.js code, its dependencies and public web ingress are removed from the GitHub data
plane.

- **SEC-29 reduction.** Once Step 8 is complete, a web compromise cannot read a private
  repository through GitHub because web has neither an App private key nor an installation token,
  cannot mint one, and has no network route to `api.github.com`. SEC-29 is therefore physically
  impossible at the credential and network level, rather than merely blocked by lint, route
  tests or review discipline.
- **SEC-07 reduction.** The F7 gateway-to-web exchange carries authorization metadata only.
  No GitHub token crosses F7, so the static/HMAC token-delivery risk over public web ingress
  disappears. HMAC still authenticates metadata requests and protects replay, but compromise of
  that metadata route does not disclose a GitHub credential.
- **Freshness.** A token is single-repository scoped, held in Rust memory only, rejected inside
  the five-minute expiry margin and invalidated by `purge_gen` changes. Purge and in-flight
  requests cannot resurrect a token from an older generation.
- **Credential locality.** `GITHUB_APP_PRIVATE_KEY` and `GITHUB_STORAGE_APP_PRIVATE_KEY` exist
  only in Rust gateway secret maps. Web logs, Postgres, responses, event envelopes and internal
  endpoint bodies contain neither key material nor installation tokens.

## Consequences

The Rust binary gains GitHub App JWT, installation-token, storage-provisioning, backup and
lifecycle responsibilities. Its formal and integration test surface becomes larger, and the
Railway deployment must stage secret provisioning and egress policy changes in a controlled
order. The web service keeps a smaller operational role and no longer needs repository-data
availability to serve the UI. During rollout, two internal interfaces and additional metrics are
maintained temporarily so staging and production can be drained without a traffic outage.

## Rejected alternatives

- **Keep token issuance in `web` and strengthen HMAC.** This leaves the public web service and
  its dependencies in the GitHub credential TCB, so SEC-07 and the SEC-29 attack path remain.
- **Move only the private key to Rust while proxying GitHub through web.** Web would still be a
  GitHub data-plane caller and a compromise could read repository data.
- **Have the gateway receive a long-lived shared GitHub token.** It would lose per-installation,
  per-repository scope and the five-minute expiry and purge-generation guarantees.
- **Cut over by replacing both Railway services at once.** A big-bang deployment removes the
  rollback path and cannot prove that the old token route is unused.

## References

- [ADR-027 — four-pillar formal assurance architecture](ADR-027-formal-verification-architecture.md)
- [Production Railway environment](../../infra/envs/prod/main.tf)
- [Staging Railway environment](../../infra/envs/staging/main.tf)
- [Railway service wiring](../../infra/modules/railway/main.tf)
- [`web` token wiring](../../web/lib/server/github-token.ts)
- [`web` dependency wiring](../../web/lib/server/wiring.ts)
- [Installation dependencies](../../web/lib/server/install-deps.ts)
- [Backup worker](../../web/lib/server/github-backup.ts)
- [Managed provisioning](../../web/lib/managed-provisioning.ts)
- [GitHub webhook route](../../web/app/api/github/webhook/route.ts)
- [Rust SaaS resolver](../../server/modules/tenant-saas/src/lib.rs)
- [Rust upstream GitHub module](../../server/modules/upstream-github/src/lib.rs)
- [SEC-07 and SEC-29 findings](../security/audit-findings.md)
- [Formal verification OpenSpec change](../../openspec/changes/add-formal-verification/)
