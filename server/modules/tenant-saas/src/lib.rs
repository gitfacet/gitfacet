//! Module `tenant-saas`: SaaS workspace resolution via the `web` control plane (plan §3.1).
//! Implements [`TenantResolver`] under the name `saas`.
//!
//! For each already-authenticated request, the gateway asks `web`
//! (`POST {GITFACET_CONTROL_URL}/api/internal/repo-token`, interface I4) whether the
//! subject (`user_…` or machine `mch_…`) has access to `owner/repo`, and receives the workspace ID, served branch,
//! and a GitHub installation token scoped to that repository.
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

use std::collections::{HashMap, HashSet};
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
/// Safety margin before the expiry reported by `web` (`expires_at`).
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

/// Token received from `web`: printable ASCII without whitespace, at most 4096 bytes.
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
    authorization: Option<String>,
}

#[derive(Clone)]
struct Membership {
    /// A grant holds (workspace ID, upstream repository, branch). `None` means denied.
    grant: Option<(String, String, String)>,
    until: Instant,
    at: Instant,
}

struct TokenEntry {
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
    /// Keep the workspace and last upstream per target path so refresh and tenant purges survive membership expiry.
    last_upstream: HashMap<String, LastUpstream>,
    /// Repositories whose next call will send `"refresh": true` (after `upstream_denied`).
    refresh: HashSet<(String, String)>,
    /// Monotonic purge watermark. The maps retain the latest sequence per scope.
    purge_seq: u64,
    min_evicted_seq: u64,
    last_tenant_purge: HashMap<String, u64>,
    last_repo_purge: HashMap<(String, String), u64>,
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
type FlightKey = (String, String, u64);

/// SaaS tenant resolver: one request per `(subject, repo)` to `web`, cached.
pub struct ControlPlaneResolver {
    cfg: SaasConfig,
    http: reqwest::Client,
    caches: Mutex<Caches>,
    inflight: Mutex<HashMap<FlightKey, Flight>>,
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

impl ControlPlaneResolver {
    pub fn from_env() -> Result<Self> {
        Self::new(SaasConfig::from_env()?)
    }

    pub fn new(cfg: SaasConfig) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .connect_timeout(cfg.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(ControlPlaneResolver {
            cfg,
            http,
            caches: Mutex::new(Caches::default()),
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
        let key = (ws.clone(), upstream_repo.clone());
        if c.refresh.contains(&key) {
            return None;
        }
        let t = c.tokens.get(&key)?;
        if t.until <= now {
            return None;
        }
        Some(Ok(resolution(ws, upstream_repo, branch, &t.token)))
    }

    fn generation_matches_locked(
        c: &Caches,
        started_seq: u64,
        workspace: &str,
        repository: &str,
    ) -> bool {
        started_seq >= c.min_evicted_seq
            && c.last_tenant_purge
                .get(workspace)
                .is_none_or(|sequence| *sequence <= started_seq)
            && c.last_repo_purge
                .get(&(workspace.to_string(), repository.to_string()))
                .is_none_or(|sequence| *sequence <= started_seq)
    }

    fn generation_matches_target(c: &Caches, key: &str, started_seq: u64) -> bool {
        started_seq >= c.min_evicted_seq
            && c.last_upstream.get(key).is_none_or(|entry| {
                Self::generation_matches_locked(
                    c,
                    started_seq,
                    &entry.workspace_id,
                    &entry.upstream_repo,
                )
            })
    }

    fn repo_purge_is_newer(
        c: &Caches,
        workspace: &str,
        repository: &str,
        started_seq: u64,
    ) -> bool {
        c.last_repo_purge
            .get(&(workspace.to_string(), repository.to_string()))
            .is_some_and(|sequence| *sequence > started_seq)
    }

    fn response_generation_matches(
        c: &Caches,
        started_seq: u64,
        target: &SaasTarget,
        workspace: &str,
        upstream_repo: &str,
    ) -> bool {
        Self::generation_matches_locked(c, started_seq, workspace, upstream_repo)
            && !Self::repo_purge_is_newer(c, workspace, upstream_repo, started_seq)
            && !Self::repo_purge_is_newer(c, workspace, &target.repo, started_seq)
            && !Self::repo_purge_is_newer(c, workspace, &target.key(), started_seq)
    }

    fn next_purge_seq(c: &mut Caches) -> u64 {
        c.purge_seq = c.purge_seq.saturating_add(1);
        c.purge_seq
    }

    fn remember_purge<K: Eq + std::hash::Hash + Clone>(
        map: &mut HashMap<K, u64>,
        key: K,
        sequence: u64,
    ) -> Option<u64> {
        map.insert(key, sequence);
        if map.len() > MAX_MEMBERSHIPS {
            if let Some((oldest_key, oldest_sequence)) = map
                .iter()
                .min_by_key(|(_, sequence)| **sequence)
                .map(|(key, seq)| (key.clone(), *seq))
            {
                map.remove(&oldest_key);
                return Some(oldest_sequence);
            }
        }
        None
    }

    fn record_tenant_purge(c: &mut Caches, tenant: &str) {
        let sequence = Self::next_purge_seq(c);
        let evicted = Self::remember_purge(&mut c.last_tenant_purge, tenant.to_string(), sequence);
        if let Some(evicted) = evicted {
            c.min_evicted_seq = c.min_evicted_seq.max(evicted);
        }
    }

    fn record_repo_purge(c: &mut Caches, tenant: &str, repository: &str) {
        let sequence = Self::next_purge_seq(c);
        let evicted = Self::remember_purge(
            &mut c.last_repo_purge,
            (tenant.to_string(), repository.to_string()),
            sequence,
        );
        if let Some(evicted) = evicted {
            c.min_evicted_seq = c.min_evicted_seq.max(evicted);
        }
    }

    /// Single network call at a time for the same key; concurrent callers share its result.
    async fn shared_call(&self, subject: &str, t: &SaasTarget) -> Outcome {
        let target = t.key();
        let started_seq = self.caches.lock().unwrap().purge_seq;
        let key = (subject.to_string(), target.clone(), started_seq);
        let cell = self
            .inflight
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let out = cell
            .get_or_init(|| async {
                // A concurrent call may have populated the caches in the meantime.
                match self.cached(subject, t) {
                    Some(Ok(r)) => Outcome::Granted {
                        workspace_id: r.tenant.id,
                        upstream_repo: r.tenant.repo,
                        branch: r.tenant.branch,
                        token: UpstreamToken {
                            authorization: r.upstream.authorization,
                        },
                    },
                    Some(Err(_)) => Outcome::Unknown,
                    None => self.call(subject, t, started_seq).await,
                }
            })
            .await
            .clone();
        let mut inflight = self.inflight.lock().unwrap();
        if inflight.get(&key).is_some_and(|c| Arc::ptr_eq(c, &cell)) {
            inflight.remove(&key);
        }
        out
    }

    /// `POST /api/internal/repo-token`, then update caches.
    async fn call(&self, subject: &str, t: &SaasTarget, started_seq: u64) -> Outcome {
        let repo = t.repo.as_str();
        let key = t.key();
        let refresh = {
            let c = self.caches.lock().unwrap();
            c.memberships
                .get(&(subject.to_string(), key.clone()))
                .and_then(|membership| membership.grant.as_ref())
                .is_some_and(|(workspace, upstream, _)| {
                    c.refresh.contains(&(workspace.clone(), upstream.clone()))
                })
                || c.last_upstream.get(&key).is_some_and(|entry| {
                    c.refresh
                        .contains(&(entry.workspace_id.clone(), entry.upstream_repo.clone()))
                })
        };
        let url = format!("{}/api/internal/repo-token", self.cfg.control_url);
        let body = RepoTokenRequest {
            user_id: subject,
            workspace: t.workspace.as_deref(),
            repo,
            refresh,
        };
        let mut attempt = 0;
        let resp = loop {
            attempt += 1;
            let body_bytes = match serde_json::to_vec(&body) {
                Ok(bytes) => bytes,
                Err(err) => {
                    return Outcome::Unavailable(format!(
                        "control plane: cannot encode request: {err}"
                    ))
                }
            };
            let timestamp = unix_now().to_string();
            let nonce = format!("{:032x}", random::<u128>());
            let signature = request_signature(
                self.cfg.secret.expose(),
                "POST",
                "/api/internal/repo-token",
                &timestamp,
                &nonce,
                &body_bytes,
            );
            let mut request = self
                .http
                .post(&url)
                .header(
                    reqwest::header::AUTHORIZATION,
                    format!("Bearer {}", self.cfg.secret.expose()),
                )
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body_bytes);
            if self.cfg.signing_required {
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
                    return Outcome::Unavailable(format!(
                        "control plane unreachable: {}",
                        describe(&e)
                    ))
                }
            }
        };
        let status = resp.status().as_u16();
        match status {
            200 => {}
            403 => {
                let mut caches = self.caches.lock().unwrap();
                if !Self::generation_matches_target(&caches, &key, started_seq) {
                    return Outcome::Unavailable(
                        "control plane response superseded by purge".into(),
                    );
                }
                self.remember_locked(&mut caches, subject, &key, None);
                return Outcome::Unknown;
            }
            400 => {
                tracing::error!("control plane rejected request as malformed (400): gateway bug");
                return Outcome::Unknown;
            }
            401 => {
                tracing::error!(
                    "ALERT configuration: control plane rejected the internal API request (401); \
                     check INTERNAL_API_SECRET, request signature, clock skew, or nonce replay"
                );
                return Outcome::Unavailable(
                    "control plane: internal API request rejected (401)".into(),
                );
            }
            other => {
                return Outcome::Unavailable(format!("control plane: response {other}"));
            }
        }
        let parsed: RepoTokenResponse = match resp.bytes().await {
            Ok(b) if b.len() <= 64 * 1024 => match serde_json::from_slice(&b) {
                Ok(p) => p,
                Err(_) => {
                    return Outcome::Unavailable("control plane: unreadable 200 response".into())
                }
            },
            Ok(_) => return Outcome::Unavailable("control plane: 200 response too large".into()),
            Err(e) => {
                return Outcome::Unavailable(format!(
                    "control plane: reading response: {}",
                    describe(&e)
                ))
            }
        };
        if !valid_tenant_id(&parsed.workspace_id) {
            return Outcome::Unavailable("control plane: invalid workspace_id".into());
        }
        if parsed.repo != repo {
            return Outcome::Unavailable(
                "control plane: returned repository differs from requested repository".into(),
            );
        }
        let upstream_repo = match parsed.upstream_repo {
            Some(raw) if valid_upstream_repo(&raw) => raw,
            Some(_) => return Outcome::Unavailable("control plane: invalid upstream_repo".into()),
            None => repo.to_string(),
        };
        if let Some(ws) = &t.workspace {
            if parsed.workspace_slug.as_deref() != Some(ws.as_str()) {
                return Outcome::Unavailable(
                    "control plane: returned workspace differs from the requested one".into(),
                );
            }
        }
        if !valid_branch(&parsed.branch) {
            return Outcome::Unavailable("control plane: invalid branch".into());
        }
        let now_unix = unix_now();
        let (token, token_life) = match (&parsed.token, &parsed.expires_at) {
            (Some(t), Some(exp)) => {
                if !valid_token(t) {
                    return Outcome::Unavailable("control plane: invalid token".into());
                }
                let Some(exp) = parse_rfc3339(exp) else {
                    return Outcome::Unavailable("control plane: unreadable expires_at".into());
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
                    return Outcome::Unavailable("control plane: invalid token".into());
                }
                (Some(basic_token(t)), Duration::ZERO)
            }
            (None, _) => (None, Duration::ZERO),
        };
        let token = UpstreamToken {
            authorization: token,
        };
        {
            let now = Instant::now();
            let mut c = self.caches.lock().unwrap();
            if !Self::response_generation_matches(
                &c,
                started_seq,
                t,
                &parsed.workspace_id,
                &upstream_repo,
            ) {
                return Outcome::Unavailable("control plane response superseded by purge".into());
            }
            if c.last_upstream.len() >= MAX_MEMBERSHIPS && !c.last_upstream.contains_key(&key) {
                if let Some(path) = c.last_upstream.keys().next().cloned() {
                    c.last_upstream.remove(&path);
                }
            }
            let previous_upstream = c.last_upstream.insert(
                key.clone(),
                LastUpstream {
                    workspace_id: parsed.workspace_id.clone(),
                    upstream_repo: upstream_repo.clone(),
                },
            );
            if refresh {
                c.refresh
                    .remove(&(parsed.workspace_id.clone(), upstream_repo.clone()));
                if let Some(previous) = previous_upstream {
                    c.refresh
                        .remove(&(previous.workspace_id, previous.upstream_repo));
                }
            }
            let token_key = (parsed.workspace_id.clone(), upstream_repo.clone());
            if token_life.is_zero() {
                c.tokens.remove(&token_key);
            } else {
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
                        until: now + token_life,
                        at: now,
                    },
                );
            }
            self.remember_locked(
                &mut c,
                subject,
                &key,
                Some((
                    parsed.workspace_id.clone(),
                    upstream_repo.clone(),
                    parsed.branch.clone(),
                )),
            );
        }
        Outcome::Granted {
            workspace_id: parsed.workspace_id,
            upstream_repo,
            branch: parsed.branch,
            token,
        }
    }

    /// `key` is [`SaasTarget::key`].
    #[cfg(test)]
    fn remember(&self, subject: &str, key: &str, grant: Option<(String, String, String)>) {
        let mut c = self.caches.lock().unwrap();
        self.remember_locked(&mut c, subject, key, grant);
    }

    fn remember_locked(
        &self,
        c: &mut Caches,
        subject: &str,
        key: &str,
        grant: Option<(String, String, String)>,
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
            authorization: token.authorization.clone(),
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

impl ControlPlaneResolver {
    async fn forward_control(
        &self,
        path: &str,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), TenantError> {
        let request: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| TenantError::Unknown)?;
        let unavailable = || TenantError::Unavailable("control plane unavailable".into());
        let bytes = serde_json::to_vec(&serde_json::json!({
            "workspace": tenant.id,
            "repo": tenant.repo,
            "sub": identity.external_subject,
            "iss": identity.issuer,
            "request": request
        }))
        .map_err(|_| unavailable())?;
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
        self.forward_control("/api/internal/pulls", tenant, identity, body)
            .await
    }

    async fn secret_request(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), TenantError> {
        if identity.machine || !is_user_subject(&identity.external_subject) {
            return Err(TenantError::Unknown);
        }
        self.forward_control("/api/internal/secrets", tenant, identity, body)
            .await
    }

    async fn record_branch_pushers(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        commits: &[String],
        person: &str,
    ) -> Result<Vec<String>, TenantError> {
        let mut inserted = Vec::new();
        for batch in commits.chunks(500) {
            let body = serde_json::to_vec(&serde_json::json!({"repo_id": tenant.repo, "commits": batch, "pusher_identity": person, "pusher_sub": identity.external_subject, "pusher_iss": identity.issuer})).map_err(|_| TenantError::Unavailable("control plane unavailable".into()))?;
            let response = self
                .forward_control("/api/internal/ci/branch-pushers", tenant, identity, &body)
                .await;
            let (status, bytes) = match response {
                Ok(pair) if (200..300).contains(&pair.0) => pair,
                Ok(_) | Err(_) => {
                    if !inserted.is_empty() {
                        let _ = self
                            .rollback_branch_pushers(tenant, identity, &inserted, person)
                            .await;
                    }
                    return Err(TenantError::Unavailable("control plane unavailable".into()));
                }
            };
            let _ = status;
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if let Some(values) = value.get("inserted").and_then(|v| v.as_array()) {
                    inserted.extend(values.iter().filter_map(|v| v.as_str().map(str::to_owned)));
                }
            }
        }
        Ok(inserted)
    }

    async fn rollback_branch_pushers(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        commits: &[String],
        person: &str,
    ) -> Result<(), TenantError> {
        for batch in commits.chunks(500) {
            let body = serde_json::to_vec(&serde_json::json!({"repo_id": tenant.repo, "commits": batch, "pusher_identity": person, "pusher_sub": identity.external_subject, "pusher_iss": identity.issuer, "action": "rollback"})).map_err(|_| TenantError::Unavailable("control plane unavailable".into()))?;
            let (status, _) = self
                .forward_control("/api/internal/ci/branch-pushers", tenant, identity, &body)
                .await?;
            if !(200..300).contains(&status) {
                return Err(TenantError::Unavailable("control plane unavailable".into()));
            }
        }
        Ok(())
    }

    async fn notify_ci_push(
        &self,
        tenant: &TenantContext,
        identity: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(), TenantError> {
        let (status, _) = self
            .forward_control("/api/internal/ci/dispatch", tenant, identity, body)
            .await?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(TenantError::Unavailable("control plane unavailable".into()))
        }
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
        Self::record_repo_purge(&mut c, &tenant.id, &tenant.repo);
        c.tokens.remove(&(tenant.id.clone(), tenant.repo.clone()));
        if c.refresh.len() < MAX_TOKENS {
            c.refresh.insert((tenant.id.clone(), tenant.repo.clone()));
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
        let requested = repository.to_ascii_lowercase();
        Self::record_repo_purge(&mut caches, tenant_id, &requested);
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
        caches.refresh.retain(|(workspace, key)| {
            workspace != tenant_id || (key != &requested && !upstreams.contains(key))
        });
        drop(caches);
        self.inflight
            .lock()
            .map_err(|_| "tenant inflight lock poisoned".to_string())?
            .retain(|(subject, target, _), _| {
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
        Self::record_tenant_purge(&mut caches, tenant_id);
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
            .retain(|(workspace, _upstream)| workspace != tenant_id);
        drop(caches);
        self.inflight
            .lock()
            .map_err(|_| "tenant inflight lock poisoned".to_string())?
            .retain(|(_, target, _), _| {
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

#[cfg(test)]
mod tests;
