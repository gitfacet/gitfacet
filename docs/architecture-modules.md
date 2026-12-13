# Architecture by modules

The git-acl gateway is split into a **core** (permissions, filtered view, Git relay) and **four pluggable modules** (served repository, identity, upstream access, reading the rules). This document describes the split in place since pass 2 (batch A, issues #16, #17, #22, #23), the Rust interfaces, their wiring and the history of the migration. Decision: [ADR-003](adr/ADR-003-architecture-modulaire.md).

Terms: a **pluggable module** is an interchangeable implementation of an interface (a Rust *trait*), chosen at startup. The **tenant** is the organization + repository pair served by a request. The **upstream** is the complete Git repository (GitHub in production, local repository in the test suite). **josh-proxy** is the server that computes the filtered views of a Git repository.

## 1. Overview

```text
git client ──HTTP──▶ gateway (server/crates/gateway)
                       │  1. TenantResolver   : which repository?
                       │  2. IdentityProvider : who?
                       │  3. PolicyStore      : head H and rules at H
                       │  4. acl (pure core)  : roles → josh filter
                       │  5. relay            : @H<filter>.git
                       ▼
                     hardened josh-proxy ──UpstreamBackend──▶ upstream (GitHub / local repository)

Target after `add-local-reference-repository`:
                     gateway ──head checks and writes──▶ upstream (GitHub / local repository)
                        │
                        └──reads──▶ josh-proxy ──upload-pack──▶ internal read-only Git ──▶ reference repository
```

## 1a. Current state (pass 2, batch A)

| Crate | Role |
|---|---|
| `server/crates/acl` | Pure core: `.permissions`, roles, josh filter, push refusals, classification of upstream refusals (#23) |
| `server/crates/core` (`gitacl-core`) | Shared types and interfaces, `AclStore` rules cache, josh pack maintenance (`PackMaintenance`, #16), safe launching of `git` (`gitcmd`), secret masking. Depends on no module, nor on `axum`, nor on `jsonwebtoken` |
| `server/crates/gateway` | `gitacl_gateway` library (HTTP pipeline, relay, push, `StaticJosh`) and `git-acl-gateway` binary (OSS image), the only place that chooses the modules |
| `server/modules/tenant-single` | A single repository: `GITACL_REPO` (fallback `GITHUB_REPO`), `GITACL_BRANCH` |
| `server/modules/identity-dev`, `identity-oidc` | Two-field identity: `person` (name in the permissions) and `external_subject` (stable identifier, `sub` in OIDC); `OIDC_USER_CLAIM` |
| `server/modules/upstream-github`, `upstream-local-git` | Upstream access, chosen by `UPSTREAM_BACKEND` (`github` by default, `local-git` for the test suites) |
| `server/modules/reference-repository` | Private per-tenant bare repository, strict startup synchronization, shared bounded head checks, and local metadata reads |
| `server/modules/policy-josh` | `JoshPolicy`: head through the josh GraphQL API, rules through the permissions view |

Cargo features of the binary (all enabled by default): `tenant-single`, `policy-josh`, `identity-dev`, `identity-oidc`, `upstream-github`, `upstream-local-git`. A build without an identity module or without an upstream module fails at compile time; an absent module chosen by variable stops the startup ("module absent from this image").

Order of the HTTP pipeline: fixed routes (`/healthz`, `/ready`, discovery), repository path, identity (401), served repository (indistinguishable 404), josh lease and hardening (503), permissions, relay. Identity is checked **before** looking up the repository: an anonymous client receives 401 whatever the path, without learning anything about the repository's existence.

## 1b. josh-proxy before and after the local reference repository

The architecture has two intentionally different stages. `josh-proxy` remains the history-filtering engine in both stages, while ownership of upstream synchronization and writes moves from `josh-proxy` (before) to the gateway (after).

### Before: `origin/main` after PR #136

```text
Git client
    │ reads and pushes
    ▼
Gateway
    │ GraphQL head and Git relay
    ├── reads ──▶ josh-proxy r26.08.28 ──▶ GitHub
    │             josh-proxy holds the GitHub token
    │
    └── checks H, then pushes with
        --force-with-lease=refs/heads/main:<H>
                         │
                         ▼
                unpinned josh-proxy ──▶ GitHub
                upstream write omits the lease
```

PR #136 (`fab9f61e`, merged on `origin/main`) adds the lease to the gateway's unpinned josh-proxy push. The josh-proxy `r26.08.28` upstream write still omits `--force-with-lease`, leaving a single-round-trip rollback window between josh-proxy's ref advertisement and its upstream write.

### After: `add-local-reference-repository`

```text
Git client
    │ reads and pushes
    ▼
Railway gateway
    │ local bare reference repository
    ├── shared ls-refs head check ───────────────────▶ GitHub
    ├── local validation and replay
    ├── direct push --force-with-lease=refs/heads/main:<X> ─▶ GitHub
    │
    └── internal read-only Git service ──▶ local bare reference repository
                                             ▲
                                             │ upload-pack only
                                      josh-proxy r26.08.28
```

After R3, josh-proxy is solely the local read-only history filtering engine talking to the gateway's internal read-only Git service. It receives a per-`(workspace, repository)` ephemeral secret scoped to the requested repository instead of the GitHub token, never contacts GitHub, and never handles a write. The gateway owns the bare reference repository, shared `ls-refs` checks, local replay, and the direct conditional GitHub write. This direct write closes the residual #91 rollback window completely.

Stage 1 is one vertically scaled Railway `gateway` with its persistent Volume from #119 mounted at `/cache` (holding `/cache/josh` and `/cache/reference` via `GITACL_REFERENCE_DIR=/cache/reference` at `mode 0700`, encrypted at rest on Railway, while `GITACL_STATE_DIR=/tmp/git-acl` stays ephemeral for temporary push repos). At startup, valid Volume state is strictly re-synchronized against GitHub before `/ready` returns 200 (shortening startup) and rebuilt cleanly from scratch if missing or invalid; losing the volume has no correctness impact. Production is 100% Railway and never uses Hetzner VMs.

## 2. Repository components

| Folder | Role | Status |
|---|---|---|
| `cli/` | `gfct` CLI: `auth login` (discovery, PKCE, local callback), `git` credential helper | In place (login, device flow, whoami, logout, credential helper) |
| `server/crates/acl` | Pure core, without input/output: reading `.permissions` and `.org/`, roles, josh filter compilation, cut in time (`periods.rs`) | In place; built-in `@all` and push refusals to do |
| `server/crates/core` | Types, interfaces, rules cache, josh pack maintenance | In place (pass 2) |
| `server/crates/gateway` | `gitacl_gateway` library and `git-acl-gateway` binary: HTTP pipeline, Git relay, controlled push, `/ready`, discovery | In place |
| `server/modules/*` | Six pluggable modules (§1a) | In place (pass 2) |
| `dist/` | Private production Docker image (gateway + hardened josh), Railway target | In progress (outside this documentation batch) |
| `tests/phase0/` | Technical proofs on josh alone | Done |
| `tests/e2e/` | Hermetic end-to-end suite, catalog of the 72 scenarios | Read in place; catalog to wire up |
| `tests/idp/` | Mock identity provider to test the OIDC chain | In place |
| `server/crates/acl/tests/fixtures/company-repo/` | Example repository, read by the `server/crates/acl` tests (formerly `examples/company-repo/`, moved in pass 2) | In place |
| `site/`, `web/` | Static landing page; Next.js web interface | Waiting for decision #11 ([ADR-006](adr/ADR-006-revue-pr1.md), point 6) |

## 3. Split of `gateway` before pass 2 (history)

| File | Contents | Target module |
|---|---|---|
| `config.rs` | `Config::from_env`: `GITACL_LISTEN`, `GITACL_JOSH_URL`, `GITACL_REPO`, `GITACL_BRANCH`, `GITACL_STATE_DIR`, upstream service token | `tenant-single` (repository) + `upstream-*` (token) |
| `identity.rs` | `enum Verdict`, `enum Provider { Dev, Oidc }`, token checks, public keys | `identity-dev`, `identity-oidc` |
| `acl_store.rs` | `trait RulesSource`, `JoshSource` (josh GraphQL, fetch of the permissions view), `AclStore<S>` cache | `core` (trait, cache) + `policy-josh` |
| `proxy.rs` | `App<S>`, routing, relay to josh, rewriting of the advertisement, hardening check | stays in `gateway` |
| `pktline.rs` | Reading and writing the Git protocol (`pkt-line` lines) | stays in `gateway` |
| `main.rs` | Wiring | stays in `gateway`, becomes the only place that chooses the modules |

## 4. Target interfaces (crate `server/crates/core`)

Same style as `RulesSource` today: methods that return `impl Future + Send`, without dynamic objects; wiring through generic types.

```rust
// --- Shared types ---------------------------------------------------------

/// What the gateway knows about the request before any decision.
pub struct RequestTarget<'a> {
    pub host: &'a str,       // Host header
    pub repo_path: &'a str,  // e.g. "acme/company-brain" (without ".git")
}

/// The served repository and its organization.
#[derive(Clone)]
pub struct TenantContext {
    pub id: String,            // stable identifier, used in caches and the log
    pub repo: String,          // repository path at josh (today GITACL_REPO)
    pub branch: String,        // "main"
    pub public_url: Option<String>,
}

pub enum TenantError {
    Unknown,      // → 404, without saying whether the repository exists elsewhere
    Unavailable,  // → 503
}

/// Answer of the identity building block (already in place in identity.rs).
pub enum Verdict {
    Person(String),       // identifier matching ^[a-z0-9][a-z0-9._-]*$, without "agent-"
    Refused(String),      // → 401 + WWW-Authenticate: Basic; reason in the log only
    Unavailable(String),  // → 503 without WWW-Authenticate
}

/// RFC 9728 discovery document (/.well-known/oauth-protected-resource).
pub struct ProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub gitfacet_cli_client_id: Option<String>,
    pub gitfacet_cli_client_secret: Option<String>,
}

/// Prepared upstream access, opaque to the core.
pub struct UpstreamAccess {
    pub repo: String,                   // path to request from josh
    pub authorization: Option<String>,  // Authorization header to josh → upstream
}

pub struct RightsLogEntry { pub filtered: String, pub original: String, pub parents: Vec<String> }

// --- Interfaces -----------------------------------------------------------

pub trait TenantResolver: Send + Sync {
    fn resolve(&self, target: &RequestTarget<'_>)
        -> impl Future<Output = Result<TenantContext, TenantError>> + Send;
}

pub trait IdentityProvider: Send + Sync {
    /// Name written in every log line ("dev", "oidc").
    fn name(&self) -> &'static str;
    /// The only question asked: who made this request?
    fn identify(&self, tenant: &TenantContext, basic_user: &str, secret: &str)
        -> impl Future<Output = Verdict> + Send;
    /// Used by /ready (public keys loaded, etc.).
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// None → 404 (case of "dev").
    fn discovery(&self, tenant: &TenantContext) -> Option<ProtectedResourceMetadata>;
}

pub trait UpstreamBackend: Send + Sync {
    fn kind(&self) -> &'static str;  // "github", "local-git"
    fn access(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<UpstreamAccess>> + Send;
}

/// Generalization of RulesSource: same methods, plus the tenant.
pub trait PolicyStore: Send + Sync {
    fn head(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<String>> + Send;
    fn rules_files(&self, tenant: &TenantContext, head: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn rights_log(&self, tenant: &TenantContext, head: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<RightsLogEntry>>> + Send;
    fn rules_files_of(&self, tenant: &TenantContext, filtered: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn first_parent_history(&self, tenant: &TenantContext, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<(String, Vec<String>)>>> + Send;
}
```

## 5. Wiring

```rust
pub struct Gateway<T, I, U, P> {
    pub tenants: T,
    pub identity: I,
    pub upstream: U,
    pub policy: AclStore<P>,  // cache per (tenant, commit) on top of PolicyStore
    pub http: reqwest::Client,
}

impl<T: TenantResolver, I: IdentityProvider, U: UpstreamBackend, P: PolicyStore>
    Gateway<T, I, U, P>
{
    // handle(req): resolve → identify → head + rules → acl::compile → relay
}
```

When two implementations must coexist in the same binary (for example `dev` and `oidc` chosen by `IDENTITY_PROVIDER`), they are gathered in an `enum` that implements the trait, like `enum Provider` today:

```rust
pub enum AnyIdentity { Dev(identity_dev::Dev), Oidc(identity_oidc::Oidc) }
impl IdentityProvider for AnyIdentity { /* delegates to the variant */ }
```

Planned wirings:

| Use | Tenant | Identity | Upstream | Rules |
|---|---|---|---|---|
| E2E suite (`tests/e2e/`) | `tenant-single` | `identity-dev` | `upstream-local-git` | `policy-josh` |
| Railway (`dist/`) | `tenant-single` | `identity-oidc` | `upstream-github` | `policy-josh` |
| Relay unit tests | `tenant-single` | fake | fake | fake `PolicyStore` |

Target layout:

```text
server/
  crates/
    acl/        pure core (unchanged)
    core/       new: types and traits above, AclStore (cache)
    gateway/    relay, pkt-line, routing, main.rs (wiring)
  modules/
    identity-dev/        Basic username, without verification
    identity-oidc/       OIDC token, public keys, RFC 9728 discovery
    upstream-github/     GitHub service token
    upstream-local-git/  local repository of the test suite
    tenant-single/       a single repository, from GITACL_REPO and GITACL_BRANCH
    policy-josh/         JoshSource: josh GraphQL and permissions view
```

## 6. Migration plan (pass 2)

Steps 1 to 6 and 8 done (batch A); the v2 copy of the fixture for the compatibility tests remains to be done. Original plan:

To be done **after** this documentation batch, one step per pull request, without behavior change; the E2E suite and `cargo test` must stay green at each step.

1. **Create `server/crates/core`**: move `Verdict`, `RightsLogEntry`, `Bounded`, `AclStore<S>` and the `RulesSource` trait renamed `PolicyStore` into it (`tenant` parameter added, ignored at first).
2. **Identity**: split `identity.rs` into `modules/identity-dev` and `modules/identity-oidc`; keep `enum Provider` as wiring in `gateway`; move the RFC 9728 discovery from `proxy.rs` to `IdentityProvider::discovery`.
3. **Rules**: move `JoshSource` into `modules/policy-josh`.
4. **Tenant**: extract the repository part of `Config` (`GITACL_REPO`, `GITACL_BRANCH`, `PUBLIC_URL`) into `modules/tenant-single`; `Config` only keeps the listening address, josh and the state folder.
5. **Upstream**: extract `upstream_auth` (`GITACL_UPSTREAM_TOKEN`, `GITACL_UPSTREAM_USER`) into `modules/upstream-github`; write `modules/upstream-local-git` for the test suite.
6. **Wiring**: `main.rs` chooses the modules; Cargo features to exclude `identity-dev` from the production image if desired. Adapt `dist/Dockerfile` and `tests/e2e/passerelle.Dockerfile` accordingly.
7. **References to the old documents**: update the code comments (`server/`, `tests/`, `web/lib/acl.ts`) and `server/README.md` that cite `docs/permissions-spec.md`, `docs/plan-passerelle-fetch.md`, `docs/protocol.md`; then delete the redirect pages in `docs/`.
8. **Fixture**: move `examples/company-repo/` into `server/crates/acl/tests/fixtures/` while updating `server/crates/acl/tests/compile.rs` in the same commit; align it with the strict format (without `files:`), keeping a v2 copy for the read compatibility tests.
9. **`site/` and `web/`**: settle issue #11 ([ADR-006](adr/ADR-006-revue-pr1.md), point 6) before touching them.
