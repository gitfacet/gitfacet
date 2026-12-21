//! Module `tenant-saas`: SaaS workspace resolution via the `web` control plane (plan §3.1).
//! Implements [`TenantResolver`] under the name `saas`.
//!
//! The gateway checks each authenticated subject's access with the web control plane.
//! With GitHub App credentials, it requests only metadata from `/api/internal/repo-access`
//! and mints locally. During rollout, `/api/internal/repo-token` remains the legacy path.
//!
//! Managed clone URLs use `<workspace>/<repo>.git`. The control plane supplies the GitHub
//! storage path in `upstream_repo`. Existing GitHub clones use `<workspace>/gh/<owner>/<repo>.git`
//! or the legacy `<owner>/<repo>.git` form (see [`parse_target`]).
//!
//! Two in-memory-only caches:
//!
//! | Cache           | Key                       | TTL                                | Capacity |
//! |-----------------|---------------------------|------------------------------------|----------|
//! | Memberships     | `(subject, path)`         | 60 s (positive), 10 s (negative)   | 10,000   |
//! | Upstream tokens | `(workspace, upstream)`   | min(45 min, `expires_at` - 5 min)  | 2,000    |
//!
//! The token cache is only consulted after a fresh positive membership check: a cached token
//! never grants access to someone whose membership was not re-verified.
//! No token is ever written to disk or logged; the internal token type implements neither
//! `Debug` nor `Display`.

mod github_app;
pub use github_app::GitHubAppMinter;
use github_app::{MintError, Provider, Scope};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use base64::Engine as _;
use gitacl_core::{
    valid_branch, valid_tenant_id, AuthenticatedIdentity, RepoPath, RequestTarget, Resolution,
    Secret, TenantContext, TenantError, TenantResolver, UpstreamAccess,
};
use hmac::{Hmac, Mac};
use rand::random;
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

/// Default TTL of a positive membership (`GITFACET_MEMBERSHIP_TTL_SECS`).
pub const DEFAULT_MEMBERSHIP_TTL: Duration = Duration::from_secs(60);
/// Maximum TTL of a negative membership.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(10);
/// Default maximum TTL of a cached token (`GITFACET_TOKEN_TTL_SECS`, 45 min).
pub const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(2700);
/// Safety margin before the reported expiry (`expires_at`).
pub const TOKEN_MARGIN: Duration = Duration::from_secs(300);
/// Default timeout for a call to `web` (`GITFACET_CONTROL_TIMEOUT_MS`).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(3000);
/// Maximum capacity of the membership cache.
pub const MAX_MEMBERSHIPS: usize = 10_000;
/// Maximum capacity of the token cache.
pub const MAX_TOKENS: usize = 2_000;
/// Minimum length of the shared secret with `web`.
pub const MIN_SECRET_LEN: usize = 32;
/// Maximum clock skew accepted by the control-plane request signature.
pub const SIGNATURE_WINDOW: i64 = 60;
/// HTTP Basic username for GitHub installation tokens.
pub const TOKEN_USER: &str = "x-access-token";

// ------------------------------------------------------------------ configuration

/// Configuration for [`ControlPlaneResolver`]. `Debug` never prints the secret.
#[derive(Clone)]
pub struct SaasConfig {
    /// `GITFACET_CONTROL_URL`, without trailing `/`.
    pub control_url: String,
    /// `INTERNAL_API_SECRET`.
    pub secret: Secret,
    /// `GITFACET_MEMBERSHIP_TTL_SECS` (1 to 300, default 60).
    pub membership_ttl: Duration,
    /// `GITFACET_TOKEN_TTL_SECS` (60 to 2700, default 2700).
    pub token_ttl: Duration,
    /// `GITFACET_CONTROL_TIMEOUT_MS` (default 3000).
    pub timeout: Duration,
    /// Whether HMAC request signatures are sent (`INTERNAL_API_SIGNING_REQUIRED`).
    pub signing_required: bool,
}

impl std::fmt::Debug for SaasConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaasConfig")
            .field("control_url", &self.control_url)
            .field("secret", &"***")
            .field("membership_ttl", &self.membership_ttl)
            .field("token_ttl", &self.token_ttl)
            .field("timeout", &self.timeout)
            .field("signing_required", &self.signing_required)
            .finish()
    }
}

impl SaasConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|n| std::env::var(n).ok())
    }

    /// Read configuration; an empty variable counts as absent. No error message ever quotes the
    /// secret value.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |n: &str| {
            get(n)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let url = match var("GITFACET_CONTROL_URL") {
            Some(u) => u,
            None => bail!(
                "invalid configuration: GITFACET_CONTROL_URL is required \
                 (origin of the web control plane, e.g., http://web.railway.internal:3000)"
            ),
        };
        let allow_http = var("GITFACET_CONTROL_ALLOW_HTTP").as_deref() == Some("1");
        let control_url = check_control_url(&url, allow_http)?;
        let secret = match get("INTERNAL_API_SECRET").filter(|v| !v.is_empty()) {
            None => bail!("invalid configuration: INTERNAL_API_SECRET is required"),
            Some(s) if s.chars().count() < MIN_SECRET_LEN => bail!(
                "invalid configuration: INTERNAL_API_SECRET must be at least \
                 {MIN_SECRET_LEN} characters long"
            ),
            Some(s) if s.chars().any(|c| c.is_control() || c.is_whitespace()) => bail!(
                "invalid configuration: INTERNAL_API_SECRET must not contain whitespace or \
                 control characters"
            ),
            Some(s) => Secret::new(s),
        };
        let bounded = |name: &str, default: u64, min: u64, max: u64| -> Result<u64> {
            match var(name) {
                None => Ok(default),
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (min..=max).contains(&n) => Ok(n),
                    _ => bail!(
                        "invalid configuration: {name} must be between {min} and {max}: {v:?}"
                    ),
                },
            }
        };
        let signing_required = match var("INTERNAL_API_SIGNING_REQUIRED")
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None | Some("1") | Some("true") | Some("on") => true,
            Some("0") | Some("false") | Some("off") => false,
            Some(_) => bail!(
                "invalid configuration: INTERNAL_API_SIGNING_REQUIRED must be 0, 1, false, true, off, or on"
            ),
        };
        Ok(SaasConfig {
            control_url,
            secret,
            signing_required,
            membership_ttl: Duration::from_secs(bounded(
                "GITFACET_MEMBERSHIP_TTL_SECS",
                DEFAULT_MEMBERSHIP_TTL.as_secs(),
                1,
                300,
            )?),
            token_ttl: Duration::from_secs(bounded(
                "GITFACET_TOKEN_TTL_SECS",
                DEFAULT_TOKEN_TTL.as_secs(),
                60,
                2700,
            )?),
            timeout: Duration::from_millis(bounded(
                "GITFACET_CONTROL_TIMEOUT_MS",
                DEFAULT_TIMEOUT.as_millis() as u64,
                1,
                60_000,
            )?),
        })
    }

    /// Negative membership TTL: 10 s, or less if the positive TTL is shorter.
    pub fn negative_ttl(&self) -> Duration {
        NEGATIVE_TTL.min(self.membership_ttl)
    }
}

/// Control-plane origin: `https://host[:port]`, or `http://` for a `.railway.internal` host, a
/// loopback host, or when `GITFACET_CONTROL_ALLOW_HTTP=1`. No credentials, path, or query
/// parameters. Returns the origin without trailing `/`.
pub fn check_control_url(url: &str, allow_http: bool) -> Result<String> {
    let url = url.trim_end_matches('/');
    let (scheme, rest) = match url.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => {
            bail!("invalid configuration: GITFACET_CONTROL_URL must be an http(s) URL: {url:?}")
        }
    };
    if rest.is_empty()
        || rest.contains(['/', '?', '#', '@', ' ', '\\'])
        || rest.chars().any(|c| c.is_control() || !c.is_ascii())
    {
        bail!(
            "invalid configuration: GITFACET_CONTROL_URL must be an origin (scheme, host, \
             port) with no credentials or path: {url:?}"
        );
    }
    let host = host_of(rest).to_ascii_lowercase();
    if host.is_empty() {
        bail!("invalid configuration: GITFACET_CONTROL_URL has no host: {url:?}");
    }
    match scheme.as_str() {
        "https" => {}
        "http" => {
            let internal = host.ends_with(".railway.internal");
            let local = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
            if !(internal || local || allow_http) {
                bail!(
                    "invalid configuration: GITFACET_CONTROL_URL must use https, except for a \
                     .railway.internal host, a local host, or with \
                     GITFACET_CONTROL_ALLOW_HTTP=1: {url:?}"
                );
            }
        }
        _ => bail!("invalid configuration: GITFACET_CONTROL_URL must be an http(s) URL: {url:?}"),
    }
    Ok(format!("{scheme}://{rest}"))
}

/// Host of an authority `host[:port]` or `[ipv6][:port]`.
fn host_of(authority: &str) -> &str {
    if let Some(r) = authority.strip_prefix('[') {
        return r.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

// ------------------------------------------------------------------ validation

/// SaaS repository: exactly two segments, `owner` matching `^[a-z0-9][a-z0-9_-]{0,38}$`, all
/// lowercase and matching `^[a-z0-9_.-]+/[a-z0-9_.-]+$` (interface I4). The path has already
/// passed `RepoPath::parse`.
pub fn normalize_repo(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let (owner, name) = lower.split_once('/')?;
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let ob = owner.as_bytes();
    let owner_ok = !ob.is_empty()
        && ob.len() <= 39
        && (ob[0].is_ascii_lowercase() || ob[0].is_ascii_digit())
        && ob
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
    let name_ok = name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-'));
    (owner_ok && name_ok).then_some(lower)
}

fn valid_upstream_repo(raw: &str) -> bool {
    raw.len() <= 140
        && normalize_repo(raw).as_deref() == Some(raw)
        && RepoPath::parse(raw).is_some()
        && !raw.split('/').any(|segment| {
            segment == "."
                || segment == ".."
                || segment.starts_with('.')
                || segment.ends_with(".git")
        })
}

/// What a SaaS clone URL names. The path has already passed `RepoPath::parse`.
///
/// - `<workspace>/gh/<owner>/<name>`: the replica of `owner/name` in workspace `<workspace>`;
/// - Two segments name a managed repository or a legacy GitHub clone. The control plane
///   resolves the requested path to its upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaasTarget {
    /// Workspace slug, lowercase.
    pub workspace: Option<String>,
    /// Requested two-segment repository path, lowercase.
    pub repo: String,
}

impl SaasTarget {
    /// Key for the membership cache and in-flight calls: the normalized path.
    pub fn key(&self) -> String {
        match &self.workspace {
            Some(ws) => format!("{ws}/gh/{}", self.repo),
            None => self.repo.clone(),
        }
    }
}

/// Parses a repository path into a [`SaasTarget`]; `None` for any other shape.
pub fn parse_target(raw: &str) -> Option<SaasTarget> {
    let lower = raw.to_ascii_lowercase();
    let segs: Vec<&str> = lower.split('/').collect();
    match segs.as_slice() {
        [_, _] => Some(SaasTarget {
            workspace: None,
            repo: normalize_repo(&lower)?,
        }),
        [ws, "gh", owner, name] if is_workspace_slug(ws) => Some(SaasTarget {
            workspace: Some((*ws).to_string()),
            repo: normalize_repo(&format!("{owner}/{name}"))?,
        }),
        _ => None,
    }
}

/// Workspace slug as `web` writes it (`slugify`): `^[a-z0-9][a-z0-9-]{1,38}$`.
pub fn is_workspace_slug(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=39).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Person subject: `^user_[A-Za-z0-9]+$`.
pub fn is_user_subject(s: &str) -> bool {
    s.len() <= 255
        && s.strip_prefix("user_")
            .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Machine subject: `^mch_[A-Za-z0-9]+$`.
pub fn is_machine_subject(s: &str) -> bool {
    s.len() <= 255
        && s.strip_prefix("mch_")
            .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Installation token: printable ASCII without whitespace, at most 4096 bytes.
fn valid_token(t: &str) -> bool {
    !t.is_empty() && t.len() <= 4096 && t.bytes().all(|c| c.is_ascii_graphic())
}

/// RFC 3339 timestamp (`2026-12-09T15:04:05Z`, fractional seconds and `±HH:MM` offset supported)
/// in seconds since the Unix epoch. Minimal zero-dependency parser.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = b.get(from..from + len)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let (year, month, day) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let o = oh * 3600 + om * 60;
            if *sign == b'+' {
                o
            } else {
                -o
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second.min(59) - offset)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(y) => 29,
        _ => 28,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's "days from civil" algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ------------------------------------------------------------------ caches

/// Cached upstream token. Deliberately without `Debug` or `Display`.
#[derive(Clone)]
struct UpstreamToken {
    /// Complete value of the `Authorization` header (`Basic …`).
    authorization: Option<Secret>,
}

#[derive(Clone)]
struct Membership {
    scope: Option<Scope>,
    /// A grant holds (workspace ID, upstream repository, branch). `None` means denied.
    grant: Option<(String, String, String)>,
    until: Instant,
    at: Instant,
}

struct TokenEntry {
    scope: Option<Scope>,
    generation: u64,
    token: UpstreamToken,
    until: Instant,
    at: Instant,
}

struct LastUpstream {
    workspace_id: String,
    upstream_repo: String,
}

#[derive(Default)]
struct Caches {
    memberships: HashMap<(String, String), Membership>,
    tokens: HashMap<(String, String), TokenEntry>,
    // Serialize mints for the same upstream across independently authorized subjects.
    mint_locks: HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>,
    /// Keep the workspace and last upstream per target path so refresh and tenant purges survive membership expiry.
    last_upstream: HashMap<String, LastUpstream>,
    /// Repositories whose next call will send `"refresh": true` (after `upstream_denied`).
    refresh: HashSet<String>,
}

/// Shared result of a call to `web` (deduplication of concurrent calls).
#[derive(Clone)]
enum Outcome {
    Granted {
        workspace_id: String,
        upstream_repo: String,
        branch: String,
        token: UpstreamToken,
    },
    Unknown,
    Unavailable(String),
}

type Flight = Arc<OnceCell<Outcome>>;

/// SaaS tenant resolver: one request per `(subject, repo)` to `web`, cached.
pub struct ControlPlaneResolver {
    cfg: SaasConfig,
    github_app: Option<GitHubAppMinter>,
    http: reqwest::Client,
    caches: Mutex<Caches>,
    purge_gen: AtomicU64,
    inflight: Mutex<HashMap<(String, String, u64), Flight>>,
}

impl std::fmt::Debug for ControlPlaneResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let c = self.caches.lock().unwrap();
        f.debug_struct("ControlPlaneResolver")
            .field("cfg", &self.cfg)
            .field("memberships", &c.memberships.len())
            .field("tokens", &c.tokens.len())
            .finish_non_exhaustive()
    }
}

#[derive(serde::Serialize)]
struct RepoTokenRequest<'a> {
    user_id: &'a str,
    /// Workspace slug from the explicit `<workspace>/gh/` prefix.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<&'a str>,
    repo: &'a str,
    refresh: bool,
}

#[derive(serde::Deserialize)]
struct RepoTokenResponse {
    workspace_id: String,
    workspace_slug: Option<String>,
    repo: String,
    #[serde(default)]
    upstream_repo: Option<String>,
    branch: String,
    token: Option<String>,
    expires_at: Option<String>,
}

const ACCESS_PATH: &str = "/api/internal/repo-access";
const TOKEN_PATH: &str = "/api/internal/repo-token";

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RepoAccessResponse {
    workspace_id: String,
    workspace_slug: String,
    repo: String,
    upstream_repo: String,
    default_branch: String,
    storage_provider: Provider,
    installation_id: u64,
    github_repo_id: u64,
}

impl RepoAccessResponse {
    fn validate(&self, t: &SaasTarget) -> Result<Scope, Outcome> {
        let scope = Scope {
            provider: self.storage_provider,
            installation_id: self.installation_id,
            github_repo_id: self.github_repo_id,
        };
        let bound = match scope.provider {
            Provider::ByoGithub => self.upstream_repo == t.repo,
            Provider::ManagedGithub => {
                self.repo
                    .split_once('/')
                    .is_some_and(|(slug, _)| slug == self.workspace_slug)
                    && self
                        .upstream_repo
                        .split_once("/r-")
                        .is_some_and(|(_, name)| {
                            name.len() == 26
                                && name
                                    .bytes()
                                    .all(|c| b"0123456789abcdefghjkmnpqrstvwxyz".contains(&c))
                        })
            }
        };
        if !scope.valid()
            || !bound
            || self.repo != t.repo
            || !valid_tenant_id(&self.workspace_id)
            || !is_workspace_slug(&self.workspace_slug)
            || t.workspace
                .as_ref()
                .is_some_and(|ws| *ws != self.workspace_slug)
            || !valid_upstream_repo(&self.upstream_repo)
            || !valid_branch(&self.default_branch)
        {
            return Err(Outcome::Unavailable(
                "control plane: invalid repository binding".into(),
            ));
        }
        Ok(scope)
    }
}

struct Grant {
    workspace_id: String,
    upstream_repo: String,
    branch: String,
    token: UpstreamToken,
    until: Option<Instant>,
    scope: Option<Scope>,
    mint_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

async fn read_bounded(mut response: reqwest::Response) -> Result<Vec<u8>, &'static str> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "unreadable response")? {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err("response too large");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl ControlPlaneResolver {
    pub fn from_env() -> Result<Self> {
        Self::with_github_app(
            SaasConfig::from_env()?,
            GitHubAppMinter::from_lookup(|k| std::env::var(k).ok())?,
        )
    }

    pub fn new(cfg: SaasConfig) -> Result<Self> {
        Self::with_github_app(cfg, None)
    }

    pub fn with_github_app(cfg: SaasConfig, github_app: Option<GitHubAppMinter>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .connect_timeout(cfg.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(ControlPlaneResolver {
            cfg,
            github_app,
            http,
            caches: Mutex::new(Caches::default()),
            purge_gen: AtomicU64::new(0),
            inflight: Mutex::new(HashMap::new()),
        })
    }

    pub fn config(&self) -> &SaasConfig {
        &self.cfg
    }

    /// Answer from caches: `Some(Ok)` access, `Some(Err(Unknown))` fresh denial, `None` call
    /// required.
    fn cached(&self, subject: &str, t: &SaasTarget) -> Option<Result<Resolution, TenantError>> {
        let now = Instant::now();
        let c = self.caches.lock().unwrap();
        let m = c.memberships.get(&(subject.to_string(), t.key()))?;
        if m.until <= now {
            return None;
        }
        let (ws, upstream_repo, branch) = match &m.grant {
            None => return Some(Err(TenantError::Unknown)),
            Some(g) => g,
        };
        if c.refresh.contains(upstream_repo) {
            return None;
        }
        let key = (ws.clone(), upstream_repo.clone());
        let t = c.tokens.get(&key)?;
        if t.until <= now
            || t.scope != m.scope
            || t.generation != self.purge_gen.load(Ordering::Acquire)
        {
            return None;
        }
        Some(Ok(resolution(ws, upstream_repo, branch, &t.token)))
    }

    /// Single network call at a time for the same key; concurrent callers share its result.
    async fn shared_call(&self, subject: &str, t: &SaasTarget) -> Outcome {
        // Take the generation and install the flight while holding `caches`. Purges take the
        // same lock before removing old flights, so a caller cannot capture an old generation
        // and then create a post-purge flight under that stale key.
        let (started_gen, key, cell) = {
            let _caches = self.caches.lock().unwrap();
            let started_gen = self.purge_gen.load(Ordering::Acquire);
            let key = (subject.to_string(), t.key(), started_gen);
            let cell = self
                .inflight
                .lock()
                .unwrap()
                .entry(key.clone())
                .or_default()
                .clone();
            (started_gen, key, cell)
        };
        let out = cell
            .get_or_init(|| async {
                // A concurrent call may have populated the caches in the meantime.
                match self.cached(subject, t) {
                    Some(Ok(r)) => Outcome::Granted {
                        workspace_id: r.tenant.id,
                        upstream_repo: r.tenant.repo,
                        branch: r.tenant.branch,
                        token: UpstreamToken {
                            authorization: r.upstream.authorization.map(Secret::new),
                        },
                    },
                    Some(Err(_)) => Outcome::Unknown,
                    None => self.call(subject, t, started_gen).await,
                }
            })
            .await
            .clone();
        let mut inflight = self.inflight.lock().unwrap();
        if inflight.get(&key).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
            inflight.remove(&key);
        }
        if self.purge_gen.load(Ordering::Acquire) != started_gen {
            return Outcome::Unavailable("control plane response superseded by purge".into());
        }
        out
    }

    /// Keep the per-upstream mint lock until admission under the generation check.
    async fn call(&self, subject: &str, t: &SaasTarget, started_gen: u64) -> Outcome {
        let repo = t.repo.as_str();
        let key = t.key();
        let refresh = {
            let c = self.caches.lock().unwrap();
            c.refresh.contains(repo)
                || c.last_upstream
                    .get(&key)
                    .is_some_and(|entry| c.refresh.contains(&entry.upstream_repo))
        };
        let body = RepoTokenRequest {
            user_id: subject,
            workspace: t.workspace.as_deref(),
            repo,
            refresh,
        };
        let result = match &self.github_app {
            Some(app) => self.local_grant(app, &body, t, started_gen).await,
            None => self.legacy_grant(&body, t, started_gen).await,
        };
        let Grant {
            workspace_id,
            upstream_repo,
            branch,
            token,
            until,
            scope,
            mint_guard: _mint_guard,
        } = match result {
            Ok(grant) => grant,
            Err(outcome) => return outcome,
        };
        {
            let now = Instant::now();
            let mut c = self.caches.lock().unwrap();
            if self.purge_gen.load(Ordering::Acquire) != started_gen {
                return Outcome::Unavailable("control plane response superseded by purge".into());
            }
            if scope.is_some() && until.is_none_or(|deadline| deadline <= now) {
                return Outcome::Unavailable("GitHub token expired before admission".into());
            }
            if c.last_upstream.len() >= MAX_MEMBERSHIPS && !c.last_upstream.contains_key(&key) {
                if let Some(path) = c.last_upstream.keys().next().cloned() {
                    c.last_upstream.remove(&path);
                }
            }
            let previous_upstream = c.last_upstream.insert(
                key.clone(),
                LastUpstream {
                    workspace_id: workspace_id.clone(),
                    upstream_repo: upstream_repo.clone(),
                },
            );
            if refresh {
                c.refresh.remove(repo);
                c.refresh.remove(&upstream_repo);
                if let Some(previous) = previous_upstream {
                    c.refresh.remove(&previous.upstream_repo);
                }
            }
            let token_key = (workspace_id.clone(), upstream_repo.clone());
            if let Some(until) = until {
                if c.tokens.len() >= MAX_TOKENS && !c.tokens.contains_key(&token_key) {
                    c.tokens.retain(|_, t| t.until > now);
                    if c.tokens.len() >= MAX_TOKENS {
                        evict_oldest(&mut c.tokens, |t| t.at);
                    }
                }
                c.tokens.insert(
                    token_key,
                    TokenEntry {
                        token: token.clone(),
                        until,
                        generation: started_gen,
                        scope,
                        at: now,
                    },
                );
            } else {
                c.tokens.remove(&token_key);
            }
            self.remember_locked(
                &mut c,
                subject,
                &key,
                Some((workspace_id.clone(), upstream_repo.clone(), branch.clone())),
                scope,
            );
        }
        Outcome::Granted {
            workspace_id,
            upstream_repo,
            branch,
            token,
        }
    }

    async fn local_grant(
        &self,
        app: &GitHubAppMinter,
        body: &RepoTokenRequest<'_>,
        t: &SaasTarget,
        started_gen: u64,
    ) -> Result<Grant, Outcome> {
        let access: RepoAccessResponse = self.request(ACCESS_PATH, body, t, started_gen).await?;
        let scope = access.validate(t)?;
        if self.purge_gen.load(Ordering::Acquire) != started_gen {
            return Err(Outcome::Unavailable(
                "control plane response superseded by purge".into(),
            ));
        }
        if app.needs_web_fallback(scope.provider) {
            // Only the absence of storage credentials permits this temporary downgrade.
            let grant = self.legacy_grant(body, t, started_gen).await?;
            if grant.workspace_id != access.workspace_id
                || grant.upstream_repo != access.upstream_repo
                || grant.branch != access.default_branch
                || grant.token.authorization.is_none()
            {
                return Err(Outcome::Unavailable(
                    "control plane: inconsistent storage binding".into(),
                ));
            }
            return Ok(grant);
        }
        let key = (access.workspace_id.clone(), access.upstream_repo.clone());
        let lock = {
            let mut c = self.caches.lock().unwrap();
            if c.mint_locks.len() >= MAX_TOKENS && !c.mint_locks.contains_key(&key) {
                c.mint_locks.retain(|_, lock| Arc::strong_count(lock) > 1);
                if c.mint_locks.len() >= MAX_TOKENS {
                    return Err(Outcome::Unavailable("too many pending GitHub mints".into()));
                }
            }
            c.mint_locks.entry(key.clone()).or_default().clone()
        };
        let mint_guard = lock.lock_owned().await;
        let hit = {
            let c = self.caches.lock().unwrap();
            if self.purge_gen.load(Ordering::Acquire) != started_gen {
                return Err(Outcome::Unavailable(
                    "control plane response superseded by purge".into(),
                ));
            }
            c.tokens
                .get(&key)
                .filter(|e| {
                    e.generation == started_gen
                        && e.scope == Some(scope)
                        && e.until > Instant::now()
                })
                .map(|e| (e.token.clone(), e.until))
        };
        let (token, until) = match hit {
            Some(hit) => hit,
            None => {
                let (token, until) =
                    app.mint(scope, self.cfg.token_ttl)
                        .await
                        .map_err(|error| match error {
                            MintError::Denied => Outcome::Unknown,
                            MintError::Unavailable => {
                                Outcome::Unavailable("GitHub token mint unavailable".into())
                            }
                        })?;
                (
                    UpstreamToken {
                        authorization: Some(Secret::new(basic_token(token.expose()))),
                    },
                    until,
                )
            }
        };
        Ok(Grant {
            workspace_id: access.workspace_id,
            upstream_repo: access.upstream_repo,
            branch: access.default_branch,
            token,
            until: Some(until),
            scope: Some(scope),
            mint_guard: Some(mint_guard),
        })
    }

    async fn request<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &RepoTokenRequest<'_>,
        t: &SaasTarget,
        started_gen: u64,
    ) -> Result<T, Outcome> {
        let url = format!("{}{path}", self.cfg.control_url);
        let body_bytes = serde_json::to_vec(body)
            .map_err(|_| Outcome::Unavailable("control plane: cannot encode request".into()))?;
        let mut attempt = 0;
        let resp = loop {
            attempt += 1;
            let timestamp = unix_now().to_string();
            let nonce = format!("{:032x}", random::<u128>());
            let signature = request_signature(
                self.cfg.secret.expose(),
                "POST",
                path,
                &timestamp,
                &nonce,
                &body_bytes,
            );
            let mut request = self
                .http
                .post(&url)
                .bearer_auth(self.cfg.secret.expose())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body_bytes.clone());
            if self.cfg.signing_required || path == ACCESS_PATH {
                request = request
                    .header("x-gitfacet-timestamp", timestamp)
                    .header("x-gitfacet-nonce", nonce)
                    .header("x-gitfacet-signature", signature);
            }
            let r = request.send().await;
            match r {
                Ok(resp) => break resp,
                Err(_) if attempt < 2 => {
                    tracing::warn!(
                        error_kind = "control_plane_unreachable",
                        "control plane unreachable, retrying"
                    );
                }
                Err(e) => {
                    return Err(Outcome::Unavailable(format!(
                        "control plane unreachable: {}",
                        describe(&e)
                    )))
                }
            }
        };
        let status = resp.status().as_u16();
        match status {
            200 => {}
            403 => {
                let mut c = self.caches.lock().unwrap();
                if self.purge_gen.load(Ordering::Acquire) != started_gen {
                    return Err(Outcome::Unavailable(
                        "control plane response superseded by purge".into(),
                    ));
                }
                self.remember_locked(&mut c, body.user_id, &t.key(), None, None);
                return Err(Outcome::Unknown);
            }
            400 => {
                tracing::error!("control plane rejected request as malformed (400): gateway bug");
                return Err(Outcome::Unknown);
            }
            401 => {
                tracing::error!(
                    "ALERT configuration: control plane rejected the internal API request (401); \
                     check INTERNAL_API_SECRET, request signature, clock skew, or nonce replay"
                );
                return Err(Outcome::Unavailable(
                    "control plane: internal API request rejected (401)".into(),
                ));
            }
            other => {
                return Err(Outcome::Unavailable(format!(
                    "control plane: response {other}"
                )));
            }
        }
        let bytes = read_bounded(resp)
            .await
            .map_err(|why| Outcome::Unavailable(format!("control plane: {why}")))?;
        serde_json::from_slice(&bytes)
            .map_err(|_| Outcome::Unavailable("control plane: unreadable 200 response".into()))
    }

    async fn legacy_grant(
        &self,
        body: &RepoTokenRequest<'_>,
        t: &SaasTarget,
        started_gen: u64,
    ) -> Result<Grant, Outcome> {
        let parsed: RepoTokenResponse = self.request(TOKEN_PATH, body, t, started_gen).await?;
        let repo = t.repo.as_str();
        if !valid_tenant_id(&parsed.workspace_id) {
            return Err(Outcome::Unavailable(
                "control plane: invalid workspace_id".into(),
            ));
        }
        if parsed.repo != repo {
            return Err(Outcome::Unavailable(
                "control plane: returned repository differs from requested repository".into(),
            ));
        }
        let upstream_repo = match parsed.upstream_repo {
            Some(raw) if valid_upstream_repo(&raw) => raw,
            Some(_) => {
                return Err(Outcome::Unavailable(
                    "control plane: invalid upstream_repo".into(),
                ))
            }
            None => repo.to_string(),
        };
        if let Some(ws) = &t.workspace {
            if parsed.workspace_slug.as_deref() != Some(ws.as_str()) {
                return Err(Outcome::Unavailable(
                    "control plane: returned workspace differs from the requested one".into(),
                ));
            }
        }
        if !valid_branch(&parsed.branch) {
            return Err(Outcome::Unavailable("control plane: invalid branch".into()));
        }
        let now_unix = unix_now();
        let (token, token_life) = match (&parsed.token, &parsed.expires_at) {
            (Some(t), Some(exp)) => {
                if !valid_token(t) {
                    return Err(Outcome::Unavailable("control plane: invalid token".into()));
                }
                let Some(exp) = parse_rfc3339(exp) else {
                    return Err(Outcome::Unavailable(
                        "control plane: unreadable expires_at".into(),
                    ));
                };
                let left = exp - TOKEN_MARGIN.as_secs() as i64 - now_unix;
                let life = if left <= 0 {
                    Duration::ZERO
                } else {
                    self.cfg.token_ttl.min(Duration::from_secs(left as u64))
                };
                (Some(basic_token(t)), life)
            }
            (Some(t), None) => {
                if !valid_token(t) {
                    return Err(Outcome::Unavailable("control plane: invalid token".into()));
                }
                (Some(basic_token(t)), Duration::ZERO)
            }
            (None, _) => (None, Duration::ZERO),
        };
        let token = UpstreamToken {
            authorization: token.map(Secret::new),
        };
        Ok(Grant {
            workspace_id: parsed.workspace_id,
            upstream_repo,
            branch: parsed.branch,
            token,
            until: (!token_life.is_zero()).then(|| Instant::now() + token_life),
            scope: None,
            mint_guard: None,
        })
    }

    /// `key` is [`SaasTarget::key`].
    #[cfg(test)]
    fn remember(&self, subject: &str, key: &str, grant: Option<(String, String, String)>) {
        let mut c = self.caches.lock().unwrap();
        self.remember_locked(&mut c, subject, key, grant, None);
    }

    fn remember_locked(
        &self,
        c: &mut Caches,
        subject: &str,
        key: &str,
        grant: Option<(String, String, String)>,
        scope: Option<Scope>,
    ) {
        let now = Instant::now();
        let ttl = if grant.is_some() {
            self.cfg.membership_ttl
        } else {
            self.cfg.negative_ttl()
        };
        let key = (subject.to_string(), key.to_string());
        if c.memberships.len() >= MAX_MEMBERSHIPS && !c.memberships.contains_key(&key) {
            c.memberships.retain(|_, m| m.until > now);
            if c.memberships.len() >= MAX_MEMBERSHIPS {
                evict_oldest(&mut c.memberships, |m| m.at);
            }
        }
        c.memberships.insert(
            key,
            Membership {
                scope,
                grant,
                until: now + ttl,
                at: now,
            },
        );
    }

    #[cfg(test)]
    fn cache_sizes(&self) -> (usize, usize) {
        let c = self.caches.lock().unwrap();
        (c.memberships.len(), c.tokens.len())
    }

    #[cfg(test)]
    fn token_life(&self, ws: &str, repo: &str) -> Option<Duration> {
        let c = self.caches.lock().unwrap();
        c.tokens
            .get(&(ws.to_string(), repo.to_string()))
            .map(|t| t.until.saturating_duration_since(Instant::now()))
    }
}

fn evict_oldest<V>(map: &mut HashMap<(String, String), V>, at: impl Fn(&V) -> Instant) {
    if let Some(k) = map
        .iter()
        .min_by_key(|(_, v)| at(v))
        .map(|(k, _)| k.clone())
    {
        map.remove(&k);
    }
}

fn basic_token(token: &str) -> String {
    let raw = format!("{TOKEN_USER}:{token}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

fn resolution(ws: &str, repo: &str, branch: &str, token: &UpstreamToken) -> Resolution {
    Resolution {
        tenant: TenantContext {
            id: ws.to_string(),
            repo: repo.to_string(),
            branch: branch.to_string(),
        },
        upstream: UpstreamAccess {
            authorization: token
                .authorization
                .as_ref()
                .map(|value| value.expose().to_owned()),
        },
    }
}

/// Network error without the full URL or any headers.
fn request_signature(
    secret: &str,
    method: &str,
    path_and_query: &str,
    timestamp: &str,
    nonce: &str,
    body: &[u8],
) -> String {
    let body_sha = hex::encode(Sha256::digest(body));
    let canonical = format!("{method}\n{path_and_query}\n{timestamp}\n{nonce}\n{body_sha}");
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(canonical.as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".into()
    } else if e.is_connect() {
        "connection failed".into()
    } else if e.is_decode() || e.is_body() {
        "unreadable response".into()
    } else {
        "transport error".into()
    }
}

impl TenantResolver for ControlPlaneResolver {
    async fn pull_request(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), TenantError> {
        if identity.machine || !is_user_subject(&identity.external_subject) {
            return Err(TenantError::Unknown);
        }
        let request: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| TenantError::Unknown)?;
        let unavailable = || TenantError::Unavailable("review service unavailable".into());
        let bytes=serde_json::to_vec(&serde_json::json!({
            "workspace":tenant.id,"repo":tenant.repo,"sub":identity.external_subject,"iss":identity.issuer,"request":request
        })).map_err(|_|unavailable())?;
        let path = "/api/internal/pulls";
        let timestamp = unix_now().to_string();
        let nonce = format!("{:032x}", random::<u128>());
        let signature = request_signature(
            self.cfg.secret.expose(),
            "POST",
            path,
            &timestamp,
            &nonce,
            &bytes,
        );
        let mut response = self
            .http
            .post(format!("{}{path}", self.cfg.control_url))
            .timeout(Duration::from_secs(150))
            .bearer_auth(self.cfg.secret.expose())
            .header("content-type", "application/json")
            .header("x-gitfacet-timestamp", timestamp)
            .header("x-gitfacet-nonce", nonce)
            .header("x-gitfacet-signature", signature)
            .body(bytes)
            .send()
            .await
            .map_err(|_| unavailable())?;
        let status = response.status();
        if status.is_redirection()
            || response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_none_or(|s| !s.starts_with("application/json"))
        {
            return Err(unavailable());
        }
        let mut result = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if result.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(unavailable());
            }
            result.extend_from_slice(&chunk);
        }
        Ok((status.as_u16(), result))
    }

    fn name(&self) -> &'static str {
        "saas"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        let Some(t) = parse_target(target.repo_path.as_str()) else {
            return Err(TenantError::Unknown);
        };
        let subject = identity.external_subject.as_str();
        let valid_subject = if identity.machine {
            is_machine_subject(subject)
        } else {
            is_user_subject(subject)
        };
        if !valid_subject {
            return Err(TenantError::Unknown);
        }
        if let Some(r) = self.cached(subject, &t) {
            return r;
        }
        match self.shared_call(subject, &t).await {
            Outcome::Granted {
                workspace_id,
                upstream_repo,
                branch,
                token,
            } => Ok(resolution(&workspace_id, &upstream_repo, &branch, &token)),
            Outcome::Unknown => Err(TenantError::Unknown),
            Outcome::Unavailable(why) => Err(TenantError::Unavailable(why)),
        }
    }

    async fn upstream_denied(&self, tenant: &TenantContext) {
        let mut c = self.caches.lock().unwrap();
        self.bump_generation(&mut c);
        c.tokens.remove(&(tenant.id.clone(), tenant.repo.clone()));
        if c.refresh.len() < MAX_TOKENS {
            c.refresh.insert(tenant.repo.clone());
        }
        tracing::warn!(
            tenant = %tenant.id,
            "upstream token denied: evicted, next call will request a fresh token"
        );
    }

    async fn purge_repo(&self, tenant_id: &str, repository: &str) -> Result<(), String> {
        if !valid_tenant_id(tenant_id) || RepoPath::parse(repository).is_none() {
            return Err("invalid purge repository".into());
        }
        let mut caches = self
            .caches
            .lock()
            .map_err(|_| "tenant cache lock poisoned".to_string())?;
        self.bump_generation(&mut caches);
        let requested = repository.to_ascii_lowercase();
        let mut target_keys = caches
            .last_upstream
            .iter()
            .filter(|(target, entry)| {
                entry.workspace_id == tenant_id
                    && (*target == &requested
                        || target.ends_with(&format!("/gh/{requested}"))
                        || entry.upstream_repo == requested)
            })
            .map(|(target, _)| target.clone())
            .collect::<HashSet<_>>();
        target_keys.insert(requested.clone());
        let upstreams = caches
            .last_upstream
            .iter()
            .filter(|(target, entry)| {
                entry.workspace_id == tenant_id
                    && (target_keys.contains(*target) || entry.upstream_repo == requested)
            })
            .map(|(_, entry)| entry.upstream_repo.clone())
            .collect::<HashSet<_>>();
        caches.tokens.retain(|(workspace, repo), _| {
            workspace != tenant_id || (repo != &requested && !upstreams.contains(repo))
        });
        caches.memberships.retain(|(_, target), membership| {
            let target_matches =
                target_keys.contains(target) || target.ends_with(&format!("/gh/{requested}"));
            let workspace_matches = membership
                .grant
                .as_ref()
                .is_some_and(|(workspace, _, _)| workspace == tenant_id);
            let grant_matches =
                membership
                    .grant
                    .as_ref()
                    .is_some_and(|(workspace, upstream, _branch)| {
                        workspace == tenant_id
                            && (upstream == &requested || upstreams.contains(upstream))
                    });
            !(grant_matches
                || (target_matches && (workspace_matches || membership.grant.is_none())))
        });
        caches.last_upstream.retain(|target, entry| {
            !(entry.workspace_id == tenant_id
                && (target_keys.contains(target) || entry.upstream_repo == requested))
        });
        caches
            .refresh
            .retain(|key| key != &requested && !upstreams.contains(key));
        drop(caches);
        self.inflight
            .lock()
            .map_err(|_| "tenant inflight lock poisoned".to_string())?
            .retain(|(subject, target, _generation), _| {
                let _ = subject;
                !target_keys.contains(target)
                    && !target.ends_with(&format!("/gh/{requested}"))
                    && target != &requested
            });
        Ok(())
    }

    async fn purge_tenant(&self, tenant_id: &str) -> Result<(), String> {
        if !valid_tenant_id(tenant_id) {
            return Err("invalid purge workspace".into());
        }
        let mut caches = self
            .caches
            .lock()
            .map_err(|_| "tenant cache lock poisoned".to_string())?;
        self.bump_generation(&mut caches);
        let mut removed_targets = HashSet::new();
        let mut removed_upstreams = HashSet::new();
        let tenant_prefix = format!("{tenant_id}/");
        for (workspace, repo) in caches.tokens.keys() {
            if workspace == tenant_id {
                removed_upstreams.insert(repo.clone());
            }
        }
        for ((_, target), membership) in &caches.memberships {
            let mut matched = target.starts_with(&tenant_prefix);
            if let Some((workspace, upstream, _branch)) = &membership.grant {
                if workspace == tenant_id {
                    matched = true;
                    removed_upstreams.insert(upstream.clone());
                }
            }
            if matched {
                removed_targets.insert(target.clone());
            }
        }
        for (target, entry) in &caches.last_upstream {
            if entry.workspace_id == tenant_id || target.starts_with(&tenant_prefix) {
                removed_targets.insert(target.clone());
                removed_upstreams.insert(entry.upstream_repo.clone());
            }
        }
        caches
            .tokens
            .retain(|(workspace, _), _| workspace != tenant_id);
        caches.memberships.retain(|(_, target), membership| {
            !removed_targets.contains(target)
                && !target.starts_with(&tenant_prefix)
                && membership
                    .grant
                    .as_ref()
                    .is_none_or(|(workspace, _, _)| workspace != tenant_id)
        });
        caches.last_upstream.retain(|target, entry| {
            entry.workspace_id != tenant_id
                && !removed_targets.contains(target)
                && !removed_upstreams.contains(&entry.upstream_repo)
        });
        caches
            .refresh
            .retain(|key| !removed_targets.contains(key) && !removed_upstreams.contains(key));
        drop(caches);
        self.inflight
            .lock()
            .map_err(|_| "tenant inflight lock poisoned".to_string())?
            .retain(|(_, target, _generation), _| {
                !removed_targets.contains(target) && !target.starts_with(&tenant_prefix)
            });
        Ok(())
    }

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        let url = format!("{}/api/health", self.cfg.control_url);
        match self.http.get(&url).send().await {
            Ok(r) if r.status().as_u16() == 200 => Ok(None),
            Ok(r) => Err(TenantError::Unavailable(format!(
                "control plane: /api/health returned {}",
                r.status().as_u16()
            ))),
            Err(e) => Err(TenantError::Unavailable(format!(
                "control plane: /api/health: {}",
                describe(&e)
            ))),
        }
    }
}

impl ControlPlaneResolver {
    /// Advance the purge generation without ever wrapping. Callers hold `caches` while doing so.
    fn bump_generation(&self, caches: &mut Caches) {
        // New callers must never wait for a mint from the superseded generation.
        caches.mint_locks.clear();
        self.purge_gen
            .try_update(Ordering::AcqRel, Ordering::Acquire, |generation| {
                Some(generation.saturating_add(1))
            })
            .expect("saturating generation update always succeeds");
    }
}

#[cfg(test)]
mod tests;
