# Rust GitHub App control-plane design

## 1. Trust boundary and ownership

The target boundary is explicit.

| Surface | Responsibility after Phase 2 | GitHub App private key | `api.github.com` repository-data access |
|---|---|---:|---:|
| `web/` Next.js | UI/BFF, Better Auth, Postgres authorization, HMAC metadata and bounded event forwarding | No | No |
| Rust `server/` | Gateway, SaaS resolution, token minting, storage, backup and lifecycle workers | Sole holder | Sole caller |
| GitHub | External installation and repository service | N/A | External dependency |

`web/` MUST contain no `GITHUB_APP_PRIVATE_KEY` or `GITHUB_STORAGE_APP_PRIVATE_KEY`, MUST not
mint installation tokens, and MUST have no outbound network route to `api.github.com` after the
cutover. The only web-to-Rust access response is authorization metadata. A token is never sent
through F7 (`gateway <-> web`), persisted in Postgres, placed in an event envelope or logged.

The current ownership being removed is documented in
`web/lib/server/github-token.ts`, `web/lib/server/wiring.ts`, `web/lib/server/install-deps.ts`,
`web/lib/server/github-backup.ts`, `web/lib/managed-provisioning.ts` and
`web/app/api/github/webhook/route.ts`. The current Rust integration point is
`server/modules/tenant-saas/src/lib.rs`, and the target token implementation is
`server/modules/upstream-github/src/lib.rs`.

## 2. Rust token minter

`upstream-github` adds a key loader for `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY`, RS256 JWT
claims with the App issuer and short validity, and a single-repository installation-token
request. The request is constrained to one numeric `repository_id` and the minimum existing
metadata plus contents permission set. The module returns a non-displayable authorization value
and expiry timestamp to `tenant-saas`.

The cache key is `(installation_id, github_repo_id, access_kind)`. Each entry stores `expires_at`
and the `purge_gen` at mint time. A hit is valid only when the current generation matches and the
remaining lifetime is greater than five minutes. A bounded in-memory cache and single-flight
coalescing prevent duplicate token requests. A purge, suspension, repository detach or upstream
401/404 advances or observes the generation and removes the affected entries.

## 3. Metadata-only internal API

`web` adds `POST /api/internal/repo-access`. It reuses the internal HMAC contract already used
by the control-plane calls. The canonical signature covers `METHOD`, path and query, timestamp,
nonce and SHA-256 of the body. The timestamp window, single-use nonce, constant-time secret
comparison, body-size limit and `Cache-Control: no-store` remain mandatory.

The request contains the authenticated subject, normalized public repository and optional
workspace selector, plus a refresh hint. On a successful Postgres authorization it returns
exactly the authorization metadata needed by Rust.

```json
{
  "workspace_id": "ws_…",
  "installation_id": 123456,
  "github_repo_id": 987654,
  "upstream_repo": "owner/repository",
  "default_branch": "main"
}
```

The response MUST NOT contain `token`, `expires_at`, a JWT, a private key, or any GitHub API
payload. Unknown, disabled, suspended and unauthorized rows use the same opaque denial. A
malformed or unavailable dependency fails closed with the existing unavailable response.

## 4. `tenant-saas` resolver flow

`ControlPlaneResolver` in `server/modules/tenant-saas/src/lib.rs` keeps identity and membership
caches, but changes its network call from `/api/internal/repo-token` to `/api/internal/repo-access`.
For a fresh positive metadata response it validates the workspace, repository, branch and numeric
IDs, then asks `upstream-github` to mint a scoped token locally.

The resolver MUST validate all credential modes before returning a `Resolution`.

- A BYO installation is bound to the returned `installation_id` and `github_repo_id`.
- A managed repository is bound to the Rust-owned storage shard and its storage installation,
  with no web `GITHUB_STORAGE_APP_*` dependency.
- Human and machine credentials retain their existing subject and organization checks. A machine
  identity cannot inherit a human-only grant.
- The token expiry margin, repository scope and current `purge_gen` are checked before use.
- If a purge advances while metadata or minting is in flight, the result is discarded and the
  caller retries under the new generation.

The resolver never accepts a token from web. Its `UpstreamAccess` is built only from the local
Rust minter.

## 5. Railway rollout

`infra/modules/railway/main.tf` receives the Rust credentials through
`gateway_secret_variables`. `infra/envs/staging/main.tf` is changed first and
`infra/envs/prod/main.tf` second. The sequence is:

1. Implement and test the RS256, scoped minter, cache, five-minute margin and generation tags.
2. Deploy HMAC-signed metadata-only `/api/internal/repo-access`.
3. Dual-provision `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY` to the gateway while retaining
   the web token route as fallback.
4. Flip `ControlPlaneResolver` to metadata plus local minting, including BYO, managed storage,
   machine credentials, expiry and purge generation checks.
5. Move managed provisioning and `github-backup.ts` worker operations to Rust endpoints/workers.
6. Move installation sync, detach and webhook invalidation to Rust endpoints, leaving thin web
   forwarding wrappers.
7. Observe zero `/api/internal/repo-token` hits, then remove all four App and storage-App
   credential names from the web secret maps.
8. Delete the old route, `web/lib/github.ts` and `web/lib/server/github-token.ts`, and enforce
   zero `api.github.com` calls and zero token minting in `web/` plus the web egress deny.

Each step has health metrics for metadata denials, local mint failures, purge-generation retries,
Rust GitHub status classes, old-route hits and token-like response fields. Rollback before Step 7
keeps the web fallback. After Step 7, rollback means restoring a Rust deployment, never
reintroducing keys to web.

## 6. Formal security argument

The TCB loses the entire Next.js GitHub credential and data-plane surface. SEC-29 becomes
physically impossible after Step 8 because web has no private key, no installation token, no mint
operation and no network path to GitHub repository APIs. This property does not depend on route
coverage, lint or tests.

SEC-07 §3 is closed because F7 no longer transports a GitHub token. The HMAC metadata endpoint
still authenticates the gateway and rejects replay, but a stolen static secret can reveal at most
Postgres authorization metadata. The former static/HMAC token-delivery risk over public web
ingress is gone.

Formal verification and structural tests continue to check Rust behavior and web inventory, while
deployment checks attest the secret maps and web egress policy. The external GitHub service,
cryptographic primitive correctness, Railway isolation and Postgres availability remain explicit
operational assumptions.

## 7. References

- `docs/adr/ADR-028-rust-github-app-control-plane.md`
- `infra/envs/prod/main.tf`
- `infra/envs/staging/main.tf`
- `infra/modules/railway/main.tf`
- `web/lib/server/github-token.ts`
- `web/lib/server/wiring.ts`
- `web/lib/server/install-deps.ts`
- `web/lib/server/github-backup.ts`
- `web/lib/managed-provisioning.ts`
- `web/app/api/github/webhook/route.ts`
- `server/modules/tenant-saas/src/lib.rs`
- `server/modules/upstream-github/src/lib.rs`
- `docs/security/audit-findings.md` (SEC-07 and SEC-29)
- `docs/security/threat-model.md` (F7)
