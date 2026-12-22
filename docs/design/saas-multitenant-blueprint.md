# Master plan: modular core, multi-tenant and GitFacet SaaS platform

**Status:** design validated for wave 2, December 9, 2026. This document changes no code. It freezes the interfaces that the three packages of [`opus-work-packages.md`](opus-work-packages.md) implement.

**Issues covered:** #15 (josh pool and tenant resolution), #16 (maintenance of the pack files), #17 (scenario catalog), #22 (split into modules), #23 (upstream refusal). Issue #13 (continuous deployment of the SaaS) is covered only for the Railway topology (§3.6).

**It revises** [`docs/architecture-modules.md`](../architecture-modules.md) and [ADR-003](../adr/ADR-003-architecture-modulaire.md) on four points, listed in §1.

## 0. Vocabulary

| Term | Meaning |
|---|---|
| Gateway | The Rust server that receives `git clone` / `git push`, applies the permissions and relays to josh |
| josh | `josh-proxy`, the server that computes a filtered view of a Git repository and serves it |
| Upstream | The complete Git repository (GitHub in production, local server in the suites) |
| Tenant | The pair "workspace + repository" served by a request |
| Workspace (`workspace`) | A customer Clerk organization. Identifier: `default` in single-tenant, a UUID in SaaS |
| Control plane | The `web/` web application: Postgres database, GitHub App, interface |
| Identity provider | The service that proves who the user is (Clerk, through the OIDC protocol) |
| Identity token | The signed token issued by the identity provider, which `gfct` passes to `git` as a password |
| Installation token | One-hour GitHub token, limited to one repository, that the GitHub App obtains to write into the upstream |
| Pack file | Git `.pack` file. josh's internal repository gains one per clone and two per push, and breaks beyond 32 |
| Repack | `git repack`: merge the pack files |
| OSS image | Single-tenant Docker image (`dist/Dockerfile`), binary `git-acl-gateway` |
| SaaS image | Multi-tenant Docker image (`dist/Dockerfile.saas`), binary `gitfacet-saas` |

## 1. Structuring decisions

| No. | Decision | Reason |
|---|---|---|
| D1 | **Identity comes before the tenant.** Order: path validation → identity → tenant → josh → permissions. `IdentityProvider::identify` no longer receives the tenant. | `POST /api/internal/repo-token` requires the user's Clerk identifier. A request without a valid token must learn nothing about the existence of a repository. |
| D2 | **`TenantResolver::resolve(target, identity)` returns the tenant and the upstream access together** (`Resolution`). `UpstreamBackend` is no longer a parameter of the core: it is composed inside `tenant-single`. | In SaaS, the tenant and the token come from the same HTTP call. Two separate interfaces would force sharing a hidden cache between them. |
| D3 | **New `JoshRuntime` interface**: "give me a josh ready for this tenant". Two implementations: `StaticJosh` (an explicitly external josh) and `JoshPool` (a managed process, with one worker in the OSS image and one per workspace in the SaaS image). | The core must not know whether josh is single or multiple. |
| D4 | **`PolicyStore` receives a repository session** (`RepoSession`: tenant + upstream access + josh) and gains `exact_renames_at` and `all_paths_at`, forgotten in `architecture-modules.md`. | Without a session, `JoshSource` cannot know which josh nor which token to use. |
| D5 | **Two binaries, a single core.** `git-acl-gateway` (OSS) and `gitfacet-saas` (SaaS) call the same function `gitacl_gateway::serve`. The Cargo features remove the unneeded modules from each image. | No `#[cfg]` in the relay. Package B owns its own assembly file. |
| D6 | **The SaaS has two Railway services** (`gateway` and `web`) plus Postgres. The gateway accesses neither Postgres nor the private key of the GitHub App: it requests a token from `web` over the private network. | Accepted deviation from #13 ("a single service"). The most sensitive key stays in a single service. |
| D7 | **The public address is the GitHub name**: `https://git.gitfacet.com/<owner>/<repo>.git`. The lookup key is `workspace_repos.github_repo` (unique, lowercase). `workspaces.slug` is no longer used in the addresses. | Validated context. The comment of `0001_workspaces.sql` on the `slug` is obsolete. |
| D8 | **Single `404` response** for "unknown repository", "repository of another organization" and "disabled repository", after authentication. | Same behavior as GitHub for a private repository. `git` displays "repository not found". |
| D9 | **The OSS image uses `JoshPool` with one worker by default**. The gateway starts and stops that worker, and `JOSH_POOL_CACHE_DIR` replaces the shell-launched process path. An explicitly set `GITACL_JOSH_URL` keeps `StaticJosh` for composed deployments. The SaaS image uses the same pool with its configured worker limit. | The runtime lifecycle is shared while the tenant resolvers and SaaS binary remain private. |
| D10 | **Linking a GitHub installation requires two proofs**: the user is an administrator of the Clerk organization, and they own the GitHub account (personal account) or are an administrator of the GitHub organization. | Without the second proof, a mere administrator of a repository could capture the repositories added later to the installation (§4.3.4). |
| D11 | **The upstream refusal keeps the client code `amont`** but takes four fixed explanations depending on the cause. The exact cause goes to the log. | #23, without breaking scenarios R5, C12, X15 which look for `refusé : refs/heads/main : amont`. |
| D12 | **The SQL migrations run at the startup of the `web` container**, under a Postgres lock, and can still be launched by hand. | No dependency on a Railway-specific feature. |

Revisions of ADR-003: D1, D2, D3, D4. Package A records them in a new `docs/adr/ADR-007-pipeline-multi-locataire.md`.

---

## 2. Part 1 — Core: hardening and split (#16, #17, #22, #23)

### 2.1 Cargo workspace

```text
server/
  Cargo.toml                    members = ["crates/*", "modules/*"]
  Cargo.lock
  crates/
    acl/                        package `acl`               (unchanged, plus the classification of §2.8)
    core/                       package `gitacl-core`       (library `gitacl_core`)
    gateway/                    package `git-acl-gateway`   (library `gitacl_gateway` + binary `git-acl-gateway`)
    saas/                       package `gitfacet-saas`     (binary `gitfacet-saas`)            ← package B
  modules/
    identity-dev/               package `gitacl-identity-dev`
    identity-oidc/              package `gitacl-identity-oidc`
    tenant-single/              package `gitacl-tenant-single`
    upstream-github/            package `gitacl-upstream-github`
    upstream-local-git/         package `gitacl-upstream-local-git`
    policy-josh/                package `gitacl-policy-josh`
    tenant-saas/                package `gitacl-tenant-saas`                                     ← package B
    josh-pool/                  package `gitacl-josh-pool`                                       ← package B
```

The core package cannot be called `core`: that name is the one of Rust's base library.

**Dependency rules** (checked by `cargo tree`, see the criteria of package A):

| Package | Depends on | Never depends on |
|---|---|---|
| `acl` | nothing from the repository | everything else |
| `gitacl-core` | `acl` | any module, `axum`, `jsonwebtoken` |
| each module | `gitacl-core` (and `acl` if needed) | another module, `git-acl-gateway` |
| `git-acl-gateway` (library) | `gitacl-core`, `acl` | any module |
| `git-acl-gateway` (binary) | the library + OSS modules + `gitacl-josh-pool` | `gitacl-tenant-saas` |
| `gitfacet-saas` | library `gitacl_gateway`, `gitacl-identity-oidc`, `gitacl-policy-josh`, `gitacl-tenant-saas`, `gitacl-josh-pool` | `gitacl-tenant-single`, `gitacl-upstream-*` |

Only exception to "a module does not depend on another": none. `tenant-single` receives its `UpstreamBackend` as a generic parameter.

**Cargo features of `git-acl-gateway`** (`server/crates/gateway/Cargo.toml`):

```toml
[features]
default = ["tenant-single", "policy-josh", "identity-dev", "identity-oidc",
           "upstream-github", "upstream-local-git", "josh-pool"]
tenant-single      = ["dep:gitacl-tenant-single"]
policy-josh        = ["dep:gitacl-policy-josh"]
identity-dev       = ["dep:gitacl-identity-dev"]
identity-oidc      = ["dep:gitacl-identity-oidc"]
upstream-github    = ["dep:gitacl-upstream-github"]
upstream-local-git = ["dep:gitacl-upstream-local-git"]
josh-pool          = ["dep:gitacl-josh-pool"]

[[bin]]
name = "git-acl-gateway"
path = "src/main.rs"
required-features = ["tenant-single", "policy-josh", "josh-pool"]
```

- `main.rs` carries `compile_error!` if no `identity-*` feature or no `upstream-*` feature is active.
- Production OSS image possible without the test module: `--no-default-features --features tenant-single,policy-josh,josh-pool,identity-oidc,upstream-github`. `dist/Dockerfile` keeps the default features in wave 2 (the checks of `tests/ci/verify-dist-and-workflows.sh` launch the image with `IDENTITY_PROVIDER=dev`).
- Requesting at startup a module absent from the binary stops the process with `module absent de cette image : <nom>` ("module absent from this image: <name>").

**Cargo features of `gitfacet-saas`** (`server/crates/saas/Cargo.toml`):

```toml
[dependencies]
git-acl-gateway = { path = "../gateway", default-features = false }   # library only
gitacl-core = { path = "../core" }
gitacl-identity-oidc = { path = "../../modules/identity-oidc" }
gitacl-policy-josh   = { path = "../../modules/policy-josh" }
gitacl-tenant-saas   = { path = "../../modules/tenant-saas" }
gitacl-josh-pool     = { path = "../../modules/josh-pool" }
gitacl-identity-dev  = { path = "../../modules/identity-dev", optional = true }

[features]
default = []
identity-dev = ["dep:gitacl-identity-dev"]   # hermetic suite only, never in production
```

**Build commands:**

| Image | Command |
|---|---|
| OSS | `cargo build --release --locked -p git-acl-gateway` |
| SaaS | `cargo build --release --locked -p gitfacet-saas` |
| Suite SaaS | `cargo build --release --locked -p gitfacet-saas --features identity-dev` |

### 2.2 Types and interfaces of `gitacl-core`

Unchanged style: methods that return `impl Future + Send`, no dynamic object for the interfaces, assembly through generic types.

```rust
use std::{future::Future, path::Path, sync::{atomic::AtomicU8, Arc}};

// ---------------------------------------------------------------- types

/// Already validated repository path (§2.3). Only constructor: `RepoPath::parse`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoPath(String);
impl RepoPath {
    /// `raw` = part of the HTTP path between the first `/` and `.git`, not decoded.
    pub fn parse(raw: &str) -> Option<RepoPath>;
    pub fn as_str(&self) -> &str;
    pub fn segments(&self) -> impl Iterator<Item = &str>;
}

/// What the gateway knows about the request before any decision.
pub struct RequestTarget<'a> {
    pub host: &'a str,            // Host header, for the log only
    pub repo_path: &'a RepoPath,  // e.g. "acme/company-brain"
}

/// Identity proven by the identity provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticatedIdentity {
    /// Identifier used in the permission files. `^[a-z0-9][a-z0-9._-]*$`, without the `agent-` prefix.
    pub person: String,
    /// Raw identifier of the subject at the provider (`sub` claim). Clerk: `user_…`.
    /// Non-empty, 255 bytes at most, without control characters. Never used in the permissions.
    pub external_subject: String,
}

pub enum Verdict {
    Person(AuthenticatedIdentity),
    Refused(String),      // → 401 + WWW-Authenticate; reason in the log only
    Unavailable(String),  // → 503 without WWW-Authenticate
}

/// The served repository.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TenantContext {
    /// Identifier of the workspace. `^[a-z0-9][a-z0-9-]{0,63}$`.
    /// "default" in single-tenant, UUID in SaaS. Cache key and folder name.
    pub id: String,
    /// Path of the repository at josh and in the upstream, without ".git". In SaaS: "owner/repo" in lowercase.
    pub repo: String,
    /// Only branch served. Validated by `valid_branch`.
    pub branch: String,
}
impl TenantContext {
    /// Key of all the core's caches: "<id>\u{0}<repo>".
    pub fn cache_key(&self) -> RepoKey;
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoKey(Arc<str>);

/// Prepared access to the upstream, opaque to the core.
#[derive(Clone)]
pub struct UpstreamAccess {
    /// Full value of the `Authorization` header that josh will send to the upstream. `None` = without authentication.
    pub authorization: Option<String>,
}
// `Debug` written by hand: never displays the value, only `authorization: <present|absent>`.

pub struct Resolution { pub tenant: TenantContext, pub upstream: UpstreamAccess }

pub enum TenantError {
    Unknown,              // → uniform 404 (§2.4)
    Unavailable(String),  // → 503; reason in the log only
}

/// RFC 9728 discovery document (/.well-known/oauth-protected-resource):
/// it tells the `gfct` client where to log in.
pub struct ProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub gitfacet_cli_client_id: Option<String>,
    pub gitfacet_cli_client_secret: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoshOp { Read /* clone, fetch, reading the rules */, Write /* push */ }

pub enum JoshError {
    Busy,                 // → 503 + Retry-After: 5
    Unavailable(String),  // → 503
}

/// Lease on a ready josh. As long as it lives: no stop of the process, no deletion
/// of its folder, and (for `Write`) no repack of the packs.
pub struct JoshLease {
    pub base_url: String,             // e.g. "http://127.0.0.1:18003", without trailing "/"
    /// Hardening state of THIS josh process (unknown, verified, dangerous). Former `App.josh`.
    pub hardening: Arc<AtomicU8>,
    // private: operation guard (§2.7) and release function called on drop.
}
impl JoshLease {
    pub fn new(base_url: String, hardening: Arc<AtomicU8>) -> Self;
    pub fn with_op(self, guard: OpGuard) -> Self;
    pub fn on_release(self, f: Box<dyn FnOnce() + Send + Sync>) -> Self;
}

/// Everything needed to talk to josh about a repository during a request.
pub struct RepoSession {
    pub tenant: TenantContext,
    pub upstream: UpstreamAccess,
    pub josh: JoshLease,
}
impl RepoSession {
    pub fn repo_url(&self) -> String;                              // "{base}/{repo}.git"
    pub fn pinned_url(&self, head: &str, filter: &str) -> String;  // "{base}/{repo}.git@{head}{filter}.git"
    pub fn graphql_url(&self) -> String;                           // "{base}/~/graphql/{repo}.git"
}

pub struct RightsLogEntry { pub filtered: String, pub original: String, pub parents: Vec<String> }
pub struct CommitRenames { /* moved as is from acl_store.rs */ }

// ----------------------------------------------------------- interfaces

pub trait IdentityProvider: Send + Sync {
    /// Name written in the log ("dev", "oidc").
    fn name(&self) -> &'static str;
    /// Only question asked: who made this request?
    fn identify(&self, basic_user: &str, secret: &str) -> impl Future<Output = Verdict> + Send;
    /// Used by /ready (public keys loaded, etc.).
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// `public_origin` = public origin of the gateway ("https://git.gitfacet.com").
    /// `None` → 404 (case of "dev").
    fn discovery(&self, public_origin: &str) -> Option<ProtectedResourceMetadata>;
}

pub trait TenantResolver: Send + Sync {
    /// Name written in the log ("single", "saas").
    fn name(&self) -> &'static str;
    /// Called AFTER identification. Returns the repository and the upstream access, or `Unknown`
    /// if the repository does not exist or if this identity has no right to it (indistinguishable).
    fn resolve(&self, target: &RequestTarget<'_>, identity: &AuthenticatedIdentity)
        -> impl Future<Output = Result<Resolution, TenantError>> + Send;
    /// The upstream refused access (401 or 403) with the provided access: forget any cached token.
    fn upstream_denied(&self, tenant: &TenantContext) -> impl Future<Output = ()> + Send;
    /// For /ready. `Ok(Some(r))`: a fixed repository to probe (single-tenant).
    /// `Ok(None)`: no fixed repository, the tenant source answers (SaaS).
    fn probe(&self) -> impl Future<Output = Result<Option<Resolution>, TenantError>> + Send;
}

pub trait UpstreamBackend: Send + Sync {
    fn kind(&self) -> &'static str;  // "github", "local-git"
    fn access(&self, tenant: &TenantContext)
        -> impl Future<Output = anyhow::Result<UpstreamAccess>> + Send;
}

pub trait JoshRuntime: Send + Sync {
    fn name(&self) -> &'static str;  // "static", "pool"
    fn lease(&self, tenant: &TenantContext, op: JoshOp)
        -> impl Future<Output = Result<JoshLease, JoshError>> + Send;
    /// For /ready, without starting a process.
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// Clean stop of everything the implementation launched.
    fn shutdown(&self) -> impl Future<Output = ()> + Send;
}

/// Former `RulesSource`, with the repository session as first parameter.
/// The last five methods keep their current default implementations.
pub trait PolicyStore: Send + Sync {
    fn head(&self, s: &RepoSession)
        -> impl Future<Output = anyhow::Result<String>> + Send;
    fn rules_files(&self, s: &RepoSession, head: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn rights_log(&self, s: &RepoSession, head: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<RightsLogEntry>>> + Send;
    fn rules_files_of(&self, s: &RepoSession, filtered: &str)
        -> impl Future<Output = anyhow::Result<(String, Vec<(String, String)>)>> + Send;
    fn first_parent_history(&self, s: &RepoSession, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<(String, Vec<String>)>>> + Send;
    fn exact_renames_at(&self, s: &RepoSession, from: &str, limit: usize)
        -> impl Future<Output = anyhow::Result<Vec<CommitRenames>>> + Send;
    fn all_paths_at(&self, s: &RepoSession, head: &str)
        -> impl Future<Output = anyhow::Result<Vec<String>>> + Send;
}
```

**`AclStore<P: PolicyStore>`** moves into `gitacl-core` with `Bounded`, `RulesError`, `ViewError`. Three changes:

1. Each public method (`head`, `rules_at`, `view_at`, `rights_files_at`, `all_paths_at`) takes `&RepoSession` as first parameter.
2. Each cache (`by_head`, `by_tree`, `views`, `histories`, `states`, `chains`) receives `RepoKey` at the head of the key. The maximum sizes stay global.
3. The single loading lock (`loading`) becomes a lock per `RepoKey` (table bounded to 1024 entries): a slow repository no longer blocks the others.

**`gitacl_gateway` library** (`server/crates/gateway/src/lib.rs`):

```rust
pub struct GatewayConfig {
    pub listen: std::net::SocketAddr,     // GITACL_LISTEN, otherwise PORT, otherwise 0.0.0.0:8080
    pub state_dir: std::path::PathBuf,    // GITACL_STATE_DIR
    pub public_url: Option<String>,       // PUBLIC_URL (public origin, without trailing "/")
    pub max_file_bytes: u64,              // GITACL_MAX_FILE_BYTES
    pub max_push_bytes: u64,              // GITACL_MAX_PUSH_BYTES
}
impl GatewayConfig { pub fn from_env() -> anyhow::Result<Self>; }

pub struct Gateway<T, I, P, J> {
    pub cfg: GatewayConfig,
    pub tenants: T,
    pub identity: I,
    pub policy: gitacl_core::AclStore<P>,
    pub josh: J,
    pub http: reqwest::Client,
}

/// Listens, serves, stops cleanly on SIGINT and SIGTERM, then calls `josh.shutdown()`.
pub async fn serve<T, I, P, J>(gw: Gateway<T, I, P, J>) -> anyhow::Result<()>
where T: TenantResolver + 'static, I: IdentityProvider + 'static,
      P: PolicyStore + 'static, J: JoshRuntime + 'static;

/// A fixed josh, reached through GITACL_JOSH_URL. Pack maintenance if GITACL_JOSH_DIR is defined (§2.7).
pub struct StaticJosh { /* … */ }
impl StaticJosh { pub fn from_env(maintenance: Arc<PackMaintenance>) -> anyhow::Result<Self>; }
impl JoshRuntime for StaticJosh { /* … */ }
```

`proxy.rs`, `push.rs`, `pktline.rs` stay in `gateway`. `App<S>` becomes `Gateway<T, I, P, J>`. The `announced` cache receives `RepoKey` at the head of the key.

**Module constructors** (contract of package A, consumed by package B):

| Module | Public type | Constructor |
|---|---|---|
| `gitacl-identity-dev` | `Dev` | `Dev::new() -> Dev` |
| `gitacl-identity-oidc` | `Oidc`, `OidcConfig` | `Oidc::from_env() -> anyhow::Result<Oidc>` |
| `gitacl-tenant-single` | `SingleTenantResolver<U>` | `SingleTenantResolver::from_env(upstream: U) -> anyhow::Result<Self>` |
| `gitacl-upstream-github` | `GithubToken` | `GithubToken::from_env() -> anyhow::Result<Self>` |
| `gitacl-upstream-local-git` | `LocalGit` | `LocalGit::from_env() -> anyhow::Result<Self>` |
| `gitacl-policy-josh` | `JoshPolicy` | `JoshPolicy::new(state_dir: PathBuf, http: reqwest::Client) -> Self` |

`main.rs` of `git-acl-gateway` stays the only place that chooses the modules of the OSS image, with two delegation `enum`s: `AnyIdentity { Dev, Oidc }` and `AnyUpstream { Github, LocalGit }`.

### 2.3 Path validation (first step, before any call)

The raw HTTP path, **not decoded**, must have the form `/<repo_path>.git<suffix>`.

| Element | Rule |
|---|---|
| Suffix | exactly `/info/refs`, `/git-upload-pack` or `/git-receive-pack` |
| `repo_path` | 1 to 4 segments separated by `/`, 255 bytes at most |
| Segment | `^[A-Za-z0-9._-]{1,100}$`, different from `.` and `..`, does not start with `-`, does not end with `.git` |
| Forbidden everywhere | `%`, `@`, `:`, `~`, `\`, space, `//`, any byte outside printable ASCII |

- `@`, `:` and `~` are the characters of josh's syntax (`repo.git@<commit>:<filter>.git`, `/~/graphql/`). Refusing them here prevents any filter injection.
- A non-conforming path receives `404` right away, before identification. This response depends on no state, so it reveals nothing.
- Case is preserved. `tenant-single` compares as is with `GITACL_REPO`. `tenant-saas` additionally requires exactly two segments, `owner` matching `^[a-z0-9][a-z0-9_-]{0,38}$` after lowercasing, and lowercases everything.
- `JoshPolicy` stores its local copy of the rules in `<state_dir>/acl/<tenant.id>/<repo>.git`. The validation above makes this path safe.

### 2.4 HTTP processing chain

```text
0. Fixed routes        GET /healthz, GET /ready, GET /.well-known/oauth-protected-resource
1. Path                RepoPath::parse + route (method, suffix, service parameter)     → 404 if invalid
2. Identity            Basic header absent → 401; IdentityProvider::identify           → 401 / 503
3. Tenant              TenantResolver::resolve(target, &identity)                      → 404 / 503
4. josh                JoshRuntime::lease(&tenant, op); hardening checked              → 503
5. Permissions         AclStore: head H, rules at H, view of the person                → 403 / 503
6. Relay               read: @H<filter>.git; push: checks then write                   → 200
```

**Table of responses.** All carry `Cache-Control: no-store, private` and `Vary: Authorization`.

| Case | Code | Headers and body |
|---|---|---|
| Invalid path or unknown route | 404 | `git-acl: introuvable` ("not found") |
| No `Authorization: Basic` header | 401 | `WWW-Authenticate: Basic realm="git-acl"` |
| Token refused | 401 | identical to the previous case, byte for byte |
| Identity provider unreachable | 503 | without `WWW-Authenticate` |
| Unknown repository, of another organization, disabled, or suspended installation | 404 | `git-acl: dépôt introuvable ou accès refusé` ("repository not found or access denied"), identical in all four cases |
| Control plane unreachable | 503 | `git-acl: service indisponible` ("service unavailable") |
| Pool saturated | 503 | `Retry-After: 5` |
| josh not hardened | 503 | then stop of the process (code 2), as today |
| Upstream refuses the read (401 or 403 received from josh) | 502 | never relayed as 401: `git` would erase the user's token |
| Person without any right in this repository | 403 | unchanged |

**Visible change in single-tenant:** a request **without credentials** to a well-formed path that is not the served repository receives `401` instead of `404`. With valid credentials, it still receives `404` (scenario L13 unchanged).

**Lifetime of the lease.** For a clone, the response body is transmitted after the handler returns. The `RepoSession` is therefore moved into the body stream and dropped at the end of the transmission. For a push, it lives until the final response.

**Hardening.** `check_josh` takes a `&RepoSession` and writes into `session.josh.hardening`. With `StaticJosh`, the current background task (one probe per second until verification) uses `tenants.probe()`. With `JoshPool`, the probe runs at the first use of each process, before serving.

**`/ready`** answers 200 if: `identity.is_ready()`, `josh.is_ready()`, and `tenants.probe()` succeeds. If `probe()` returns a fixed repository, the gateway additionally checks, as today, the hardening and the reading of the rules at the head.

**Discovery.** `GET /.well-known/oauth-protected-resource` calls `identity.discovery(origin)`. The origin is `PUBLIC_URL`, otherwise it is deduced from `Host` and `X-Forwarded-Proto`. The corresponding code leaves `proxy.rs` for `identity-oidc`.

### 2.5 Extended identity contract

**`identity-dev`**: `person` = Basic user name (same checks as today), `external_subject` = the same string.

**`identity-oidc`**: same checks as today, plus two changes.

1. `struct Claims` gains `sub: String`. `external_subject` = `sub`. An empty `sub`, one of more than 255 bytes or with a control character gives `Refused`.
2. New variable `OIDC_USER_CLAIM`:

| Value | `person` |
|---|---|
| absent or `email` (default) | part before `@` of the verified address, in lowercase, made a valid identifier by `person_id_from_email_local` (`asauvage2+qa` → `asauvage2-qa`, issue #187); never refused |
| any other name, for example `preferred_username` | value of this claim, in lowercase |

With another claim, the result must pass `is_person_id`, otherwise `Refused`. The checks on `email`, `email_verified`, `hd` and `ORG_DOMAIN` remain mandatory only if the chosen claim is `email` or if `ORG_DOMAIN` is defined.

**Verified compatibility with the `gfct` client** (`cli/`) and the Clerk instance `https://glorious-leech-9328.clerk.accounts.dev`:

| Point | Finding |
|---|---|
| Token sent | Clerk's OAuth identity token, obtained by `gfct auth login`, without token template |
| `aud` (audience) | the client identifier of `gfct`, already added automatically to the accepted audiences by `OIDC_CLI_CLIENT_ID` |
| `sub` | the Clerk identifier `user_…`, exactly what `USER_RE` expects in `web/lib/repo-token.ts` |
| `email`, `email_verified` | present with the scopes `openid email profile` that `gfct` already requests |
| Claims advertised by Clerk | `aud`, `email`, `email_verified`, `exp`, `iat`, `iss`, `sub`, `preferred_username`, `org_id` |
| `cli/` | no change needed. `--url` accepts the address of a repository and keeps only its origin |

**SaaS gateway settings:**

| Variable | Value |
|---|---|
| `IDENTITY_PROVIDER` | `oidc` |
| `OIDC_ISSUER` | `https://glorious-leech-9328.clerk.accounts.dev` (development instance); the production instance will have its own address |
| `OIDC_CLI_CLIENT_ID` | identifier of the Clerk OAuth application used by `gfct` |
| `OIDC_ORG_ID` | **not defined**. Organization membership is checked per repository, by `web` |
| `ORG_DOMAIN`, `OIDC_AUDIENCES` | not defined |
| `PUBLIC_URL` | `https://git.gitfacet.com` (`https://git-staging.gitfacet.com` in preproduction) |

**Known risk (superseded by ADR-013 and ADR-015).** Rights now follow the directory entry bound to the account's (`iss`, `sub`) or exact verified email, so the derived `person` is only a readable name: two addresses giving the same one never share rights. Original text: with `OIDC_USER_CLAIM=email`, two members of the same organization whose addresses have the same part before `@` (`alice@a.com` and `alice@b.com`) are the same `person` in the permission files. The risk is limited to the inside of an organization, whose administrator invites the members themselves. `OIDC_USER_CLAIM=preferred_username` removes it if user names are enabled in Clerk. See open point O1 (§6).

**Clerk token template `git-acl`.** It is no longer used: it only fed the `/git-token` page, removed (§4.6). If it is kept for another use, it must carry `aud`, `email`, `email_verified`; `sub` is added automatically by Clerk.

### 2.6 Modules of the OSS image

| Module | Role | Variables read |
|---|---|---|
| `tenant-single` | a single repository, workspace `default`. `resolve` returns `Unknown` if the path differs from the configured repository, otherwise calls `upstream.access()` | `GITACL_REPO` (fallback `GITHUB_REPO`), `GITACL_BRANCH` |
| `upstream-github` | fixed service token, `Basic` header with the user `x-access-token` by default | `GITACL_UPSTREAM_TOKEN` (fallback `GITHUB_TOKEN`), `GITACL_UPSTREAM_USER` |
| `upstream-local-git` | local Git server of the suites: optional credentials, no GitHub default | `GITACL_UPSTREAM_USER`, `GITACL_UPSTREAM_TOKEN` |
| `identity-dev`, `identity-oidc` | §2.5 | `IDENTITY_PROVIDER`, `OIDC_*`, `ORG_DOMAIN` |
| `policy-josh` | `JoshPolicy` (former `JoshSource`): head through josh's GraphQL API, rules through `git fetch` of the permissions view | none (everything comes from `RepoSession`) |
| `StaticJosh` (in `gateway`) | a fixed josh | `GITACL_JOSH_URL` (default `http://127.0.0.1:8000`), `GITACL_JOSH_DIR` |
| `JoshPool` | managed josh process, one worker by default | `JOSH_POOL_*`, `JOSH_PROXY_BIN`, `JOSH_REMOTE` |

New variable `UPSTREAM_BACKEND`: `github` (default) or `local-git`. The suites (`tests/e2e/core/lib.sh`, `run-oidc-e2e.sh`) switch to `local-git`. The current startup error messages are kept word for word, in particular `GITACL_REPO (ou GITHUB_REPO) est obligatoire` ("GITACL_REPO (or GITHUB_REPO) is mandatory"), which `tests/ci/verify-dist-and-workflows.sh` looks for.

### 2.7 #16 — Automatic maintenance of the pack files

**Component:** `gitacl_core::maintenance::PackMaintenance`, written by package A, used by `StaticJosh` (package A) and by `JoshPool` (package B).

```rust
pub struct MaintenanceConfig {
    pub soft_packs: usize,                    // GITACL_REPACK_SOFT_PACKS, default 20
    pub hard_packs: usize,                    // GITACL_REPACK_HARD_PACKS, default 28
    pub repack_timeout: std::time::Duration,  // GITACL_REPACK_TIMEOUT_SECS, default 120
    pub gate_timeout: std::time::Duration,    // maximum wait of an operation, 30 s
    pub git_bin: std::path::PathBuf,          // GITACL_GIT_BIN, default "git"
}
impl MaintenanceConfig { pub fn from_env() -> anyhow::Result<Self>; }

pub struct PackMaintenance { /* one readers/writer lock per workspace */ }
pub struct OpGuard { /* shared for Write, simple counter for Read */ }
pub struct ExclusiveGuard { /* writer side of the lock */ }
pub struct Busy;
pub struct RepackReport { pub packs_before: usize, pub packs_after: usize, pub duration: std::time::Duration }

impl PackMaintenance {
    pub fn new(cfg: MaintenanceConfig) -> Arc<Self>;
    /// Start of an operation on the josh of `workspace_id`, whose local folder is `josh_dir`.
    pub async fn enter(self: &Arc<Self>, workspace_id: &str, josh_dir: &Path, op: JoshOp)
        -> Result<OpGuard, Busy>;
    /// Exclusivity on the workspace, to stop its josh or delete its folder.
    pub async fn exclusive(self: &Arc<Self>, workspace_id: &str) -> ExclusiveGuard;
    /// Counts the packs and repacks if the threshold is reached. Called at the end of each operation.
    pub async fn maintain(self: &Arc<Self>, workspace_id: &str, josh_dir: &Path)
        -> anyhow::Result<Option<RepackReport>>;
    pub fn forget(&self, workspace_id: &str);
}
```

**Exact command**, the one verified in [`tests/phase0/README.md`](../../tests/phase0/README.md) (scenarios 19 and 20), run with the same user as josh:

```text
GIT_ALTERNATE_OBJECT_DIRECTORIES=<josh_dir>/mirror/objects \
  git -C <josh_dir>/overlay repack -d -n -l --cruft --no-write-bitmap-index -q
```

- `<josh_dir>` is the folder passed to `josh-proxy --local`.
- The environment variable declares josh's mirror repository as an object store; without it, a repack during a request sometimes fails.
- `git repack -a -d` without `--cruft` is forbidden: the internal repository has no branch, its objects would be deleted. A unit test checks that the built command line contains `--cruft` and does not contain `-a`.
- josh keeps its `--gc` option (repack at startup then every 60 minutes). It is not enough on its own: about 16 pushes exceed the limit between two passes.

**Strategy when a josh is active.** The repack is done hot, without stopping josh. Rules:

| No. | Rule |
|---|---|
| 1 | **Counting.** At the end of each operation (drop of the lease), `maintain` counts the `.pack` files of `<josh_dir>/overlay/objects/pack`. The client does not wait for this count. |
| 2 | **Soft threshold (20).** A repack is scheduled. Only one at a time per workspace. |
| 3 | **Exclusion of pushes.** Each push holds the lock in shared mode during all its processing. The repack takes the exclusive mode: it waits for the end of the pushes in progress, and the following pushes wait for the end of the repack. |
| 4 | **Reads not blocked.** Clones, fetches and rule reads do not take the lock. This is the case verified in phase 0. |
| 5 | **Hard threshold (28).** Any new operation on this workspace, reads included, waits for the end of the repack, 30 s at most, then receives `503` with `Retry-After: 5`. The margin between 28 and 32 covers the operations already in progress. |
| 6 | **Failure or overrun of 120 s.** The `git` process is killed, the lock released, an `ALERTE entretien` ("maintenance ALERT") line written. New attempt at the earliest 30 s later. No fallback to another command. |
| 7 | **Life cycle.** Stopping a josh or deleting its folder requires `exclusive()` and no lease in progress. A repack therefore never runs on a folder being deleted. |
| 8 | **Other workspaces.** One lock per workspace: the repack of A delays no operation of B. |
| 9 | **Log.** One line per repack: workspace, packs before, packs after, duration. |

**Where it is active:**

| Assembly | Folder | Maintenance |
|---|---|---|
| All-in-one OSS image | `entrypoint.sh` exports `GITACL_JOSH_DIR="$josh_dir"` | yes |
| "Composed" OSS image or suites (josh in another container) | `GITACL_JOSH_DIR` absent | no; warning at startup; `josh_repack` of `tests/e2e/core/lib.sh` stays |
| SaaS image | `<JOSH_POOL_CACHE_DIR>/<workspace_id>` | yes, per workspace |

**Mirror repository.** Only `overlay` is concerned by the 32-pack limit according to phase 0. Package A measures during the endurance test the number of packs of `<josh_dir>/mirror`; if it exceeds 20, it reports it without inventing an unverified command.

**Endurance test** (`tests/e2e/run-endurance.sh`, package A): all-in-one OSS image in front of the local upstream of the suites, 45 pushes and 45 clones in a row. Expected: all succeed, never more than 28 packs, at least one repack in the log, no occurrence of `slotmap`.

### 2.8 #23 — Upstream refusal: permissions or conflict

**Finding.** Today any failure of the write to the upstream gives the client `amont : le dépôt amont a refusé l'écriture : réessayez après git pull --rebase` ("upstream: the upstream repository refused the write: retry after git pull --rebase"), even when the service token is read-only.

**Classification**, pure function in `acl::push_policy`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpstreamFailure { Conflict, Denied, Rejected, Unknown }

/// `stderr`: error output of the `git push` to josh. `head_moved`: the head changed during the push.
pub fn classify_upstream_failure(stderr: &str, head_moved: bool) -> UpstreamFailure;

pub const UPSTREAM_DENIED: &str = // "the gateway is not allowed to write to the upstream repository: notify the administrator, retrying will not change anything"
    "la passerelle n'a pas le droit d'écrire dans le dépôt amont : prévenez l'administrateur, réessayer n'y changera rien";
pub const UPSTREAM_REJECTED: &str = // "the upstream repository rejected this push by one of its rules (protected branch, required check): notify the administrator"
    "le dépôt amont a rejeté ce push par une de ses règles (branche protégée, contrôle obligatoire) : prévenez l'administrateur";
// Code::Amont.explanation() becomes ("the upstream repository did not record the write: retry, then notify the administrator if the failure persists"):
//   "le dépôt amont n'a pas enregistré l'écriture : réessayez, puis prévenez l'administrateur si l'échec persiste"
// MAIN_MOVED is unchanged.
```

Rules, in this order, on `stderr` converted to lowercase:

| Order | Condition | Result | Explanation sent to the client |
|---|---|---|---|
| 1 | `head_moved` | `Conflict` | `MAIN_MOVED` (`… faites git pull --rebase puis poussez à nouveau`, "do git pull --rebase then push again") |
| 2 | contains `write access to repository not granted`, `permission denied`, `permission to … denied`, `authentication failed`, `invalid username or password`, `bad credentials`, `resource not accessible by integration`, `returned error: 401`, `returned error: 403` | `Denied` | `UPSTREAM_DENIED` |
| 3 | contains `non-fast-forward`, `fetch first`, `stale info`, `cannot lock ref` | `Conflict` | `MAIN_MOVED` |
| 4 | contains `protected branch`, `gh006`, `gh013`, `repository rule violations`, `refusing to allow`, `hook declined`, `push declined` | `Rejected` | `UPSTREAM_REJECTED` |
| 5 | otherwise | `Unknown` | default explanation of `Code::Amont` |

**What the client sees.** Always a single line `git-acl: refusé : refs/heads/main : amont : <explanation>`. The code stays `amont` in all four cases. The upstream's text is never relayed.

**What the operator sees.** A log line with the workspace, the repository and `cause=conflit|droits|rejet|inconnu` (conflict, permissions, rejection, unknown). For `droits`, the level is `error` and the message starts with `ALERTE configuration amont` ("upstream configuration ALERT"). The raw output of `git` only appears at `debug` level, after masking the credentials in the addresses (`://…@`) and any `Authorization` header.

**Effect in SaaS.** On `Denied`, and on any `401`/`403` received from josh during a read, the gateway calls `tenants.upstream_denied(&tenant)`: the cached token is forgotten and the next request asks for a new one.

**Compatibility of the suites.** R5 (the upstream hook writes `Write access to repository not granted: …`) falls into `Denied`: the output still contains `git-acl: refusé : refs/heads/main : amont :` and no leak. C12 and X15 look for `refusé : refs/heads/main : amont` and stay green. Package A adds to R5 the check that the output does not contain `pull --rebase`.

### 2.9 #17 — Scenario catalog

**Reference truth:** `tests/e2e/core/lib.sh::seed_all` builds the variant through `seed_build "$WORK/seed-sans-all" $'version: 2\ngrants: {}' ""`. The empty third argument also removes the line `"@all": read` from `rh/.permissions`.

**Fix of `tests/e2e/SCENARIOS.md`**, without touching `run-core.sh`:

| Current line | Fix |
|---|---|
| §2.1, lines `prestataire` and `fantome`: "variante sans `@all` à la racine" (variant without `@all` at the root) | "variante sans `@all`" (variant without `@all`) |
| §2.3, box "Variante sans `@all` à la racine (`/.permissions` avec `grants: {}` …)" | "Variante sans `@all` : `/.permissions` avec `grants: {}` **et** `rh/.permissions` sans la ligne `"@all": read`, utilisée uniquement par L03, L08, A05 (`reset_depot sans-all`)" (variant without `@all`: `/.permissions` with `grants: {}` **and** `rh/.permissions` without the line `"@all": read`, used only by L03, L08, A05); the table of expected permissions of the variant is recomputed with these two files |
| L03, L08, A05 | the mention "(variante sans @all)" stays; the expected results do not change |

Criterion: `grep -c 'sans `@all` à la racine' tests/e2e/SCENARIOS.md` returns 0, and the comment of `lib.sh` (line 110) is aligned on the same wording.

### 2.10 Migration order of package A

| Milestone | Content | Verification |
|---|---|---|
| A1 | `server/Cargo.toml` with the patterns `crates/*` and `modules/*`; complete `gitacl-core` (§2.2, §2.7); empty skeletons of `modules/josh-pool`, `modules/tenant-saas`, `crates/saas`; `Cargo.lock` | `cargo build --locked --workspace` |
| A2 | Generic `gitacl_gateway` library (`Gateway`, `serve`, `StaticJosh`), new order of the chain (§2.4) | `cargo test --locked` |
| A3 | Modules `identity-*`, `policy-josh`, `tenant-single`, `upstream-*`; assembly `main.rs`; Cargo features | suites `run-core.sh` and `run-oidc-e2e.sh` |
| A4 | #16 (wiring in `StaticJosh`, `entrypoint.sh`, endurance test), #23, #17 | §2.7, §2.8, §2.9 |
| A5 | `dist/assemble.sh` copies `server/modules`; move of `examples/company-repo/` to `server/crates/acl/tests/fixtures/company-repo/`; documentation, ADR-007, `ci.yml` | `dist-docker-build` job |

Package B starts on A1 for its two modules, and on A2 for its binary.

---

## 3. Part 2 — `tenant-saas` and `JoshPool` (#15)

### 3.1 `ClerkSaasResolver` (`gitacl-tenant-saas`)

Implements `TenantResolver`. Name: `saas`.

**Configuration:**

| Variable | Default | Rule |
|---|---|---|
| `GITFACET_CONTROL_URL` | mandatory | origin of `web`, e.g. `http://web.railway.internal:3000`. `https` required, except a host in `.railway.internal`, a local host, or `GITFACET_CONTROL_ALLOW_HTTP=1` |
| `INTERNAL_API_SECRET` | mandatory | 32 characters at least, otherwise refusal to start |
| `INTERNAL_API_SIGNING_REQUIRED` | 1 | Require HMAC-SHA256 request signatures with a +/-60 second timestamp window. Set to `0` only during a gateway rollout. |
| `GITFACET_MEMBERSHIP_TTL_SECS` | 60 | 1 to 300 |
| `GITFACET_TOKEN_TTL_SECS` | 2700 (45 min) | 60 to 2700 |
| `GITFACET_CONTROL_TIMEOUT_MS` | 3000 | a single retry on network error |

**Algorithm of `resolve(target, identity)`:**

1. Normalize the repository (§2.3: two segments, lowercase). Failure → `Unknown`, without network call.
2. `identity.external_subject` must match `^user_[A-Za-z0-9]+$`. Otherwise → `Unknown`, without network call.
3. Look up `(external_subject, repo)` in the membership cache. Fresh negative entry → `Unknown`.
4. Fresh positive entry: look up `(workspace_id, repo)` in the token cache. Fresh token → `Resolution`, without network call.
5. Otherwise, `POST /api/internal/repo-token` (§4.5), then update of both caches.

**The two caches, in memory only:**

| Cache | Key | Value | Lifetime | Maximum size |
|---|---|---|---|---|
| Memberships | `(external_subject, repo)` | `workspace_id`, branch, or "refused" | 60 s (positive), 10 s (negative) | 10,000 |
| Upstream tokens | `(workspace_id, repo)` | ready `Authorization` header, expiry | the shorter of 45 min and `expires_at` minus 5 min | 2,000 |

- The token cache is only consulted after a fresh positive membership. A cached token therefore never gives access to someone whose membership has not been rechecked for more than 60 s.
- **Revocation delay: 60 s at most** for ordinary membership changes. Installation uninstall,
  detachment and repository removal also issue an immediate signed purge to the native
  `FacetEngine` gateway.
- `upstream_denied(tenant)` removes the entry `(workspace_id, repo)` from the token cache and marks that the next call will carry `"refresh": true`.
- No token is written on disk nor in the log. The internal type of the token implements neither `Debug` nor `Display`.
- Two simultaneous requests for the same key share a single network call.

**`probe()`**: `GET {GITFACET_CONTROL_URL}/api/health`. 200 → `Ok(None)`. Otherwise `Err(Unavailable)`.

**Mapping of the responses of `web`:**

| Response of `web` | Result |
|---|---|
| 200 | `Resolution` (after validation of `workspace_id`, `repo` identical to the request, valid `branch`) |
| 403 | `Unknown` + negative entry |
| 400 | `Unknown` + `error` line in the log (gateway defect) |
| 401 | `Unavailable` + `ALERTE` (inconsistent shared secret) |
| 503, timeout exceeded, network error, unreadable response | `Unavailable` |

### 3.2 `JoshPool` (`gitacl-josh-pool`)

Implements `JoshRuntime`. Name: `pool`. One `josh-proxy` process per active workspace.

**Configuration:**

| Variable | Default | Role |
|---|---|---|
| `JOSH_POOL_MAX_WORKERS` | 1 | maximum number of simultaneous josh processes (1 to 64). The SaaS image sets 4 |
| `JOSH_POOL_CACHE_DIR` | `/cache/josh` | root; one `<workspace_id>` subfolder per workspace |
| `JOSH_POOL_IDLE_SECS` | 600 | idle duration before stopping a process |
| `JOSH_POOL_BASE_PORT` | 18000 | slot `i` listens on `127.0.0.1:<base + i>` |
| `JOSH_POOL_DISK_HIGH_PCT` | 80 | threshold that triggers the disk cleanup |
| `JOSH_POOL_DISK_LOW_PCT` | 60 | threshold that stops the cleanup |
| `JOSH_POOL_DISK_CRITICAL_PCT` | 95 | beyond it, refusal to create a new folder |
| `JOSH_POOL_SPAWN_TIMEOUT_SECS` | 30 | startup delay of a process |
| `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` | 20 | maximum wait for a free slot |
| `JOSH_POOL_STOP_GRACE_SECS` | 10 | delay between the requested stop and the forced stop |
| `JOSH_PROXY_BIN` | `/usr/bin/josh-proxy` | launched binary |
| `JOSH_REMOTE` | `https://github.com` | upstream passed to `--remote` |

**Launching a process:**

```text
<JOSH_PROXY_BIN> --local <cache_dir>/<workspace_id> --remote <JOSH_REMOTE> --port <base + slot> --gc
```

- Environment cleared then rebuilt: `PATH`, `HOME`, `RUST_LOG`, and the three current hardening settings of `entrypoint.sh` (`GIT_CONFIG_COUNT=3`, `uploadpack.allowAnySHA1InWant`, `allowReachableSHA1InWant`, `allowTipSHA1InWant` set to `false`). No secret.
- The process is launched in its own group, so that the stop also reaches the `git` processes it launched.
- Before the launch, the pool checks that the slot's port is free. Port in use → `ALERTE`, slot set aside, next slot.
- Ready = the port accepts a connection. The hardening is checked by the gateway at the first use (§2.4).

**States of a process:** `Starting → Ready → Stopping → (free slot)`.

**Algorithm of `lease(tenant, op)`:**

1. Validate `tenant.id` (`^[a-z0-9][a-z0-9-]{0,63}$`). Otherwise `Unavailable`.
2. `Ready` process for this workspace: usage counter +1, last-use date updated.
3. Process `Starting`: wait for the end of this startup, then step 2. A single startup per workspace.
4. No process: take a free slot and start, outside any global lock.
5. No free slot: choose the `Ready` process without usage in progress that was least recently used, stop it, take back its slot.
6. All busy: wait for a release during `JOSH_POOL_ACQUIRE_TIMEOUT_SECS`, then `Busy`.
7. Call `maintenance.enter(id, folder, op)` (§2.7). `Busy` propagates.
8. Return a `JoshLease` whose drop decrements the counter, updates the last-use date on disk (file `<folder>/.gitfacet-last-used`) and triggers `maintenance.maintain`.

**Stopping a process** (inactivity, slot takeover, disk cleanup, service stop): exclusivity `maintenance.exclusive(id)`, usage counter at zero, stop signal to the group, wait of `JOSH_POOL_STOP_GRACE_SECS`, forced stop if needed. The folder stays on disk: the next startup restarts from the cache.

**Stop on inactivity.** A task runs every 30 s and stops any process without usage for `JOSH_POOL_IDLE_SECS`. An idle workspace then no longer consumes memory.

**Disk cleanup.** A task measures every 60 s the usage of the volume that carries `JOSH_POOL_CACHE_DIR`.

1. Usage above the high threshold: list the workspace folders, from the least recently used to the most recent (date of the `.gitfacet-last-used` file).
2. Ignore those that have a usage in progress.
3. For each one: stop its process if it exists, under exclusivity rename the folder to `.trash-<id>-<timestamp>`, then delete it in the background.
4. Stop as soon as the usage goes below the low threshold.
5. Above the critical threshold, any request for a workspace **without an existing folder** receives `Unavailable` and an `ALERTE` is written.

The disk measurement goes through a small internal interface (`DiskProbe`) in order to simulate a full disk in the unit tests.

**At service startup:** delete the `.trash-*` folders, ignore with a warning any folder whose name is not a valid identifier.

**`is_ready()`**: the root folder is writable, `JOSH_PROXY_BIN` is executable, the disk usage is below the critical threshold. No process needs to be running.

**Residual risk.** `josh-proxy` has no option to choose its listening address: it listens on all the interfaces of the container. On Railway, only the gateway's port is published on the Internet, but the other services of the same project can reach josh's ports over the private network. See open point O4.

### 3.3 Isolation of the caches

| Cache | Key | Bound | Lifetime | On disk |
|---|---|---|---|---|
| Rules and views (`AclStore`) | `(workspace, repository, commit)` | current sizes, global | none (a commit does not change) | no |
| Advertisements (`announced`) | `(workspace, repository, person, …)` | 4096 | 300 s | no |
| Local copy of the rules (`JoshPolicy`) | folder `<state_dir>/acl/<workspace>/<repository>.git` | — | lifetime of the container | yes, temporary folder |
| Memberships | `(subject, repository)` | 10,000 | 60 s / 10 s | no |
| Upstream tokens | `(workspace, repository)` | 2,000 | 45 min at most | **never** |
| Public keys of the identity provider | issuer | one per issuer | reload on unknown key | no |
| josh cache | folder `<cache_dir>/<workspace>` | disk thresholds | until cleanup | yes, volume |
| HTTP responses | — | — | `no-store, private` + `Vary: Authorization` | — |

Two workspaces cannot share a repository: `workspace_repos.github_repo` is unique.

### 3.4 SaaS binary and image

**`server/crates/saas/src/main.rs`** assembles: `ClerkSaasResolver` + `Oidc` (or `Dev` with the `identity-dev` feature) + `JoshPolicy` + `JoshPool`, then calls `gitacl_gateway::serve`.

- `IDENTITY_PROVIDER=dev` without the `identity-dev` feature → stop with `module absent de cette image : identity-dev` ("module absent from this image").
- `OIDC_ORG_ID` defined → stop with a message explaining that it must stay empty in SaaS.

**`dist/Dockerfile.saas`** (context: root of the repository): same pinned base images as `dist/Dockerfile` (Rust for the build, `joshproject/josh-proxy` for runtime), `CARGO_FEATURES` argument empty by default, entry point `dist/saas/entrypoint.sh`.

**`dist/saas/entrypoint.sh`**: does not launch josh. It prepares the volume then launches `gitfacet-saas`. Railway volumes are mounted with the `root` account: the script starts as `root`, gives `/cache/josh` to the `git` user, then drops its privileges before launching the binary. If josh's image offers no tool to drop privileges, package B installs one in the image and reports it.

### 3.5 Health

| Route | OSS image | SaaS image |
|---|---|---|
| `/healthz` | 200 if the process answers | same |
| `/ready` | josh hardened + identity ready + rules readable at the head | identity ready + `web` answers on `/api/health` + pool ready (§3.2) |

### 3.6 Railway topology

| Service | Image | Public domain | Storage | Health check |
|---|---|---|---|---|
| `gateway` | `dist/Dockerfile.saas` | `git.gitfacet.com` (preproduction: `git-staging.gitfacet.com`) | volume mounted on `/cache/josh` | `/ready` |
| `web` | `web/Dockerfile` | `gitfacet.com` (preproduction: `staging.gitfacet.com`) | none | `/api/health` |
| Postgres | managed by Railway | none | managed | — |

- `gateway` calls `web` through `http://web.railway.internal:3000`. `web` must listen on `::` (Railway's private network is IPv6).
- `gateway` stays at a single instance: a Railway volume cannot be shared.
- `DATABASE_URL` is given only to `web`. `INTERNAL_API_SECRET` is given to both, with the same value.
- Preproduction and production are two distinct Railway environments, each with its own GitHub App (§4.3.1) and its own secrets.
- The continuous deployment files of the SaaS fall under #13, outside the three packages.

### 3.7 Integration step after merging packages A and B

Completed in the Option A amendment recorded by [ADR-014](../adr/ADR-014-josh-pool-oss.md). When
`GITACL_JOSH_URL` is absent, `git-acl-gateway` uses `JoshPool` with one worker by default and the
entrypoint replaces itself with the gateway. An explicit URL preserves `StaticJosh` for composed
mode. The public export includes the generic pool while excluding the SaaS resolver and binary.

---

## 4. Part 3 — `web/` control plane, Postgres and GitHub App

### 4.1 Postgres: from Neon to `pg`

- Remove `@neondatabase/serverless`, add `pg` (and `@types/pg` in development).
- `web/lib/server/db.ts` exposes a single connection pool per process (`max: 5`, connection timeout 5 s, idle connections closed after 30 s) and two functions: `query(text, params)` and `withTransaction(fn)`.
- Encryption of the connection is set in `DATABASE_URL` (`?sslmode=require` for a public address, nothing for the private address `postgres.railway.internal`).
- Every query uses parameters (`$1`, `$2`…), never concatenation.

**Migration runner `web/db/migrate.mjs`** (plain JavaScript, only dependency: `pg`):

1. Takes a Postgres session lock (`pg_advisory_lock`) so that two containers do not migrate at the same time.
2. Creates if needed the table `schema_migrations (version text PRIMARY KEY, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`.
3. Reads `web/db/migrations/*.sql` in name order.
4. File already applied: compares the SHA-256 checksum. Different → stop with an error, nothing is modified.
5. New file: runs it in a transaction with the insertion into `schema_migrations`.
6. Exit code 0 if everything is up to date, non-zero otherwise.

Launch: at container startup (`node db/migrate.mjs && node server.js`), can be disabled through `GITFACET_MIGRATE_ON_START=0`, and by hand through `npm run migrate`. `0001_workspaces.sql` is not modified (it is already replayable).

### 4.2 Schema: `web/db/migrations/0002_github_installations.sql`

```sql
-- 0002: installations of the GitHub App and attachment of the repositories.
-- Replayable. The runner executes it in a transaction.

-- 1. workspaces: one row per Clerk organization (table created in 0001).
ALTER TABLE workspaces
  ADD COLUMN IF NOT EXISTS updated_at timestamptz NOT NULL DEFAULT now();

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspaces_id_org_key') THEN
    ALTER TABLE workspaces ADD CONSTRAINT workspaces_id_org_key UNIQUE (id, clerk_org_id);
  END IF;
END $$;

-- 2. github_installations: an installation of the GitHub App on a GitHub account,
--    attached to a single Clerk organization.
CREATE TABLE IF NOT EXISTS github_installations (
  installation_id           bigint PRIMARY KEY CHECK (installation_id > 0),
  workspace_id              uuid   NOT NULL,
  clerk_org_id              text   NOT NULL,
  account_id                bigint NOT NULL,
  account_login             text   NOT NULL
    CHECK (account_login = lower(account_login) AND account_login ~ '^[a-z0-9][a-z0-9_-]{0,38}$'),
  account_type              text   NOT NULL CHECK (account_type IN ('Organization', 'User')),
  repository_selection      text   NOT NULL CHECK (repository_selection IN ('all', 'selected')),
  html_url                  text   NOT NULL,
  installed_by_user_id      text   NOT NULL CHECK (installed_by_user_id ~ '^user_[A-Za-z0-9]+$'),
  installed_by_github_id    bigint NOT NULL,
  installed_by_github_login text   NOT NULL,
  status                    text   NOT NULL DEFAULT 'active'
    CHECK (status IN ('active', 'suspended', 'deleted')),
  last_synced_at            timestamptz,
  last_sync_error           text,
  created_at                timestamptz NOT NULL DEFAULT now(),
  updated_at                timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT github_installations_workspace_fk
    FOREIGN KEY (workspace_id, clerk_org_id)
    REFERENCES workspaces (id, clerk_org_id) ON DELETE CASCADE,
  CONSTRAINT github_installations_id_workspace_key UNIQUE (installation_id, workspace_id)
);

CREATE INDEX IF NOT EXISTS github_installations_workspace_idx
  ON github_installations (workspace_id);

-- A GitHub account has only one live installation of the application.
CREATE UNIQUE INDEX IF NOT EXISTS github_installations_account_live_key
  ON github_installations (account_id) WHERE status <> 'deleted';

-- 3. workspace_repos: a GitHub repository exposed by GitFacet (table created in 0001).
ALTER TABLE workspace_repos
  ADD COLUMN IF NOT EXISTS github_repo_id bigint,
  ADD COLUMN IF NOT EXISTS default_branch text    NOT NULL DEFAULT 'main',
  ADD COLUMN IF NOT EXISTS private        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS enabled        boolean NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS updated_at     timestamptz NOT NULL DEFAULT now();

-- Rows from before the GitHub App have no known installation: they are disabled, without being deleted.
UPDATE workspace_repos r
   SET enabled = false, github_app_installation_id = NULL
 WHERE NOT EXISTS (SELECT 1 FROM github_installations i
                    WHERE i.installation_id = r.github_app_installation_id);

DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_branch_check') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_branch_check
      CHECK (default_branch ~ '^[A-Za-z0-9][A-Za-z0-9._/-]{0,254}$' AND default_branch !~ '\.\.');
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'workspace_repos_installation_fk') THEN
    ALTER TABLE workspace_repos ADD CONSTRAINT workspace_repos_installation_fk
      FOREIGN KEY (github_app_installation_id, workspace_id)
      REFERENCES github_installations (installation_id, workspace_id) ON DELETE CASCADE;
  END IF;
END $$;

CREATE UNIQUE INDEX IF NOT EXISTS workspace_repos_github_repo_id_key
  ON workspace_repos (github_repo_id) WHERE github_repo_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS workspace_repos_installation_idx
  ON workspace_repos (github_app_installation_id);

-- 4. Webhook deliveries already processed (GitHub may resend the same one).
CREATE TABLE IF NOT EXISTS github_webhook_deliveries (
  delivery_id     text PRIMARY KEY,
  event           text NOT NULL,
  action          text,
  installation_id bigint,
  received_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS github_webhook_deliveries_received_idx
  ON github_webhook_deliveries (received_at);
```

**Guarantees carried by the schema:**

| Guarantee | Constraint |
|---|---|
| One Clerk organization = one workspace | `workspaces.clerk_org_id UNIQUE` (0001) |
| A GitHub repository belongs to only one workspace | `workspace_repos.github_repo UNIQUE` (0001) |
| An installation belongs to only one Clerk organization | primary key `installation_id` |
| `clerk_org_id` of the installation = that of its workspace | two-column foreign key |
| A repository and its installation are in the same workspace | two-column foreign key |
| A renamed repository is recognized | unique `github_repo_id` |

**Write rules:**

- Installation deleted on GitHub: `status = 'deleted'`, the row is kept for history, its `workspace_repos` rows are deleted (the repository name becomes free again).
- Repository removed from the installation: its row is deleted.
- `enabled` is `true` at creation if the installation covers chosen repositories (`selected`), `false` if it covers all the repositories of the account (`all`). An administrator then enables it repository by repository.

### 4.3 Public GitHub App `GitFacet`

#### 4.3.1 Settings of the application on GitHub

| Setting | Value |
|---|---|
| Owner | GitHub organization `gitfacet` |
| Visibility | public (installable by any account) |
| Repository permissions | `Contents`: read and write; `Metadata`: read |
| Organization permission | `Members`: read, required by the proof of §4.3.4 (`GET /user/memberships/orgs/<login>`; point V1, §6, checked false without it) |
| Events | `Installation target`, `Repository` (the `installation` and `installation_repositories` events are always sent) |
| "Request user authorization (OAuth) during installation" | enabled |
| Callback address | `https://gitfacet.com/api/github/callback` |
| Webhook address | `https://gitfacet.com/api/github/webhook`, with a secret |
| Expiration of user tokens | enabled |

A GitHub App has only one webhook address. Preproduction therefore uses a second application, `GitFacet Staging`, with `https://staging.gitfacet.com/…`.

The Rust gateway explicitly governs `.github/workflows` and every descendant. Creating, modifying,
deleting, or renaming one of these paths requires a repository super-admin, and unauthorized
callers receive the same generic refusal regardless of whether the path exists, is hidden, or is
new. This policy remains enforced even if the GitHub App has no `Workflows` permission. Blocking
`.github/workflows/**` alone does **not** close the residual upstream-CI execution risk (tracked
in the external scenario register as RIS-35) when a non-admin writer can modify a script,
configuration, or manifest executed by an existing workflow. That residual risk is mitigated
separately through opt-in path-based merge protections and isolated runners under ADR-026.

#### 4.3.2 Routes

| Route | Method | Access | Role |
|---|---|---|---|
| `/api/github/install` | GET | Clerk session, administrator of the active organization | starts the installation |
| `/api/github/callback` | GET | Clerk session | finishes the installation |
| `/api/github/claim` | POST | Clerk session, administrator | attaches an installation chosen from a list (§4.3.5) |
| `/api/github/webhook` | POST | GitHub signature | receives the events |
| `/api/org/repos` | GET | member of the active organization | list of installations and repositories |
| `/api/org/repos/[id]` | PATCH | administrator | `{ "enabled": true|false }` |
| `/api/org/installations/[installationId]/sync` | POST | administrator | resynchronizes from GitHub |
| `/api/org/installations/[installationId]` | DELETE | administrator | detaches the installation from the Clerk organization |
| `/api/internal/repo-token` | POST | shared secret | §4.5 |
| `/api/health` | GET | public | `SELECT 1` → 200 `{ "ok": true }`, otherwise 503 |

- "Administrator" = Clerk role `org:admin` in the active organization. "Member" = any role.
- Any route that modifies (`POST`, `PATCH`, `DELETE`, except the webhook and the internal route) checks that the `Origin` header equals `APP_URL`.
- `web/proxy.ts` excludes `api/internal`, `api/github/webhook` and `api/health` from Clerk.
- The logic lives in `web/lib/` as functions with injected dependencies, like `lib/repo-token.ts` today. The `route.ts` files only wire.

#### 4.3.3 Start: `GET /api/github/install`

1. Require a Clerk session with an active organization and the `org:admin` role. Otherwise 403.
2. Draw a random number of 16 bytes (`nonce`). Set it in a cookie `gf_install` (`HttpOnly`, `Secure`, `SameSite=Lax`, 10 minutes, path `/api/github`).
3. Build the `state`: `v1.<payload>.<signature>`, where the payload is the JSON `{ "u": <Clerk user id>, "o": <Clerk organization id>, "n": <nonce>, "e": <expiry, 10 minutes> }` encoded in base64url, and the signature an HMAC-SHA256 of `v1.<payload>` with `GITHUB_STATE_SECRET`.
4. Redirect to `https://github.com/apps/<GITHUB_APP_SLUG>/installations/new?state=<state>`.

#### 4.3.4 Callback: `GET /api/github/callback`

Parameters received from GitHub: `code`, `state`, `installation_id` (absent in some cases), `setup_action` (`install`, `update` or `request`).

1. **Session.** Require a Clerk session. Otherwise redirect to the login.
2. **`state`.** Check the format, the signature (constant-time comparison), the expiry, the equality between `n` and the `gf_install` cookie, the equality between `u` and the user of the session. Delete the cookie. Any failure → `/?github_error=state`, except when GitHub returns from its installation pages (`setup_action=update`, or `install` with an `installation_id`): nothing in the URL is trusted, and the user, rechecked as `org:admin` of the active organization, goes through GitHub sign-in with a fresh `state`, then §4.3.5. An installation already attached to that workspace is only synchronized. On those same returns from the installation pages, a valid `state` without a `code` takes the same sign-in for the organization in `state`. Any other return without a `code`, such as a declined GitHub sign-in, ends in `/?github_error=state`, so sign-in can never loop.
3. **Clerk role.** Recheck through the Clerk API that `u` is `org:admin` of organization `o`. The active organization of the session is not used. Failure → `/?github_error=not_admin`.
4. **Pending request.** `setup_action=request`: the user was not allowed to install and GitHub forwarded a request to the owner. Redirect to `/?github=requested`. Nothing is written.
5. **Code exchange.** `POST https://github.com/login/oauth/access_token` with `client_id`, `client_secret`, `code`, header `Accept: application/json`. The obtained user token stays in memory for the duration of this request.
6. **Proof of access.** `GET https://api.github.com/user` (GitHub identifier and name), then paginated `GET /user/installations`. The received `installation_id` must appear in the list. Otherwise → `/?github_error=not_admin`. This is what prevents presenting someone else's installation identifier.
7. **Proof of administration of the GitHub account.**
   - Account of type `User`: `account.id` must be the identifier of the user.
   - Account of type `Organization`: `GET /user/memberships/orgs/<login>` must return `state = active` and `role = admin`.
   - Otherwise → `/?github_error=not_admin`.
8. **Write**, in a transaction:
   - create or update the `workspace` of the Clerk organization (`slug` and `name` read from Clerk);
   - insert the installation. If `installation_id` already exists for another workspace → cancel, `/?github_error=already_linked`. If it exists for the same one → update.
9. **Synchronization.** Call `syncInstallation(installation_id)` (§4.3.6).
10. **Cleanup.** Revoke the user token (`DELETE /applications/<client_id>/token`), best effort. Redirect to `/?connected=<account_login>`.

GitHub error at any step → `/?github_error=github_unavailable`, nothing is written.

**Why the proof of step 7.** Without it, a person who administers only one repository of the account could attach the installation to their own Clerk organization. Each repository later added to the installation by the real owner would fall into that organization.

#### 4.3.5 Installation already present: attachment by choice

Case: the application is already installed on the account (for example after a request approved later by the owner), so GitHub does not send back an `installation_id`.

1. The callback (steps 1 to 6) obtains the list of the user's installations.
2. It keeps those that pass the proof of step 7 and that are not already attached.
3. None → `/?github_error=none_found`.
4. Otherwise, it sets a signed `gf_claim` cookie (HMAC, 10 minutes) containing the user, the organization and the allowed installation identifiers, without any GitHub token, then redirects to `/connect/choose`.
5. The page lists the accounts. The choice calls `POST /api/github/claim { "installation_id": … }`, which checks the cookie, the membership of the identifier in the signed list, then runs steps 8 and 9.

#### 4.3.6 Synchronization: `syncInstallation(installation_id)`

Source of truth: GitHub, queried with the identity of the application (never that of a user).

1. `GET /app/installations/<id>` with the application token (§4.4). 404 → installation marked `deleted`, its repositories deleted, end.
2. Update `account_login`, `repository_selection`, `html_url`, `status` (`suspended` if `suspended_at` is set).
3. Obtain an installation token limited to `metadata: read`, then `GET /installation/repositories?per_page=100` until the last page.
4. In a transaction: create or update each repository by `github_repo_id` (name in lowercase, default branch, private flag); delete the rows of this installation absent from the list.
5. Name conflict with a repository of another installation: this repository is skipped and the incident noted in `last_sync_error`.
6. Set `last_synced_at`, clear or fill `last_sync_error`, then forget the cached tokens of this installation.

#### 4.3.7 Webhook: `POST /api/github/webhook`

**Verification, in this order:**

1. Read the **raw** body (`await request.arrayBuffer()`), 5 MiB at most (413 beyond). Parse nothing before verification.
2. Read `X-Hub-Signature-256`, of the form `sha256=<64 hexadecimal characters>`. Absent or malformed → 401.
3. Compute the HMAC-SHA256 of the raw body with `GITHUB_WEBHOOK_SECRET`. Compare with `crypto.timingSafeEqual` on two buffers of the same length. Different → 401, empty body.
4. Read `X-GitHub-Delivery`. Insert it into `github_webhook_deliveries`. Already present → 200 without redoing anything.
5. Process according to `X-GitHub-Event` and `action`. Answer 200 in less than 10 seconds.

**Processing:**

| Event | Action | Effect |
|---|---|---|
| `installation` | `created` | unknown installation: nothing (it will be attached by the callback). Known: `syncInstallation` |
| `installation` | `deleted` | `status = 'deleted'`, deletion of its repositories, tokens forgotten |
| `installation` | `suspend` | `status = 'suspended'`, tokens forgotten |
| `installation` | `unsuspend` | `status = 'active'`, `syncInstallation` |
| `installation_repositories` | `added`, `removed` | `syncInstallation` (the complete state is read again; the order of arrival of the events therefore does not matter) |
| `repository` | `renamed`, `transferred`, `deleted`, `edited` (default branch) | `syncInstallation` of the installation concerned |
| `installation_target` | `renamed` | `syncInstallation` |
| any other | — | 200, ignored |

An event for an unknown installation is ignored with 200. Deliveries older than 7 days are deleted at each reception.

### 4.4 GitHub tokens: `web/lib/server/github-token.ts`

**Application token** (proof of identity of the GitHub App, valid 10 minutes at most):

- JWT format signed in RS256 with `GITHUB_APP_PRIVATE_KEY`, through `node:crypto` (no library added).
- Header `{ "alg": "RS256", "typ": "JWT" }`. Payload `{ "iat": now − 60 s, "exp": now + 540 s, "iss": "<GITHUB_APP_ID>" }`.
- `GITHUB_APP_PRIVATE_KEY` accepts the key in PEM format, with real line breaks or literal `\n`, or the same key encoded in base64.
- Kept in memory and reused until 60 s before its expiry.

**Installation token limited to one repository**:

```text
POST https://api.github.com/app/installations/<installation_id>/access_tokens
Authorization: Bearer <application token>
Accept: application/vnd.github+json
X-GitHub-Api-Version: 2022-11-28

{"repositories": ["<repo_name>"], "permissions": {"contents": "write", "metadata": "read"}}
```

- `<repo_name>` is the part after `/` of `github_repo`.
- 201 response: `{ "token": "ghs_…", "expires_at": "…" }`.
- **In-memory cache**: key `(installation_id, github_repo_id)`, reused until 10 minutes before `expires_at` (about 50 minutes), 1,000 entries at most. Two simultaneous requests for the same key share a single call.
- Never written in the database, on disk nor in the log.
- `refresh: true` in the internal request (§4.5) ignores and replaces the entry.

**Errors:**

| GitHub response | Effect |
|---|---|
| 404 (installation gone), 422 (repository outside the installation) | the internal request answers 403 `forbidden`; `syncInstallation` is launched |
| 401 (application token refused: key or clock) | 503 `unavailable` + error line |
| 403 (suspended installation) | 403 `forbidden`, `status = 'suspended'` |
| 5xx, timeout exceeded (5 s) | 503 `unavailable` |

### 4.5 Internal interface `POST /api/internal/repo-token`

Called by the gateway after identification. Interface shared by packages B and C.

**Request:**

```text
POST <GITFACET_CONTROL_URL>/api/internal/repo-token
Authorization: Bearer <INTERNAL_API_SECRET>
Content-Type: application/json

{"user_id": "user_2abcDEF", "repo": "acme/company-brain", "refresh": false}
```

| Field | Rule |
|---|---|
| `user_id` | `external_subject` of the identity; `^user_[A-Za-z0-9]+$` |
| `repo` | `owner/repo` in lowercase; `^[a-z0-9_.-]+/[a-z0-9_.-]+$` |
| `refresh` | optional, default `false`; `true` forces a new token |

**Responses**, all with `Cache-Control: no-store`:

| Code | Body | Meaning |
|---|---|---|
| 200 | `{"workspace_id":"<uuid>","workspace_slug":"acme","repo":"acme/company-brain","branch":"main","token":"ghs_…","expires_at":"2026-12-09T15:04:05Z"}` | access granted |
| 400 | `{"error":"invalid_request","detail":"…"}` | malformed request |
| 401 | `{"error":"unauthorized"}` | secret absent or wrong |
| 403 | `{"error":"forbidden"}` | unknown repository, disabled, suspended installation, or non-member user: **same response** |
| 503 | `{"error":"unavailable"}` | Postgres, Clerk or GitHub unreachable |

- `branch` and `expires_at` are two new fields. `token` and `expires_at` can be `null` (repository without installation), a case that version 1 does not produce.
- The gateway turns `token` into a `Basic` header with the user `x-access-token`.

**Processing on the `web` side, at constant cost** (so that "unknown" cannot be distinguished from "non-member" by the response time):

1. Check the secret in constant time. Also refuse any request that carries `X-Forwarded-For`: calls over the private network do not have one, those that go through Railway's public entry do. This second check is an additional protection, the secret stays the main control (point to check V3).
2. Validate `user_id` and `repo`.
3. **Always** ask Clerk for the list of the user's organizations (`users.getOrganizationMembershipList`).
4. **Always** run a single SQL query: the `enabled` repository, of an `active` installation, whose workspace belongs to one of these organizations.
5. No row → 403. One row → token (§4.4) → 200.

`RepoTokenDeps` becomes `{ listUserOrgIds(userId), findRepoForOrgs(repo, orgIds), getRepoToken(row, { refresh }) }`. The tests of `lib/repo-token.test.ts` are adapted.

### 4.6 Web interface

**Pages:**

| Page | Content |
|---|---|
| `/` without active organization | Clerk organization selector (unchanged) |
| `/` with organization | repositories dashboard (below) |
| `/repos/[owner]/[repo]` | commands to copy, then permissions explorer of the repository |
| `/connect/choose` | choice of the GitHub account to attach (§4.3.5) |
| `/git-token` | **removed**, with its header link, its header in `next.config.ts` and the variable `CLERK_GIT_JWT_TEMPLATE`. `gfct` replaces it |

**Dashboard `/`:**

1. Title: name of the Clerk organization.
2. Main button **"Connect GitHub repositories"**, visible to administrators, pointing to `/api/github/install`.
3. One block per installation: name and type of the GitHub account, state (`Active`, `Suspended`), "Synced … ago" or the synchronization error, "Synchronize" button, "Manage on GitHub" link (`html_url`), "Detach" action with confirmation.
4. Under each installation, its repositories: name, private or public, served branch, "Exposed by GitFacet" switch (administrators), link to the repository page.
5. Empty state: one sentence of explanation and the main button.
6. Feedback banner according to `?connected=`, `?github=requested` or `?github_error=`: one message in French per code (`state`, `not_admin`, `already_linked`, `none_found`, `github_unavailable`).
7. A non-administrator member sees the list and the commands, without any modification action.

**Commands to copy**, on each exposed repository, with one copy button per line:

```text
gfct auth login --url https://git.gitfacet.com/<owner>/<repo>.git
git clone https://git.gitfacet.com/<owner>/<repo>.git
```

The origin comes from `GITACL_PUBLIC_URL`.

**Permissions explorer.** `web/lib/github.ts` no longer targets the hard-coded demo repository nor `GITHUB_TOKEN`: it receives the repository, the branch and a read-only installation token (`contents: read`). `app/explorer.tsx` is reused as is on `/repos/[owner]/[repo]`.

**Expected quality:** existing components (shadcn, Tailwind 4), texts in French, layout readable on a phone, loading and error states for each action, no secret sent to the browser.

`web/AGENTS.md` applies: this version of Next.js differs from habits, read `node_modules/next/dist/docs/` before writing.

### 4.7 Production `web/Dockerfile`

| Stage | Content |
|---|---|
| Dependencies | Node 24 Alpine image pinned by digest, `npm ci` |
| Build | `next build` with `output: "standalone"` in `next.config.ts`; `ARG NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY` (this value is frozen into the code sent to the browser) |
| Runtime | same base image; copy of `.next/standalone`, `.next/static`, `public/` and `db/`; `USER node`; `ENV NODE_ENV=production HOSTNAME=:: PORT=3000` |
| Command | `node db/migrate.mjs && exec node server.js` (the migration is skipped if `GITFACET_MIGRATE_ON_START=0`) |

- Build context: `web/`, with its own `.dockerignore`.
- `web/vercel.json` is deleted. `web/railway.toml` declares the Dockerfile and the health check `/api/health`.
- The authenticated pages are rendered on demand: the build needs no secret.

### 4.8 Environment variables of `web`

| Variable | Role |
|---|---|
| `DATABASE_URL` | Railway Postgres |
| `NEXT_PUBLIC_CLERK_PUBLISHABLE_KEY`, `CLERK_SECRET_KEY` | Clerk |
| `NEXT_PUBLIC_CLERK_SIGN_IN_URL`, `NEXT_PUBLIC_CLERK_SIGN_UP_URL` | login pages (unchanged) |
| `INTERNAL_API_SECRET` | secret shared with the gateway, 32 characters at least |
| `APP_URL` | public origin of `web` (`https://gitfacet.com`) |
| `GITACL_PUBLIC_URL` | public origin of the gateway (`https://git.gitfacet.com`) |
| `GITHUB_APP_ID`, `GITHUB_APP_SLUG` | identifier and short name of the GitHub App |
| `GITHUB_APP_CLIENT_ID`, `GITHUB_APP_CLIENT_SECRET` | exchange of the authorization code |
| `GITHUB_APP_PRIVATE_KEY` | private key of the application |
| `GITHUB_WEBHOOK_SECRET` | signature of the webhooks |
| `GITHUB_STATE_SECRET` | signature of the `state` and of the choice cookie, 32 bytes at least |
| `GITHUB_API_URL`, `GITHUB_WEB_URL` | defaults `https://api.github.com` and `https://github.com`; changed in the tests |
| `GITFACET_MIGRATE_ON_START` | default `1` |

Removed: `CLERK_GIT_JWT_TEMPLATE`, `GITHUB_TOKEN`. A missing mandatory variable stops the route concerned with 503 and an error line, never with a secret in the message.

### 4.9 Tests of `web`

- Runner: `node --test` on the `*.test.ts` files (Node 24 reads TypeScript directly). `npm test` script added to `package.json`.
- No real network call: GitHub, Clerk and Postgres are replaced by injected dependencies.
- Mandatory cases: listed in the criteria of package C.

---

## 5. Specification deviations to write

Each package writes its deviations in its own `openspec/changes/…` folder; the merge into `openspec/specs/` is done at archiving.

| Specification | Requirement | Deviation | Package |
|---|---|---|---|
| `controle-push` | "Upstream repository refusal": single fixed explanation | four fixed explanations depending on the cause (§2.8) | A |
| `identite` | interface of the building block | two-field identity, `OIDC_USER_CLAIM`, identification before repository resolution | A |
| `image-deployable` | maintenance of josh's internal repository | thresholds 20 and 28, exclusion of pushes only, case of the external josh (§2.7) | A |
| `image-deployable` | "No durable state" | stays true for the OSS image; the SaaS image has a volume and `web` has Postgres | B |
| new: `pool-josh` | — | §3.2 | B |
| new: `locataires-saas` | — | §3.1, §3.3, table of responses of §2.4 | B |
| new: `plan-de-controle-web` | — | §4 | C |

---

## 6. Open points and evidence-based verifications

**Decisions that fall to Antoine** (a default choice is retained so as not to block):

| No. | Question | Default choice |
|---|---|---|
| O1 | Identifier of people in SaaS: part before `@` of the address, or Clerk user name? | Address (`OIDC_USER_CLAIM=email`), compatible with the current permission files |
| O2 | Who can connect repositories: administrators of the Clerk organization only, or any member? | Administrators only |
| O3 | Are the SaaS modules (`tenant-saas`, `josh-pool`, `crates/saas`) delivered in the distributable folder `dist/release/`? | Yes: the dependency lock file is shared |
| O4 | Should josh's ports be isolated from the other services of the Railway project? | Not in version 1; risk noted in §3.2 |
| O5 | After uninstalling the GitHub App, should the native FacetEngine cache be erased right away? | Yes: the signed gateway purge evicts tenant RAM state and removes the repository directories when idle |

**Facts to verify with the real preproduction GitHub App and Railway** (packages B and C):

| No. | Assumed fact | If false |
|---|---|---|
| V1 | `GET /user/memberships/orgs/<login>` answers with the application's user token | add the organization permission `Members: read` to the GitHub App, without changing the code |
| V2 | With authorization during installation, GitHub does send `code`, `state` and `installation_id` to the callback address | the flow of §4.3.5 (attachment by choice) covers the case |
| V3 | Railway's public entry always adds `X-Forwarded-For`, and calls over the private network never do | remove this secondary check; the shared secret is enough |
| V4 | The `joshproject/josh-proxy` image contains a tool to drop `root` privileges | install it in `dist/Dockerfile.saas` |
| V5 | josh's mirror repository does not exceed 20 packs during the endurance test | report it; do not invent an unverified repack command |

## Native FacetEngine purge contract

The SaaS gateway exposes `POST /internal/cache-purge` for the web control plane. Requests carry
`x-gitfacet-timestamp`, a random `x-gitfacet-nonce`, and an HMAC-SHA256 signature over the method,
path, timestamp, nonce and SHA-256 body digest. Timestamps outside 60 seconds and replayed nonces
are rejected with overflow-safe arithmetic. The JSON operation is either
`{"operation":"repository","tenant_id":"…","repo":"…"}` or
`{"operation":"tenant_uninstall","tenant_id":"…"}`. Repository paths use the same validated
segments as Git URLs, so traversal and symlink components are refused.

FacetEngine serializes repository creation, reader admission and purge. A purge takes the fetch,
push and facet writer locks before the eviction gate, removes `main.git` and `facets.git` only when
no reader is active, and returns a retryable busy response otherwise. RAM state is always evicted,
including repository handles, registered periods, fan-out and freshness indexes, single-flight
entries, ACL snapshots, gateway heads and views, and SaaS memberships and upstream tokens. Missing
directories are idempotent. Webhook and detach callers use bounded concurrent repository purges and
log only structured warnings when configuration or the gateway is unavailable.
