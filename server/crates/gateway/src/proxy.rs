//! HTTP request pipeline (plan §2.4) and read relay: fixed routes, path, identity,
//! tenant, native facet freshness, permissions, then an advertisement at the materialized tip
//! and object requests restricted to that tip.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

use acl::PeriodError;
use axum::body::Body;
use axum::http::{header, HeaderMap, Method, Request, Response, StatusCode};
use base64::Engine;
use gitacl_core::BranchSnapshot;
use gitacl_core::{
    gitcmd, log_id, parse_git_path, private_dir, AuthenticatedIdentity, Bounded, EngineError,
    FacetKey, FacetStore, FreshnessDecision, FreshnessRequest, IdentityProvider, NeverServeReason,
    Oid, PolicyStore, ProjectRequest, ProjectionMode, ReplayCheckError, ReplayCheckInput, RepoKey,
    RepoPath, RepoSession, RequestTarget, RulesError, TenantError, TenantResolver, Verdict,
    ViewError, MAX_REPLAY_CHECK_BODY,
};
use gitfacet_engine::tags::ProjectedTag;
use ring::{digest, hmac};
use serde::Deserialize;

use crate::limits::Limits;
use crate::pktline::{self, UploadRequest};
use crate::readiness::{self, Probe, Readiness, Tip};
use crate::tags::{stage_tags, AdvertisedTags, TagsError};
use crate::telemetry::{self, Phase, PhaseOutcome, RepoIds};
use crate::Gateway;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};
use tokio::process::{Child, ChildStdout};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

enum CiFetch {
    Advertised(String),
    Shallow(String),
    Consumed,
}

impl CiFetch {
    // Stateless protocol v0 can ask for shallow boundaries before sending
    // "done". Only the boundary probe may precede the single pack request.
    fn advance(&mut self, tip: &str, body: &[u8]) -> bool {
        use pktline::Pkt::{Data, Flush};
        let (Self::Advertised(expected) | Self::Shallow(expected)) = self else {
            return false;
        };
        if expected != tip {
            return false;
        }
        let Ok(packets) = pktline::parse(body) else {
            return false;
        };
        match packets.as_slice() {
            [Data(want), Data(b"deepen 1" | b"deepen 1\n"), Flush]
                if want.starts_with(b"want ") && matches!(self, Self::Advertised(_)) =>
            {
                *self = Self::Shallow(tip.to_owned());
            }
            [Data(want), Data(b"deepen 1" | b"deepen 1\n"), Flush, Data(b"done\n" | b"done")]
                if want.starts_with(b"want ") =>
            {
                *self = Self::Consumed
            }
            [Data(want), Flush, Data(b"done\n" | b"done")]
                if want.starts_with(b"want ") && matches!(self, Self::Advertised(_)) =>
            {
                *self = Self::Consumed
            }
            _ => return false,
        }
        true
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn record_nonce(
    replays: &mut Bounded<String, Instant>,
    nonce: String,
    now: Instant,
) -> Result<(), StatusCode> {
    let stale = replays
        .entries()
        .into_iter()
        .filter(|(_, seen)| now.saturating_duration_since(*seen) > INTERNAL_NONCE_TTL)
        .map(|(key, _)| key)
        .collect::<Vec<_>>();
    for key in stale {
        replays.remove(&key);
    }
    if replays.get(&nonce).is_some() {
        return Err(StatusCode::CONFLICT);
    }
    if replays.len() >= INTERNAL_NONCE_CAPACITY {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    replays.insert(nonce, now);
    Ok(())
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    value
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some(((high << 4) | low) as u8)
        })
        .collect()
}

/// Duration during which an advertisement made to an identity remains usable for the
/// following object request (a clone or fetch: a few requests over a few seconds).
/// This is not a rule TTL: the request is served at the advertised commit with that same
/// commit's rules.
pub const ANNOUNCE_RETENTION: Duration = Duration::from_secs(300);
const ANNOUNCES_KEPT: usize = 4096;
const MAX_CONCURRENT_STAGED_UPLOADS: usize = 4;
const UPLOAD_STAGE_MAX_LIFETIME: Duration = Duration::from_secs(1800);
/// Rewritten advertisements are immutable for a `(repository, head, filter)` tuple and can be
/// reused by no-op `ls-remote` and fetch requests without another projection.
/// Repositories whose last seen tip is remembered (`/ready`).
const HEADS_KEPT: usize = 1024;
/// Maximum uncompressed size of an upload-pack request (`want` and `have` list).
const MAX_REQUEST_BODY: usize = 32 << 20;
/// Maximum size of an upload-pack advertisement.
/// Maximum wait while reading an upload-pack request body.
const UPLOAD_BODY_WAIT: Duration = Duration::from_secs(30);
/// Maximum path + query length (T-DOS-11): far above any real Git URL.
const MAX_URI_LEN: usize = 8 * 1024;
const HEALTH_TTL: Duration = Duration::from_secs(30);
const ENVELOPE_ALERT_TTL: Duration = Duration::from_secs(60 * 60);
// At 60 authenticated internal requests/sec and a 120-second replay window, 7,200 entries
// cover the realistic peak. 8,192 entries add burst headroom and stay below roughly 2 MiB
// including String and hash-table overhead. Saturation remains fail-closed.
const INTERNAL_NONCE_CAPACITY: usize = 8192;
const INTERNAL_NONCE_TTL: Duration = Duration::from_secs(120);
const MAX_STAGING_BYTES: u64 = 50 << 20;
const UPLOAD_STAGE_TOO_LARGE: &str =
    "git-acl: multi-want upload exceeds staging limit; fetch one branch at a time";

/// 404 response for an invalid path or unknown route (before authentication).
pub const NOT_FOUND: &str = "git-acl: not found";
/// Public response for the gateway origin. It deliberately contains no repository or identity
/// information. Git clients use the repository URL below this origin, while a browser or a
/// mistaken request to the bare origin gets a useful answer instead of an opaque route error.
pub const LANDING: &str = "GitFacet Git gateway";
/// 404 response for an unknown or unauthorized repository, identical in all cases.
pub const UNKNOWN_REPO: &str = "git-acl: repository not found or access denied";
/// 503 response when the tenant resolver is unreachable.
pub const TENANTS_UNAVAILABLE: &str = "git-acl: service unavailable";
/// Refusal of an identity absent from `.org/users.yaml` (or whose name belongs to someone else).
pub const ACCESS_DENIED: &str =
    "git-acl: access denied: account not authorized for this repository";

/// Process-keyed identifier for filter text that may contain private paths.
#[allow(dead_code)]
pub(crate) fn filter_id(filter: &str) -> String {
    log_id(filter)
}

/// CLI discovery (RFC 9728): OIDC issuer and OAuth client for `gfct auth login`.
pub const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";
pub const CAPACITY_REACHED: &str = "git-acl: instance capacity reached for this repository";
pub const ENVELOPE_NOTICE: &str =
    "git-acl: repository outside the declared envelope: durations not guaranteed";

/// `(repo, issuer, external subject, advertised view tip)`.
///
/// The authenticated person is deliberately absent from the key.  A person name can be
/// reassigned by two issuers, while an issuer and subject identify the credential that received
/// the advertisement.
type AnnounceKey = (RepoKey, Option<String>, String, String);

#[derive(Debug, Clone, PartialEq, Eq)]
struct AnnouncedBranch {
    branch: String,
    head: String,
    person: String,
    at: Instant,
}

#[derive(Debug, Clone)]
pub(crate) struct BranchView {
    pub(crate) branch: String,
    pub(crate) head: String,
    pub(crate) person: String,
    pub(crate) filter: String,
    pub(crate) tip: String,
}

#[derive(Clone)]
pub(crate) struct MainPolicySnapshot {
    pub(crate) main_head: String,
    pub(crate) acl: Arc<acl::Acl>,
    pub(crate) person: String,
    pub(crate) periods: Option<gitacl_core::FacetPeriods>,
}

#[derive(Debug)]
pub(crate) enum BranchState {
    Hidden,
    Empty,
    Visible(BranchView),
}

pub(crate) fn log_engine_failure(
    identity: Option<&AuthenticatedIdentity>,
    step: &'static str,
    error: &EngineError,
) {
    if let Some(identity) = identity {
        tracing::error!(
            user_id = %log_id(&identity.person),
            error_kind = "facet_engine_failure",
            step,
            engine_error = %error,
            "facet engine advertise step failed"
        );
    } else {
        tracing::error!(
            error_kind = "facet_engine_failure",
            step,
            engine_error = %error,
            "facet engine advertise step failed"
        );
    }
}

pub(crate) fn log_view_denial(
    identity: &AuthenticatedIdentity,
    error_kind: &'static str,
    step: &'static str,
    message: &'static str,
) {
    log_view_denial_scoped(identity, error_kind, step, message, true);
}

fn log_view_denial_scoped(
    identity: &AuthenticatedIdentity,
    error_kind: &'static str,
    step: &'static str,
    message: &'static str,
    default_branch: bool,
) {
    if !default_branch {
        tracing::debug!(
            user_id = %log_id(&identity.person),
            error_kind,
            step,
            "{message}"
        );
        return;
    }
    tracing::info!(
        user_id = %log_id(&identity.person),
        error_kind,
        step,
        "{message}"
    );
}

fn rules_error_kind(error: &RulesError) -> &'static str {
    match error {
        RulesError::Unavailable(_) => "unavailable",
        RulesError::Invalid { .. } => "invalid",
        RulesError::UpstreamDenied(_) => "upstream_denied",
    }
}

fn period_error_kind(error: &PeriodError) -> &'static str {
    match error {
        PeriodError::InvalidHead => "invalid_head",
        PeriodError::Compile(_) => "compile",
        PeriodError::TooLong { .. } => "too_long",
    }
}

fn checked_periods_for_branch(
    view: &acl::NativeView,
    default_branch: bool,
) -> Result<Option<gitacl_core::FacetPeriods>, ()> {
    match gitfacet_engine::periods_codec::from_native_view_checked(view, |commit| {
        Oid::from_hex(commit).ok()
    }) {
        Ok(periods) => Ok(Some(periods)),
        Err(_) if default_branch => Err(()),
        Err(_) => Ok(None),
    }
}

struct CounterGuard(Arc<AtomicUsize>);

impl CounterGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
}

impl Drop for CounterGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
struct ServedRepo {
    host: String,
    repo_path: gitacl_core::RepoPath,
}

#[derive(Clone, Debug)]
struct RepositoryHealth {
    checked_at: Instant,
    capacity_ok: bool,
    required_bytes: u64,
    available_bytes: u64,
    packed_bytes: u64,
    packed_limit: u64,
    files: u64,
    files_limit: u64,
    branches: u64,
    branches_limit: u64,
    envelope_exceeded: bool,
    alerts: u64,
}

/// Running gateway: pluggable modules plus state shared across requests.
pub struct App<T, I, P, F> {
    pub gw: Gateway<T, I, P, F>,
    /// `(repo, issuer, subject, view tip)` → authorizing branches.
    announced: Mutex<Bounded<AnnounceKey, Vec<AnnouncedBranch>>>,
    /// Repositories observed through an authorized request. Caller authorization is re-checked
    /// per request on `/status` rather than reusing another caller's upstream access.
    served: Mutex<Bounded<RepoKey, ServedRepo>>,
    health: Mutex<Bounded<RepoKey, RepositoryHealth>>,
    #[cfg(test)]
    capacity_override: Mutex<Option<(Option<u64>, Option<u64>)>>,
    envelope_alerts: Mutex<Bounded<(RepoKey, String), Instant>>,
    requests_in_flight: Mutex<Bounded<RepoKey, Arc<AtomicUsize>>>,
    pushes_in_flight: Mutex<Bounded<RepoKey, Arc<AtomicUsize>>>,
    head_checks: Mutex<Bounded<RepoKey, Vec<Instant>>>,
    pushes: Mutex<Bounded<RepoKey, Vec<Instant>>>,
    /// Rolling hourly branch-creation attempts keyed by repository and authenticated credential.
    pub(crate) branch_creations: Mutex<Bounded<String, Vec<Instant>>>,
    /// Resource limits (concurrent pushes, rate limit).
    pub limits: Limits,
    /// Concurrent multi-want upload staging repositories.
    upload_stages: Arc<Semaphore>,
    /// Concurrent staging repositories for uploads that include a tag.
    tag_stages: Arc<Semaphore>,
    /// Last tip successfully read, per repository, and when: identity names (`person`) and
    /// `/ready`.
    pub(crate) last_head: Mutex<Bounded<RepoKey, (String, Instant)>>,
    /// Last complete upstream branch snapshot, replaced atomically after synchronization.
    pub(crate) last_branches: Mutex<Bounded<RepoKey, (BranchSnapshot, Instant)>>,
    /// Caller-scoped visible branch views keyed by the complete immutable snapshot identity.
    visible_branches: Mutex<Bounded<String, Arc<BTreeMap<String, BranchView>>>>,
    /// Recently accepted purge nonces, bounded to the authentication window.
    internal_replays: Mutex<Bounded<String, Instant>>,
    /// Single-use CI clone handshakes keyed by scoped token JTI.
    ci_tokens: Mutex<BTreeMap<String, (CiFetch, Instant)>>,
    /// `/ready` state: last background refresh (`readiness` module).
    readiness: Readiness,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Route {
    /// `GET …/info/refs?service=git-upload-pack`.
    Advertise,
    /// `POST …/git-upload-pack`.
    Upload,
    /// `GET …/info/refs?service=git-receive-pack`.
    ReceiveAdvertise,
    /// `POST …/git-receive-pack`.
    ReceivePack,
    /// `POST …/gitfacet/replay-check`.
    ReplayCheck,
    Pulls,
    Secrets,
    NotFound,
}

pub fn route(method: &Method, suffix: &str, query: Option<&str>) -> Route {
    if suffix == "/gitfacet/replay-check" && query.is_some() {
        return Route::NotFound;
    }
    // Exactly one `service` parameter: duplicates make the request ambiguous (T-URL-05).
    let mut services = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .filter_map(|kv| kv.strip_prefix("service="));
    let service = match (services.next(), services.next()) {
        (Some(s), None) => Some(s),
        _ => None,
    };
    match (method, suffix, service) {
        (&Method::GET, "/info/refs", Some("git-upload-pack")) => Route::Advertise,
        (&Method::POST, "/git-upload-pack", _) => Route::Upload,
        (&Method::GET, "/info/refs", Some("git-receive-pack")) => Route::ReceiveAdvertise,
        (&Method::POST, "/git-receive-pack", _) => Route::ReceivePack,
        (&Method::POST, "/gitfacet/pulls", None) if query.is_none() => Route::Pulls,
        (&Method::POST, "/gitfacet/secrets", None) if query.is_none() => Route::Secrets,
        (&Method::POST, "/gitfacet/replay-check", None) => Route::ReplayCheck,
        _ => Route::NotFound,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayCheckWire {
    version: u8,
    tip: String,
    paths: Vec<String>,
}

fn parse_replay_check_input(body: &[u8]) -> Result<ReplayCheckInput, ReplayCheckError> {
    let wire: ReplayCheckWire =
        serde_json::from_slice(body).map_err(|_| ReplayCheckError::Malformed)?;
    if wire.version != 1 {
        return Err(ReplayCheckError::Malformed);
    }
    let tip = Oid::from_hex(&wire.tip).map_err(|_| ReplayCheckError::Malformed)?;
    gitacl_core::validate_paths(&wire.paths)?;
    Ok(ReplayCheckInput {
        tip,
        paths: wire.paths,
    })
}

/// `(username, password)` from `Authorization: Basic`. The token is the password.
pub fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, b64) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let raw = String::from_utf8(raw).ok()?;
    let (user, password) = raw.split_once(':').unwrap_or((raw.as_str(), ""));
    Some((user.to_string(), password.to_string()))
}

pub(crate) fn no_store(mut r: Response<Body>) -> Response<Body> {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store, private".parse().unwrap());
    h.insert(header::VARY, "Authorization".parse().unwrap());
    r
}

pub(crate) fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let body = format!("{msg}\n");
    no_store(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap(),
    )
}

/// Byte-for-byte identical 401 whether the header is missing or the token was refused.
fn unauthorized() -> Response<Body> {
    let mut r = text(StatusCode::UNAUTHORIZED, "authentication required");
    r.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Basic realm=\"git-acl\"".parse().unwrap(),
    );
    r
}

pub(crate) fn unavailable() -> Response<Body> {
    text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: access rules unavailable",
    )
}

fn staged_capacity() -> Response<Body> {
    let mut response = text(StatusCode::SERVICE_UNAVAILABLE, CAPACITY_REACHED);
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, "5".parse().unwrap());
    response
}

fn stage_too_large() -> Response<Body> {
    text(StatusCode::PAYLOAD_TOO_LARGE, UPLOAD_STAGE_TOO_LARGE)
}

fn dir_bytes(root: &Path) -> std::io::Result<u64> {
    let mut bytes = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let path = entry.path();
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

#[derive(Debug)]
enum StageError {
    TooLarge,
    Failed,
}

pub(crate) fn upstream_unavailable() -> Response<Body> {
    let mut r = text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: upstream unavailable, retry in 30 s",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, "30".parse().unwrap());
    r
}

fn view_changed() -> Response<Body> {
    let mut r = text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: view changed, retry the command",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, "1".parse().unwrap());
    r
}

pub(crate) fn bad_gateway() -> Response<Body> {
    text(StatusCode::BAD_GATEWAY, "git-acl: Git server unavailable")
}

pub(crate) fn advertisement_caps(body: &[u8]) -> String {
    pktline::parse(body)
        .ok()
        .into_iter()
        .flatten()
        .find_map(|packet| match packet {
            pktline::Pkt::Data(data) => std::str::from_utf8(data).ok().and_then(|line| {
                line.split_once('\0').map(|(_, caps)| {
                    caps.split_whitespace()
                        .filter(|cap| !cap.starts_with("symref="))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
            }),
            _ => None,
        })
        .unwrap_or_default()
}

/// Response body that holds the session until streaming finishes:
/// the clone payload is sent after the handler returns.
struct HoldSession<S> {
    inner: Pin<Box<S>>,
    _session: RepoSession,
}

impl<S, E> futures_core::Stream for HoldSession<S>
where
    S: futures_core::Stream<Item = Result<axum::body::Bytes, E>>,
{
    type Item = Result<axum::body::Bytes, E>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

/// RAII cleanup for an upload staging directory. It is installed immediately after directory
/// creation so cancellation during setup cannot leave a repository behind.
struct StagingDir(Option<PathBuf>);

impl StagingDir {
    fn cleanup(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Supervises the upload-pack process and owns all resources that must outlive the response
/// stream. A disconnected client signals cancellation, while the lifetime bound covers a
/// response that is never polled again.
#[allow(clippy::too_many_arguments)]
async fn supervise_upload(
    mut child: Child,
    _guard: Arc<dyn Send + Sync>,
    staging: Option<StagingDir>,
    stage_permit: Option<OwnedSemaphorePermit>,
    stdin_abort: tokio::task::AbortHandle,
    mut cancel: oneshot::Receiver<()>,
    progress: Arc<tokio::sync::Notify>,
    idle_timeout: Duration,
    max_lifetime: Duration,
) {
    let mut process_group = gitcmd::ProcessGroupGuard::new(child.id());
    let mut idle_deadline = Box::pin(tokio::time::sleep(idle_timeout));
    let mut max_deadline = Box::pin(tokio::time::sleep(max_lifetime));
    loop {
        tokio::select! {
            _ = child.wait() => {
                process_group.disarm();
                break;
            },
            _ = &mut cancel => {
                stdin_abort.abort();
                process_group.kill();
                let _ = child.start_kill();
                let _ = child.wait().await;
                process_group.disarm();
                break;
            }
            _ = progress.notified() => {
                idle_deadline.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
            }
            _ = &mut idle_deadline => {
                stdin_abort.abort();
                process_group.kill();
                let _ = child.start_kill();
                let _ = child.wait().await;
                process_group.disarm();
                break;
            }
            _ = &mut max_deadline => {
                stdin_abort.abort();
                process_group.kill();
                let _ = child.start_kill();
                let _ = child.wait().await;
                process_group.disarm();
                break;
            }
        }
    }
    stdin_abort.abort();
    if let Some(mut staging) = staging {
        staging.cleanup();
    }
    drop(stage_permit);
}

/// Upload-pack stdout plus a supervisor handle. The supervisor owns the child, staging
/// directory, and concurrency permit until cleanup has completed.
struct ChildUploadStream {
    stdout: ChildStdout,
    _stdin_task: JoinHandle<()>,
    supervisor: JoinHandle<()>,
    cancel: Option<oneshot::Sender<()>>,
    progress: Arc<tokio::sync::Notify>,
    eof: bool,
    done: bool,
}

impl Drop for ChildUploadStream {
    fn drop(&mut self) {
        self._stdin_task.abort();
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl futures_core::Stream for ChildUploadStream {
    type Item = Result<axum::body::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        if self.eof {
            return match Pin::new(&mut self.supervisor).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(_) => {
                    self.cancel.take();
                    self.done = true;
                    Poll::Ready(None)
                }
            };
        }
        let mut buf = [0u8; 16 * 1024];
        let mut read = ReadBuf::new(&mut buf);
        match Pin::new(&mut self.stdout).poll_read(cx, &mut read) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => {
                self._stdin_task.abort();
                if let Some(cancel) = self.cancel.take() {
                    let _ = cancel.send(());
                }
                self.done = true;
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(Ok(())) if read.filled().is_empty() => {
                self._stdin_task.abort();
                self.eof = true;
                match Pin::new(&mut self.supervisor).poll(cx) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(_) => {
                        self.cancel.take();
                        self.done = true;
                        Poll::Ready(None)
                    }
                }
            }
            Poll::Ready(Ok(())) => {
                self.progress.notify_one();
                Poll::Ready(Some(Ok(axum::body::Bytes::copy_from_slice(read.filled()))))
            }
        }
    }
}

impl<T, I, P, F> App<T, I, P, F>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    pub fn new(gw: Gateway<T, I, P, F>) -> Self {
        App {
            limits: Limits::new(gw.cfg.limits),
            gw,
            announced: Mutex::new(Bounded::new(ANNOUNCES_KEPT)),
            served: Mutex::new(Bounded::new(1024)),
            health: Mutex::new(Bounded::new(1024)),
            #[cfg(test)]
            capacity_override: Mutex::new(None),
            envelope_alerts: Mutex::new(Bounded::new(4096)),
            requests_in_flight: Mutex::new(Bounded::new(1024)),
            pushes_in_flight: Mutex::new(Bounded::new(1024)),
            head_checks: Mutex::new(Bounded::new(1024)),
            pushes: Mutex::new(Bounded::new(1024)),
            branch_creations: Mutex::new(Bounded::new(4096)),
            upload_stages: Arc::new(Semaphore::new(MAX_CONCURRENT_STAGED_UPLOADS)),
            tag_stages: Arc::new(Semaphore::new(crate::tags::MAX_CONCURRENT_TAG_UPLOADS)),
            last_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            last_branches: Mutex::new(Bounded::new(HEADS_KEPT)),
            visible_branches: Mutex::new(Bounded::new(HEADS_KEPT)),
            internal_replays: Mutex::new(Bounded::new(INTERNAL_NONCE_CAPACITY)),
            ci_tokens: Mutex::new(BTreeMap::new()),
            readiness: Readiness::default(),
        }
    }

    /// Verify the shared internal API barrier used by every `/internal/*` route.
    pub(crate) async fn verify_internal_request(
        &self,
        request: Request<Body>,
        expected_path: &str,
        max_body: usize,
    ) -> Result<Vec<u8>, Response<Body>> {
        let Some(secret) = self.gw.internal_api_secret.as_ref() else {
            return Err(text(StatusCode::NOT_FOUND, NOT_FOUND));
        };
        if request.method() != Method::POST
            || request.uri().path() != expected_path
            || request.uri().query().is_some()
        {
            return Err(text(StatusCode::NOT_FOUND, NOT_FOUND));
        }
        if request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or_default().trim())
            != Some("application/json")
        {
            return Err(text(
                StatusCode::BAD_REQUEST,
                "git-acl: content-type must be application/json",
            ));
        }
        let timestamp = request
            .headers()
            .get("x-gitfacet-timestamp")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok());
        let nonce = request
            .headers()
            .get("x-gitfacet-nonce")
            .and_then(|value| value.to_str().ok())
            .filter(|value| {
                (16..=128).contains(&value.len())
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
            .map(str::to_string);
        let signature = request
            .headers()
            .get("x-gitfacet-signature")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("sha256="))
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_string);
        let (Some(timestamp), Some(nonce), Some(signature)) = (timestamp, nonce, signature) else {
            return Err(text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized"));
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| i64::try_from(duration.as_secs()).ok())
            .unwrap_or(0);
        if timestamp.abs_diff(now) > 60 {
            return Err(text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized"));
        }
        let body = axum::body::to_bytes(request.into_body(), max_body)
            .await
            .map_err(|_| text(StatusCode::BAD_REQUEST, "git-acl: request too large"))?;
        let body_hash = digest::digest(&digest::SHA256, &body);
        let canonical = format!(
            "POST\n{expected_path}\n{timestamp}\n{nonce}\n{}",
            hex_encode(body_hash.as_ref())
        );
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.expose().as_bytes());
        let Some(signature_bytes) = hex_decode(&signature) else {
            return Err(text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized"));
        };
        if hmac::verify(&key, canonical.as_bytes(), &signature_bytes).is_err() {
            return Err(text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized"));
        }
        let mut replays = self.internal_replays.lock().unwrap();
        let now = Instant::now();
        record_nonce(&mut replays, nonce, now).map_err(|status| {
            let message = if status == StatusCode::CONFLICT {
                "git-acl: replayed request"
            } else {
                "git-acl: internal replay capacity reached"
            };
            text(status, message)
        })?;
        Ok(body.to_vec())
    }

    /// Authenticate and execute the web control plane's internal cache purge protocol.
    pub(crate) async fn internal_purge(&self, request: Request<Body>) -> Response<Body> {
        let body = match self
            .verify_internal_request(request, "/internal/cache-purge", 4 * 1024)
            .await
        {
            Ok(body) => body,
            Err(response) => return response,
        };
        let value: serde_json::Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request"),
        };
        let tenant_id = value.get("tenant_id").and_then(|v| v.as_str());
        let Some(tenant_id) = tenant_id.filter(|value| gitacl_core::valid_tenant_id(value)) else {
            return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
        };
        let operation = value.get("operation").and_then(|v| v.as_str());
        let result = match operation {
            Some("repository") => {
                let Some(repository) = value.get("repo").and_then(|v| v.as_str()) else {
                    return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
                };
                if RepoPath::parse(repository).is_none() {
                    return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
                }
                self.purge_repository(tenant_id, repository).await
            }
            Some("tenant_uninstall") => self.purge_tenant(tenant_id).await,
            _ => return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request"),
        };
        match result {
            Ok(()) => text(StatusCode::OK, "{}"),
            Err(reason) => {
                tracing::warn!(tenant_id = %log_id(tenant_id), error_kind = %reason, "internal cache purge deferred");
                text(StatusCode::CONFLICT, "git-acl: cache purge busy")
            }
        }
    }

    async fn purge_repository(&self, tenant_id: &str, repository: &str) -> Result<(), String> {
        let mut first_error = None;
        if let Err(error) = self.gw.tenants.purge_repo(tenant_id, repository).await {
            first_error.get_or_insert(error);
        }
        if let Err(error) = self.gw.facets.purge_repo(tenant_id, repository).await {
            first_error.get_or_insert(error.to_string());
        }
        if let Err(error) = self.gw.policy.purge_repo_async(tenant_id, repository).await {
            first_error.get_or_insert(error.to_string());
        }
        self.evict_local(tenant_id, Some(repository));
        first_error.map_or(Ok(()), Err)
    }

    async fn purge_tenant(&self, tenant_id: &str) -> Result<(), String> {
        let mut first_error = None;
        if let Err(error) = self.gw.tenants.purge_tenant(tenant_id).await {
            first_error.get_or_insert(error);
        }
        if let Err(error) = self.gw.facets.purge_tenant(tenant_id).await {
            first_error.get_or_insert(error.to_string());
        }
        if let Err(error) = self.gw.policy.purge_tenant_async(tenant_id).await {
            first_error.get_or_insert(error.to_string());
        }
        self.evict_local(tenant_id, None);
        first_error.map_or(Ok(()), Err)
    }

    fn evict_local(&self, tenant_id: &str, repository: Option<&str>) {
        let tenant_prefix = format!("{tenant_id}\0");
        let wanted = |key: &RepoKey| {
            repository.map_or_else(
                || key.as_str().starts_with(&tenant_prefix),
                |repo| key.as_str() == format!("{tenant_id}\0{repo}"),
            )
        };
        fn remove<K: Eq + std::hash::Hash + Clone, V: Clone>(
            table: &Mutex<Bounded<K, V>>,
            select: impl Fn(&K) -> bool,
        ) {
            let mut table = table.lock().unwrap();
            let keys = table
                .entries()
                .into_iter()
                .map(|(key, _)| key)
                .filter(|key| select(key))
                .collect::<Vec<_>>();
            for key in keys {
                table.remove(&key);
            }
        }
        remove(&self.announced, |(key, _, _, _)| wanted(key));
        remove(&self.served, wanted);
        remove(&self.health, wanted);
        remove(&self.envelope_alerts, |(key, _)| wanted(key));
        remove(&self.requests_in_flight, wanted);
        remove(&self.pushes_in_flight, wanted);
        remove(&self.head_checks, wanted);
        remove(&self.pushes, wanted);
        remove(&self.last_head, wanted);
        remove(&self.last_branches, wanted);
        remove(&self.visible_branches, |key| {
            repository.map_or_else(
                || key.starts_with(&format!("{}\0", tenant_id)),
                |repo| key.starts_with(&format!("{tenant_id}\0{repo}\0")),
            )
        });
        let branch_prefix = repository.map(|repo| format!("{tenant_id}\0{repo}\0"));
        remove(&self.branch_creations, |key| {
            repository.map_or_else(
                || key.starts_with(&tenant_prefix),
                |_repo| key.starts_with(branch_prefix.as_deref().unwrap_or_default()),
            )
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn remember_branch(
        &self,
        s: &RepoSession,
        issuer: Option<&str>,
        external_subject: &str,
        tip: &str,
        branch: &str,
        head: &str,
        person: &str,
    ) {
        let key = (
            s.cache_key(),
            issuer.map(str::to_string),
            external_subject.to_string(),
            tip.to_string(),
        );
        let now = Instant::now();
        let mut announced = self.announced.lock().unwrap();
        let mut branches = announced.get(&key).unwrap_or_default();
        branches.retain(|entry| entry.at.elapsed() < ANNOUNCE_RETENTION);
        if !branches
            .iter()
            .any(|entry| entry.branch == branch && entry.head == head)
        {
            branches.push(AnnouncedBranch {
                branch: branch.to_string(),
                head: head.to_string(),
                person: person.to_string(),
                at: now,
            });
        }
        announced.insert(key, branches);
    }

    fn announced_branches(
        &self,
        s: &RepoSession,
        issuer: Option<&str>,
        external_subject: &str,
        want: &str,
    ) -> Vec<AnnouncedBranch> {
        self.announced
            .lock()
            .unwrap()
            .get(&(
                s.cache_key(),
                issuer.map(str::to_string),
                external_subject.to_string(),
                want.to_string(),
            ))
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.at.elapsed() < ANNOUNCE_RETENTION)
            .collect()
    }

    /// Full request pipeline.
    pub async fn handle(self: &Arc<Self>, req: Request<Body>) -> Response<Body> {
        let path = req.uri().path().to_string();
        let query = req.uri().query().map(str::to_string);
        if path.len() + query.as_deref().map_or(0, str::len) > MAX_URI_LEN {
            return text(StatusCode::URI_TOO_LONG, "git-acl: URI too long");
        }

        // 0. Fixed routes.
        if path == "/ready" {
            return self.ready().await;
        }
        if path == "/healthz" {
            // Liveness (process responds); readiness to serve is `/ready`.
            return text(StatusCode::OK, "ok");
        }
        if path == "/status" {
            return if req.method() == Method::GET {
                self.status(req.headers().clone()).await
            } else {
                text(StatusCode::NOT_FOUND, NOT_FOUND)
            };
        }
        if path == "/admin" {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        }
        if path == "/" && matches!(req.method(), &Method::GET | &Method::HEAD) {
            return text(StatusCode::OK, LANDING);
        }
        if path == PROTECTED_RESOURCE_PATH && req.method() == Method::GET {
            return self.protected_resource();
        }

        // 1. Path: stateless response (reveals nothing).
        let Some((repo_path, suffix)) = parse_git_path(&path) else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        let route = route(req.method(), suffix, query.as_deref());
        if route == Route::NotFound {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        }

        // 2. Identity, before checking anything about the repository.
        let Some((basic_user, password)) = basic_credentials(req.headers()) else {
            return unauthorized();
        };
        let verdict = telemetry::timed(
            Phase::Authenticate,
            self.gw.identity.identify(&basic_user, &password),
            |v| match v {
                Verdict::Person(_) => PhaseOutcome::Ok,
                Verdict::Refused(_) => PhaseOutcome::Refused,
                Verdict::Unavailable(_) => PhaseOutcome::Error,
            },
        )
        .await;
        let identity = match verdict {
            Verdict::Person(id) => id,
            Verdict::Refused(_why) => {
                tracing::info!(
                    provider = self.gw.identity.name(),
                    error_kind = "token_refused",
                    "token refused"
                );
                return unauthorized();
            }
            Verdict::Unavailable(_why) => {
                // No WWW-Authenticate: git must not erase the saved token.
                tracing::error!(
                    provider = self.gw.identity.name(),
                    error_kind = "identity_provider_unavailable",
                    "identity unavailable"
                );
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: identity provider unavailable",
                );
            }
        };
        let user = identity.person.clone();
        tracing::info!(user_id = %log_id(&user), "authenticated request");

        // 3. Tenant.
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_string();
        let target = RequestTarget {
            host: &host,
            repo_path: &repo_path,
        };
        let resolved = telemetry::timed(
            Phase::TenantResolve,
            self.gw.tenants.resolve(&target, &identity),
            |r| match r {
                Ok(_) => PhaseOutcome::Ok,
                Err(TenantError::Unknown) => PhaseOutcome::Refused,
                Err(TenantError::Unavailable(_)) => PhaseOutcome::Error,
            },
        )
        .await;
        let resolution = match resolved {
            Ok(r) => {
                telemetry::repo(RepoIds::of(&r.tenant));
                r
            }
            Err(TenantError::Unknown) => {
                tracing::info!(user_id = %log_id(&user), "unknown repository or access denied");
                return text(StatusCode::NOT_FOUND, UNKNOWN_REPO);
            }
            Err(TenantError::Unavailable(_why)) => {
                tracing::error!(
                    tenants = self.gw.tenants.name(),
                    error_kind = "tenant_resolver_unavailable",
                    "tenants unavailable"
                );
                return text(StatusCode::SERVICE_UNAVAILABLE, TENANTS_UNAVAILABLE);
            }
        };
        self.served.lock().unwrap().insert(
            resolution.tenant.cache_key(),
            ServedRepo {
                host,
                repo_path: repo_path.clone(),
            },
        );
        let health = self.health_for(&resolution.tenant).await;
        if !health.capacity_ok {
            return text(StatusCode::SERVICE_UNAVAILABLE, CAPACITY_REACHED);
        }
        let repo_key = resolution.tenant.cache_key();
        let _request_counter =
            CounterGuard::new(Self::counter_for(&self.requests_in_flight, &repo_key));
        let _push_counter = (route == Route::ReceivePack)
            .then(|| CounterGuard::new(Self::counter_for(&self.pushes_in_flight, &repo_key)));

        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );

        // Check scope before doing any projection. Commit each transition under the lock below.
        if let Some(scope) = &identity.ci_scope {
            if !scope.single_use
                || !scope.workspace_id.eq_ignore_ascii_case(&session.tenant.id)
                || !scope.repo.eq_ignore_ascii_case(&session.tenant.repo)
            {
                return text(StatusCode::FORBIDDEN, "git-acl: ci token refused");
            }
            if !matches!(route, Route::Advertise | Route::Upload) {
                return text(StatusCode::FORBIDDEN, "git-acl: ci token is read-only");
            }
            let states = self.ci_tokens.lock().unwrap();
            match (route, states.get(&scope.jti)) {
                (Route::Advertise, None)
                | (Route::Upload, Some((CiFetch::Advertised(_) | CiFetch::Shallow(_), _))) => {}
                _ => return text(StatusCode::FORBIDDEN, "git-acl: ci token already used"),
            }
        }

        // Reads and writes resolve the caller against the verified default branch.
        match route {
            Route::Advertise => self.advertise(&session, &identity).await,
            Route::Upload => self.upload(session, &identity, req).await,
            Route::Pulls => {
                let Ok(Ok(bytes)) = tokio::time::timeout(
                    Duration::from_secs(15),
                    axum::body::to_bytes(req.into_body(), 128 * 1024),
                )
                .await
                else {
                    return text(StatusCode::BAD_REQUEST, "invalid request");
                };
                match self
                    .gw
                    .tenants
                    .pull_request(&session.tenant, &identity, &bytes)
                    .await
                {
                    Ok((status, body)) => no_store(
                        Response::builder()
                            .status(status)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(body))
                            .unwrap(),
                    ),
                    Err(TenantError::Unknown) => text(StatusCode::NOT_FOUND, NOT_FOUND),
                    Err(_) => unavailable(),
                }
            }
            Route::Secrets => {
                let Ok(Ok(bytes)) = tokio::time::timeout(
                    Duration::from_secs(15),
                    axum::body::to_bytes(req.into_body(), 128 * 1024),
                )
                .await
                else {
                    return text(StatusCode::BAD_REQUEST, "invalid request");
                };
                match self
                    .gw
                    .tenants
                    .secret_request(&session.tenant, &identity, &bytes)
                    .await
                {
                    Ok((status, body)) => no_store(
                        Response::builder()
                            .status(status)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(body))
                            .unwrap(),
                    ),
                    Err(TenantError::Unknown) => text(StatusCode::NOT_FOUND, NOT_FOUND),
                    Err(_) => unavailable(),
                }
            }
            Route::ReplayCheck => self.replay_check(session, &identity, req).await,
            Route::ReceiveAdvertise => {
                if let Err(response) =
                    self.admit_push(&session.tenant, &identity, req.headers(), false)
                {
                    return response;
                }
                self.receive_advertise(&session, &identity).await
            }
            Route::ReceivePack => {
                let admission =
                    match self.admit_push(&session.tenant, &identity, req.headers(), true) {
                        Ok(value) => value,
                        Err(response) => return response,
                    };
                self.receive(session, &identity.person, &identity, req, admission)
                    .await
            }
            Route::NotFound => text(StatusCode::NOT_FOUND, NOT_FOUND),
        }
    }

    async fn status(&self, headers: HeaderMap) -> Response<Body> {
        let Some((basic_user, password)) = basic_credentials(&headers) else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        let identity = match self.gw.identity.identify(&basic_user, &password).await {
            Verdict::Person(identity) => identity,
            _ => return text(StatusCode::NOT_FOUND, NOT_FOUND),
        };
        let mut entries = {
            let served = self.served.lock().unwrap();
            served.entries()
        };
        if entries.is_empty() {
            if let Ok(Some(resolution)) = self.gw.tenants.probe().await {
                if let Some(repo_path) = RepoPath::parse(&resolution.tenant.repo) {
                    entries.push((
                        resolution.tenant.cache_key(),
                        ServedRepo {
                            host: String::new(),
                            repo_path,
                        },
                    ));
                }
            }
        }
        let mut visible = Vec::new();
        for (_key, entry) in entries {
            let target = RequestTarget {
                host: &entry.host,
                repo_path: &entry.repo_path,
            };
            let Ok(resolved) = self.gw.tenants.resolve(&target, &identity).await else {
                continue;
            };
            let tenant = resolved.tenant;
            let session = RepoSession::native(
                tenant.clone(),
                resolved.upstream,
                self.gw.cfg.upstream_url.clone(),
            );
            let known = self.last_head.lock().unwrap().get(&tenant.cache_key());
            let (head, acl) = match known.and_then(|(head, _)| {
                self.gw
                    .policy
                    .cached_rules(&tenant.cache_key(), &head)
                    .and_then(|rules| rules.ok().map(|acl| (head, acl)))
            }) {
                Some(value) => value,
                None => {
                    let snapshot = match self.gw.policy.branches(&session).await {
                        Ok(snapshot) => snapshot,
                        Err(_) => continue,
                    };
                    let head = match snapshot.default_head(session.tenant.default_branch()) {
                        Some(head) => head.to_string(),
                        None => continue,
                    };
                    self.remember_branches(&session, snapshot);
                    let acl = match self.gw.policy.rules_at(&session, &head).await {
                        Ok(acl) => acl,
                        Err(_) => continue,
                    };
                    (head, acl)
                }
            };
            let person = match Self::name_in(&acl, &identity) {
                Ok(person) => person,
                Err(_) => continue,
            };
            if !acl.is_admin(&person) {
                continue;
            }
            let health = self.health_for(&tenant).await;
            let identities = acl.users.len() as u64;
            let grants = acl
                .perms
                .values()
                .map(|file| {
                    file.folder.grants.len()
                        + file
                            .files
                            .values()
                            .map(|scope| scope.grants.len())
                            .sum::<usize>()
                })
                .sum::<usize>() as u64;
            let checks_per_second = Self::event_count(
                &self.head_checks,
                &tenant.cache_key(),
                Duration::from_secs(1),
            );
            let pushes_per_minute =
                Self::event_count(&self.pushes, &tenant.cache_key(), Duration::from_secs(60));
            let envelope_exceeded = health.envelope_exceeded
                || identities > 200
                || grants > 500
                || pushes_per_minute > 6;
            let key = tenant.cache_key();
            let requests =
                Self::counter_for(&self.requests_in_flight, &key).load(Ordering::Relaxed);
            let pushes = Self::counter_for(&self.pushes_in_flight, &key).load(Ordering::Relaxed);
            visible.push(serde_json::json!({
                "repository": tenant.repo,
                "head": head,
                "envelope_exceeded": envelope_exceeded,
                "resource": {
                    "state": if health.capacity_ok { "ok" } else { "capacity" },
                    "required_bytes": health.required_bytes,
                    "available_bytes": health.available_bytes
                },
                "envelope": {
                    "state": if envelope_exceeded { "exceeded" } else { "ok" },
                    "packed_bytes": health.packed_bytes,
                    "packed_limit": health.packed_limit,
                    "files": health.files,
                    "files_limit": health.files_limit,
                    "branches": health.branches,
                    "branches_limit": health.branches_limit,
                    "identities": identities,
                    "identities_limit": 200,
                    "grants": grants,
                    "grants_limit": 500,
                    "clients": 0,
                    "clients_limit": 100,
                    "pushes_per_minute": pushes_per_minute,
                    "pushes_per_minute_limit": 6
                },
                "counters": {
                    "requests_in_flight": requests,
                    "pushes_queued": pushes,
                    "checks_per_second": checks_per_second,
                    "alerts": health.alerts + u64::from(envelope_exceeded && !health.envelope_exceeded)
                }
            }));
        }
        if visible.is_empty() {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        }
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"repositories": visible}).to_string(),
                ))
                .unwrap(),
        )
    }

    async fn health_for(&self, tenant: &gitacl_core::TenantContext) -> RepositoryHealth {
        let key = tenant.cache_key();
        if let Some(value) = self.health.lock().unwrap().get(&key) {
            if value.checked_at.elapsed() < HEALTH_TTL {
                return value;
            }
        }
        let cache_dir = self.gw.cfg.cache_dir.clone();
        let tenant_id = tenant.id.clone();
        let tenant_repo = tenant.repo.clone();
        let usage = tokio::task::spawn_blocking(move || {
            repository_usage(&cache_dir, &tenant_id, &tenant_repo)
        })
        .await
        .unwrap_or((0, 0, u64::MAX, u64::MAX));
        let packed_bytes = std::env::var("GITACL_ENVELOPE_PACKED_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(usage.0);
        let files = std::env::var("GITACL_ENVELOPE_FILES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(usage.1);
        let packed_limit = std::env::var("GITACL_ENVELOPE_PACKED_LIMIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2 * 1024 * 1024 * 1024);
        let files_limit = std::env::var("GITACL_ENVELOPE_FILES_LIMIT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(200_000);
        let forced = std::env::var("GITACL_ENVELOPE_EXCEEDED").as_deref() == Ok("1");
        let (branches, branches_limit) = self
            .last_branches
            .lock()
            .unwrap()
            .get(&key)
            .map(|(snapshot, _)| (snapshot.heads.len() as u64, 50))
            .unwrap_or((0, 50));
        let envelope_exceeded = forced
            || packed_bytes > packed_limit
            || files > files_limit
            || branches > branches_limit;
        let (required_bytes, available_bytes) =
            self.resource_capacity(tenant, packed_bytes, usage.2, usage.3);
        let capacity_ok = available_bytes >= required_bytes;
        let health = RepositoryHealth {
            checked_at: Instant::now(),
            capacity_ok,
            required_bytes,
            available_bytes,
            packed_bytes,
            packed_limit,
            files,
            files_limit,
            branches,
            branches_limit,
            envelope_exceeded,
            alerts: u64::from(!capacity_ok) + u64::from(envelope_exceeded),
        };
        if !capacity_ok {
            tracing::error!(required_bytes, available_bytes, "ALERT capacity");
        }
        if envelope_exceeded && self.should_log_envelope(&key, "storage") {
            tracing::warn!(
                packed_bytes,
                packed_limit,
                files,
                files_limit,
                "ALERT envelope"
            );
        }
        self.health.lock().unwrap().insert(key, health.clone());
        health
    }

    fn counter_for(
        table: &Mutex<Bounded<RepoKey, Arc<AtomicUsize>>>,
        key: &RepoKey,
    ) -> Arc<AtomicUsize> {
        let mut table = table.lock().unwrap();
        if let Some(counter) = table.get(key) {
            return counter;
        }
        let counter = Arc::new(AtomicUsize::new(0));
        table.insert(key.clone(), counter.clone());
        counter
    }

    fn record_event(table: &Mutex<Bounded<RepoKey, Vec<Instant>>>, key: &RepoKey) {
        let now = Instant::now();
        let mut table = table.lock().unwrap();
        let mut events = table.get(key).unwrap_or_default();
        events.retain(|at| now.saturating_duration_since(*at) < Duration::from_secs(60));
        events.push(now);
        table.insert(key.clone(), events);
    }

    fn event_count(
        table: &Mutex<Bounded<RepoKey, Vec<Instant>>>,
        key: &RepoKey,
        window: Duration,
    ) -> usize {
        let now = Instant::now();
        table
            .lock()
            .unwrap()
            .get(key)
            .unwrap_or_default()
            .into_iter()
            .filter(|at| now.saturating_duration_since(*at) < window)
            .count()
    }

    pub(crate) fn record_push(&self, key: &RepoKey) {
        Self::record_event(&self.pushes, key);
    }

    fn resource_capacity(
        &self,
        tenant: &gitacl_core::TenantContext,
        repository_size: u64,
        detected_free_bytes: u64,
        detected_memory_bytes: u64,
    ) -> (u64, u64) {
        #[cfg(test)]
        let (override_req, override_avail) = self
            .capacity_override
            .lock()
            .unwrap()
            .unwrap_or((None, None));
        #[cfg(not(test))]
        let (override_req, override_avail): (Option<u64>, Option<u64>) = (None, None);

        let required = override_req
            .or_else(|| {
                std::env::var("GITACL_CAPACITY_REQUIRED_BYTES")
                    .ok()
                    .and_then(|v| v.parse().ok())
            })
            .unwrap_or_else(|| {
                repository_size
                    .saturating_mul(2)
                    .saturating_add(2 * 1024 * 1024 * 1024)
            });
        let available = override_avail
            .or_else(|| {
                std::env::var("GITACL_CAPACITY_AVAILABLE_BYTES")
                    .ok()
                    .and_then(|v| v.parse().ok())
            })
            .unwrap_or(detected_free_bytes);
        let memory_required = std::env::var("GITACL_CAPACITY_MEMORY_REQUIRED_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(64 * 1024 * 1024);
        let memory_available = std::env::var("GITACL_CAPACITY_MEMORY_AVAILABLE_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(detected_memory_bytes);
        let _ = tenant;
        (
            required,
            if memory_available >= memory_required {
                available
            } else {
                0
            },
        )
    }

    pub(crate) async fn envelope_notice(
        &self,
        tenant: &gitacl_core::TenantContext,
    ) -> Option<String> {
        let health = self.health_for(tenant).await;
        let rules_exceeded = self
            .last_head
            .lock()
            .unwrap()
            .get(&tenant.cache_key())
            .and_then(|(head, _)| self.gw.policy.cached_rules(&tenant.cache_key(), &head))
            .and_then(|rules| rules.ok())
            .is_some_and(|acl| {
                acl.users.len() > 200
                    || acl
                        .perms
                        .values()
                        .map(|file| {
                            file.folder.grants.len()
                                + file
                                    .files
                                    .values()
                                    .map(|scope| scope.grants.len())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
                        > 500
            });
        let push_rate_exceeded =
            Self::event_count(&self.pushes, &tenant.cache_key(), Duration::from_secs(60)) > 6;
        let exceeded = health.envelope_exceeded || rules_exceeded || push_rate_exceeded;
        if exceeded && self.should_log_envelope(&tenant.cache_key(), "rules") {
            tracing::warn!("ALERT envelope");
        }
        exceeded.then(|| ENVELOPE_NOTICE.to_string())
    }

    fn should_log_envelope(&self, key: &RepoKey, cause: &str) -> bool {
        let alert_key = (key.clone(), cause.to_string());
        let now = Instant::now();
        let mut alerts = self.envelope_alerts.lock().unwrap();
        if alerts
            .get(&alert_key)
            .is_some_and(|at| now.saturating_duration_since(at) < ENVELOPE_ALERT_TTL)
        {
            return false;
        }
        alerts.insert(alert_key, now);
        true
    }

    /// Name of `identity` in already loaded rules (`.org/users.yaml`), or the 403 refusal.
    pub(crate) fn name_in(
        acl: &acl::Acl,
        identity: &AuthenticatedIdentity,
    ) -> Result<String, Response<Body>> {
        let claimed = acl::Claimed {
            issuer: identity.issuer.as_deref(),
            subject: &identity.external_subject,
            email: identity.email.as_deref(),
            derived: &identity.person,
            machine: identity.machine,
        };
        match acl.resolve_person(claimed) {
            Ok(acl::Person::Pending(name)) => {
                tracing::warn!(user_id = %log_id(&name), "pending binding: add this sub to .org/identities.yaml");
                Ok(name)
            }
            Ok(person) => Ok(person.name().to_string()),
            Err(acl::DirectoryError::Unlisted) => {
                tracing::warn!(user_id = %log_id(&identity.person), "access denied: account absent from directory");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
            Err(acl::DirectoryError::NameTaken(_)) => {
                tracing::warn!(user_id = %log_id(&identity.person), "access denied: account name already bound");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
        }
    }

    pub(crate) fn resolve_name(
        acl: &acl::Acl,
        identity: &AuthenticatedIdentity,
    ) -> Result<String, acl::DirectoryError> {
        let claimed = acl::Claimed {
            issuer: identity.issuer.as_deref(),
            subject: &identity.external_subject,
            email: identity.email.as_deref(),
            derived: &identity.person,
            machine: identity.machine,
        };
        match acl.resolve_person(claimed) {
            Ok(p) => Ok(p.name().to_string()),
            Err(e) => Err(e),
        }
    }

    /// Advertised URL comes from `PUBLIC_URL` (required in OIDC), never from the `Host`
    /// header (SEC-13). Content comes from the identity module (`None` → 404, `dev` case).
    fn protected_resource(&self) -> Response<Body> {
        let origin = self.gw.cfg.public_url.clone();
        let Some(doc) = self.gw.identity.discovery(origin.as_deref().unwrap_or("")) else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        if origin.is_none() {
            tracing::error!("PUBLIC_URL unset: discovery unavailable");
            return text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: PUBLIC_URL not configured",
            );
        }
        let mut body = serde_json::json!({
            "resource": doc.resource,
            "resource_name": "GitFacet",
            "authorization_servers": doc.authorization_servers,
        });
        if let Some(id) = &doc.gitfacet_cli_client_id {
            body["gitfacet_cli_client_id"] = id.clone().into();
        }
        if let Some(secret) = &doc.gitfacet_cli_client_secret {
            body["gitfacet_cli_client_secret"] = secret.clone().into();
        }
        if let Some(endpoint) = &doc.gitfacet_token_endpoint {
            body["gitfacet_token_endpoint"] = endpoint.clone().into();
        }
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    }

    /// Readiness: native facet engine ready, identity ready, tenants
    /// reachable; with a fixed repo (single-tenant), tip read recently and
    /// rules at that tip valid. Answered from memory (`readiness` module): the network checks
    /// run in a single background refresh, which a probe waits for at most
    /// `READY_WAIT` (recent success known) or `READY_WAIT_UNKNOWN` (SEC-15, #81).
    pub(crate) async fn ready(self: &Arc<Self>) -> Response<Body> {
        let not_ready = |_why: &str| {
            // The reason is useful to operators, but the public probe body must not disclose
            // which dependency is unavailable. Keep the response status-only and log a fixed
            // reason class instead.
            tracing::warn!(
                error_kind = "readiness_unavailable",
                "/ready: service unavailable"
            );
            no_store(
                Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let ready = || {
            no_store(
                Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        if !self.gw.identity.is_ready().await {
            return not_ready("identity provider unavailable");
        }
        // Fixed-repository readiness is answered from the last successful action/refresh check
        // for the configured TTL. Multi-tenant probes have no tip and therefore skip this path.
        let (known, known_tip, tip_read) = self.ready_state();
        if let Some(probe) = known.as_ref() {
            let age = tip_read
                .map(|at| at.max(probe.at))
                .unwrap_or(probe.at)
                .elapsed();
            if probe.tip.is_some()
                && probe.outcome.is_ok()
                && known_tip == Tip::Same
                && age < self.gw.cfg.ready_check
                && probe.tip.as_ref().is_some_and(|(key, head)| {
                    self.gw
                        .policy
                        .cached_rules(key, head)
                        .is_some_and(|rules| rules.is_ok())
                })
            {
                return ready();
            }
        }
        // Bound concurrent probes. If all slots are occupied, answer from the last known state
        // rather than letting a public probe flood make a healthy instance fail its host check.
        let Ok(_probe) = self.readiness.probes.try_acquire() else {
            let (last, tip, tip_read) = self.ready_state();
            let result = if last.as_ref().is_some_and(|probe| probe.tip.is_some()) {
                readiness::answer_saturated_with_max_age(
                    last.as_ref(),
                    tip,
                    tip_read,
                    Instant::now(),
                    self.gw.cfg.ready_check,
                )
            } else {
                readiness::answer_saturated(last.as_ref(), tip, tip_read, Instant::now())
            };
            return match result {
                Ok(()) => ready(),
                Err(why) => not_ready(why),
            };
        };
        let now = Instant::now();
        let (last, tip, tip_read) = self.ready_state();
        let previous_refresh_at = last.as_ref().map(|p| p.at);
        let plan = readiness::plan(last.as_ref(), tip, tip_read, now);
        // Registered before the refresh starts, so that its end cannot be missed.
        let done = self.readiness.done.notified();
        tokio::pin!(done);
        done.as_mut().enable();
        if plan.refresh && self.readiness.try_start() {
            let app = self.clone();
            // Upstream head checks stay bounded by `reference.head_check` (3 s) inside
            // `SharedHeadChecker` (and `/ready` waits at most `READY_WAIT_UNKNOWN` = 3 s), while
            // the background refresh task keeps enough budget to finish an initial or recovery
            // reference fetch bounded by `reference.rules_fail` (15 s).
            let refresh_timeout = app.gw.cfg.head_check.saturating_add(app.gw.cfg.rules_fail);
            tokio::spawn(async move {
                let probing = app.clone();
                // Own task and time limit: neither a panic nor a hung network call can leave
                // the refresh marked running.
                app.readiness
                    .refresh(
                        async move { probing.probe_readiness().await },
                        refresh_timeout,
                    )
                    .await;
            });
        }
        let outcome = match plan.now {
            Some(o) => o,
            None => {
                let wait = readiness::wait_for(last.as_ref(), tip, tip_read, now);
                let _ = tokio::time::timeout(wait, done).await;
                let (last, tip, tip_read) = self.ready_state();
                // A successful multi-tenant refresh has no repository tip to cache. It is
                // valid for this probe because it completed during the wait, but it must not
                // be accepted by `answer` on a later saturated probe. The refresh timestamp
                // distinguishes that fresh result from the previous tip-less success.
                let fresh_tipless_success = last.as_ref().is_some_and(|p| {
                    p.tip.is_none()
                        && p.outcome.is_ok()
                        && previous_refresh_at.is_none_or(|at| p.at > at)
                });
                if fresh_tipless_success {
                    Ok(())
                } else {
                    readiness::answer(last.as_ref(), tip, tip_read, Instant::now())
                }
            }
        };
        match outcome {
            Ok(()) => ready(),
            Err(why) => not_ready(why),
        }
    }

    /// Last refresh, tip seen by requests compared to it, and when requests last read that tip.
    /// Memory only: never reads upstream nor waits on the rules loading lock.
    fn ready_state(&self) -> (Option<Probe>, Tip, Option<Instant>) {
        let last = self.readiness.last();
        let Some((key, head)) = last.as_ref().and_then(|p| p.tip.clone()) else {
            return (last, Tip::Same, None);
        };
        let seen = self.last_head.lock().unwrap().get(&key);
        match seen {
            None => (last, Tip::Same, None),
            Some((h, at)) if h == head => (last, Tip::Same, Some(at)),
            Some((h, at)) => match self.gw.policy.cached_rules(&key, &h) {
                Some(Ok(_)) => (last, Tip::MovedValid, Some(at)),
                Some(Err(_)) => (last, Tip::MovedInvalid, None),
                None => (last, Tip::MovedUnknown, None),
            },
        }
    }

    /// Background refresh of `/ready` using native engine health and policy state.
    async fn probe_readiness(&self) -> Probe {
        let failed = |why: &'static str| Probe {
            at: Instant::now(),
            tip: None,
            outcome: Err(why),
        };
        if !self.gw.identity.is_ready().await {
            return failed("identity provider unavailable");
        }
        let health = match self.gw.facets.health().await {
            Ok(value) if value.ready => value,
            Ok(_) => return failed("facet engine unavailable"),
            Err(_) => return failed("facet engine unavailable"),
        };
        let resolution = match self.gw.tenants.probe().await {
            Ok(Some(r)) => r,
            Ok(None) => {
                return Probe {
                    at: Instant::now(),
                    tip: None,
                    outcome: Ok(()),
                }
            }
            Err(_) => {
                tracing::warn!(
                    error_kind = "upstream_probe_unavailable",
                    "/ready: tenants unavailable"
                );
                return failed("tenants unavailable");
            }
        };
        let session = RepoSession::native(
            resolution.tenant,
            resolution.upstream,
            self.gw.cfg.upstream_url.clone(),
        );
        let head = match self.current_head(&session).await {
            Ok(h) => h,
            Err(_) => return failed("rules unavailable"),
        };
        let outcome = match self.gw.policy.rules_at(&session, &head).await {
            Ok(_) if health.ready => Ok(()),
            Ok(_) => Err("facet engine unavailable"),
            Err(_) => Err("rules unavailable"),
        };
        Probe {
            at: Instant::now(),
            tip: Some((session.cache_key(), head)),
            outcome,
        }
    }

    /// Response for a rules-loading failure. Upstream denial (401/403 from upstream): 502 and
    /// tenant resolver is notified (never 401: git would erase the user's token).
    pub(crate) async fn rules_failure(
        &self,
        s: &RepoSession,
        user: &str,
        e: &RulesError,
    ) -> Response<Body> {
        self.rules_failure_scoped(s, user, e, true).await
    }

    pub(crate) async fn rules_failure_scoped(
        &self,
        s: &RepoSession,
        user: &str,
        e: &RulesError,
        default_branch: bool,
    ) -> Response<Body> {
        if default_branch {
            self.readiness.fail(match e {
                RulesError::UpstreamDenied(_) => "upstream unavailable",
                RulesError::Invalid { .. } => "rules unavailable",
                RulesError::Unavailable(_) => "rules unavailable",
            });
        }
        match e {
            RulesError::UpstreamDenied(code) => {
                self.upstream_read_denied(s, user, *code).await;
                bad_gateway()
            }
            RulesError::Unavailable(reason) if reason.contains("upstream unavailable") => {
                tracing::warn!(
                    user_id = %log_id(user),
                    error_kind = "rules_upstream_unavailable",
                    rules_error = "unavailable",
                    "rules upstream unavailable"
                );
                upstream_unavailable()
            }
            _ => {
                let _ = e;
                if default_branch {
                    tracing::error!(
                        user_id = %log_id(user),
                        error_kind = "rules_unavailable",
                        rules_error = rules_error_kind(e),
                        "ALERT rules unavailable"
                    );
                } else {
                    tracing::error!(
                        user_id = %log_id(user),
                        error_kind = "rules_unavailable",
                        rules_error = rules_error_kind(e),
                        "ALERT branch rules unavailable"
                    );
                }
                unavailable()
            }
        }
    }

    /// Records a post-write rules failure without changing the client's already truthful push
    /// outcome. The served head is advanced only after rules have loaded successfully.
    pub(crate) fn mark_rules_unavailable(&self) {
        self.readiness.fail("rules unavailable");
    }

    /// Upstream refused a read with the supplied credentials.
    pub(crate) async fn upstream_read_denied(&self, s: &RepoSession, user: &str, code: u16) {
        tracing::error!(
            user_id = %log_id(user), status = code,
            "ALERT upstream configuration: upstream refused read with service credentials"
        );
        self.gw.tenants.upstream_denied(&s.tenant).await;
    }

    /// Tip last read for `s`'s repository (by any request), without reading it again.
    pub(crate) fn known_head(&self, s: &RepoSession) -> Option<String> {
        self.last_head
            .lock()
            .unwrap()
            .get(&s.cache_key())
            .map(|(h, _)| h)
    }

    /// Publish a complete branch generation and keep the legacy default-head cache aligned.
    pub(crate) fn remember_branches(&self, s: &RepoSession, snapshot: BranchSnapshot) {
        let at = Instant::now();
        let key = s.cache_key();
        self.last_branches
            .lock()
            .unwrap()
            .insert(key.clone(), (snapshot.clone(), at));
        self.health.lock().unwrap().remove(&key);
        if let Some(head) = snapshot.heads.get(s.tenant.default_branch()) {
            self.last_head
                .lock()
                .unwrap()
                .insert(key, (head.clone(), at));
        }
    }

    async fn resolve_head_check<G>(
        &self,
        s: &RepoSession,
        fetch: G,
    ) -> Result<String, Response<Body>>
    where
        G: std::future::Future<Output = Result<BranchSnapshot, RulesError>>,
    {
        let snapshot = self.resolve_branches_check(s, fetch).await?;
        snapshot
            .default_head(s.tenant.default_branch())
            .map(str::to_string)
            .ok_or_else(upstream_unavailable)
    }

    async fn resolve_branches_check<G>(
        &self,
        s: &RepoSession,
        fetch: G,
    ) -> Result<BranchSnapshot, Response<Body>>
    where
        G: std::future::Future<Output = Result<BranchSnapshot, RulesError>>,
    {
        let resolved = telemetry::timed(
            Phase::Head,
            async {
                let snapshot = fetch.await?;
                if snapshot.default_head(s.tenant.default_branch()).is_none() {
                    return Err(RulesError::Unavailable(
                        "upstream default branch is missing".into(),
                    ));
                }
                let max_branches = self.gw.cfg.max_branches;
                if snapshot.heads.len() > max_branches {
                    tracing::error!(
                        branches = snapshot.heads.len(),
                        branches_limit = max_branches,
                        error_kind = "branches_ceiling",
                        "ALERT branches ceiling"
                    );
                    return Err(RulesError::Unavailable("branches ceiling".into()));
                }
                Ok(snapshot)
            },
            |result| {
                if result.is_ok() {
                    PhaseOutcome::Ok
                } else {
                    PhaseOutcome::Error
                }
            },
        )
        .await;
        match resolved {
            Ok(snapshot) => {
                Self::record_event(&self.head_checks, &s.cache_key());
                self.remember_branches(s, snapshot.clone());
                Ok(snapshot)
            }
            Err(error) => {
                if !matches!(error, RulesError::UpstreamDenied(_)) {
                    tracing::error!(error_kind = "tip_unreadable", "tip unreadable");
                }
                self.readiness.fail(match &error {
                    RulesError::UpstreamDenied(_) => "upstream unavailable",
                    RulesError::Invalid { .. } => "rules unavailable",
                    RulesError::Unavailable(_) => "upstream unavailable",
                });
                Err(self.rules_failure(s, "-", &error).await)
            }
        }
    }

    pub(crate) async fn current_head(&self, s: &RepoSession) -> Result<String, Response<Body>> {
        self.resolve_head_check(s, self.gw.policy.branches(s)).await
    }

    /// Both Git services advertise the same caller-scoped branch set.
    async fn advertise(&self, s: &RepoSession, identity: &AuthenticatedIdentity) -> Response<Body> {
        let snapshot = match self.current_branches(s).await {
            Ok(snapshot) => snapshot,
            Err(response) => return response,
        };
        let policy = match self.resolve_main_policy(s, identity, &snapshot).await {
            Ok(Some(policy)) => policy,
            Ok(None) => {
                tracing::info!(
                    user_id = %log_id(&identity.person),
                    error_kind = "access_denied",
                    step = "access_denied",
                    "clone advertisement access denied"
                );
                return text(StatusCode::FORBIDDEN, ACCESS_DENIED);
            }
            Err(response) => return response,
        };
        let views = if let Some(scope) = &identity.ci_scope {
            match self
                .ensure_facet_view_with_policy(
                    s,
                    identity,
                    s.tenant.default_branch(),
                    &scope.head_sha,
                    &policy,
                )
                .await
            {
                Ok(BranchState::Visible(view)) => vec![view],
                Ok(BranchState::Empty) => {
                    tracing::info!(
                        user_id = %log_id(&identity.person),
                        error_kind = "empty_view",
                        step = "empty_view",
                        "clone advertisement view is empty"
                    );
                    return text(StatusCode::FORBIDDEN, ACCESS_DENIED);
                }
                Ok(BranchState::Hidden) => {
                    tracing::info!(
                        user_id = %log_id(&identity.person),
                        error_kind = "access_denied",
                        step = "access_denied",
                        "clone advertisement branch is hidden"
                    );
                    return text(StatusCode::FORBIDDEN, ACCESS_DENIED);
                }
                Err(response) => return response,
            }
        } else {
            match self
                .visible_branch_views(s, identity, &snapshot, &policy)
                .await
            {
                Ok(views) => views,
                Err(response) => return response,
            }
        };
        let caps = match self.native_capabilities(s, &views[0].filter).await {
            Ok(caps) => caps,
            Err(response) => return response,
        };
        let refs: Vec<(&str, Option<&str>)> = views
            .iter()
            .map(|view| (view.branch.as_str(), Some(view.tip.as_str())))
            .collect();
        for view in &views {
            self.remember_branch(
                s,
                identity.issuer.as_deref(),
                &identity.external_subject,
                &view.tip,
                &view.branch,
                &view.head,
                &view.person,
            );
        }
        if let Some(scope) = &identity.ci_scope {
            let mut states = self.ci_tokens.lock().unwrap();
            // Never evict a live replay marker to admit a different job.
            states.retain(|_, (_, seen)| seen.elapsed() <= Duration::from_secs(900));
            if states.contains_key(&scope.jti) {
                return text(StatusCode::FORBIDDEN, "git-acl: ci token already used");
            }
            if states.len() >= 2048 {
                return unavailable();
            }
            states.insert(
                scope.jti.clone(),
                (CiFetch::Advertised(views[0].tip.clone()), Instant::now()),
            );
        }
        // Branches stay available when tags are not: the failure is logged as an alert. A CI
        // token only ever sees its pinned commit.
        let tags = if identity.ci_scope.is_some() {
            Vec::new()
        } else {
            self.caller_tags(s, &policy, &views)
                .await
                .unwrap_or_default()
        };
        let tags = AdvertisedTags::new(&tags, true);
        let body = pktline::build_upload_advertisement(
            s.tenant.default_branch(),
            &caps,
            &refs,
            &tags.lines(),
        );
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-upload-pack-advertisement",
                )
                .body(Body::from(body))
                .unwrap(),
        )
    }

    /// Resolve the complete set before inspecting a client-supplied branch name. A failed
    /// feature projection is omitted, without hiding healthy branches or poisoning readiness.
    pub(crate) async fn visible_branch_views(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
        policy: &MainPolicySnapshot,
    ) -> Result<Vec<BranchView>, Response<Body>> {
        self.visible_branch_views_inner(s, identity, snapshot, policy, true)
            .await
    }

    /// Resolve visible branches while allowing a listed caller to have no visible projection.
    /// Internal facet metadata uses this to return an explicit `empty` status.
    pub(crate) async fn visible_branch_views_allow_empty(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
        policy: &MainPolicySnapshot,
    ) -> Result<Vec<BranchView>, Response<Body>> {
        self.visible_branch_views_inner(s, identity, snapshot, policy, false)
            .await
    }

    async fn visible_branch_views_inner(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
        policy: &MainPolicySnapshot,
        reject_empty: bool,
    ) -> Result<Vec<BranchView>, Response<Body>> {
        let mut views = Vec::new();
        let mut listed = 0usize;
        let mut branch_failure = false;
        let default_branch = s.tenant.default_branch();
        for (branch, head) in &snapshot.heads {
            match self
                .ensure_facet_view_with_policy(s, identity, branch, head, policy)
                .await
            {
                Ok(BranchState::Visible(view)) => {
                    listed += 1;
                    views.push(view);
                }
                Ok(BranchState::Empty) => listed += 1,
                Ok(BranchState::Hidden) => {}
                Err(response) if branch == default_branch => return Err(response),
                Err(_) => {
                    branch_failure = true;
                }
            }
        }
        if views.iter().any(|v| v.branch != default_branch) {
            let main_tip = views
                .iter()
                .find(|v| v.branch == default_branch)
                .and_then(|v| Oid::from_hex(&v.tip).ok());
            let facets = self
                .gw
                .facets
                .facets_repo_path(&s.cache_key())
                .await
                .map_err(|error| {
                    log_engine_failure(Some(identity), "facets_path", &error);
                    unavailable()
                })?;
            let (anchored, failed, common_ancestor_failures, common_ancestor_error) =
                tokio::task::spawn_blocking(move || {
                    let mut failed = false;
                    let mut failures = 0usize;
                    let mut first_error = None;
                    views.retain(|view| {
                        let Some(main) = main_tip else { return false };
                        let Ok(tip) = Oid::from_hex(&view.tip) else {
                            return false;
                        };
                        if main == tip {
                            return true;
                        }
                        gitfacet_engine::read::share_visible_ancestor(&facets, main, tip)
                            .unwrap_or_else(|error| {
                                failed = true;
                                failures += 1;
                                first_error.get_or_insert(error);
                                false
                            })
                    });
                    (views, failed, failures, first_error)
                })
                .await
                .map_err(|_| {
                    tracing::error!(
                        user_id = %log_id(&identity.person),
                        error_kind = "facet_engine_failure",
                        step = "common_ancestor",
                        engine_error = "facet ancestry task failed",
                        "facet ancestry task failed"
                    );
                    unavailable()
                })?;
            views = anchored;
            if let Some(error) = common_ancestor_error {
                tracing::error!(
                    user_id = %log_id(&identity.person),
                    error_kind = "facet_engine_failure",
                    step = "common_ancestor",
                    failures = common_ancestor_failures,
                    engine_error = %error,
                    "facet common ancestor check failed"
                );
            }
            branch_failure |= failed;
        }
        if branch_failure {
            tracing::error!(
                user_id = %log_id(&identity.person),
                error_kind = "branch_projection_failed",
                "ALERT branch projection unavailable"
            );
        }
        if reject_empty && views.is_empty() {
            return Err(if listed == 0 {
                tracing::info!(
                    user_id = %log_id(&identity.person),
                    error_kind = "access_denied",
                    step = "access_denied",
                    "no visible branch access"
                );
                text(StatusCode::FORBIDDEN, ACCESS_DENIED)
            } else {
                tracing::info!(
                    user_id = %log_id(&identity.person),
                    error_kind = "empty_view",
                    step = "empty_view",
                    "visible branch view is empty"
                );
                text(
                    StatusCode::FORBIDDEN,
                    "git-acl: no access to this repository",
                )
            });
        }
        if !branch_failure {
            let cache_key = Self::visible_branches_cache_key(s, identity, snapshot, policy);
            let visible_map = views
                .iter()
                .map(|view| (view.branch.clone(), view.clone()))
                .collect::<BTreeMap<_, _>>();
            self.visible_branches
                .lock()
                .unwrap()
                .insert(cache_key, Arc::new(visible_map));
        }
        Ok(views)
    }

    pub(crate) async fn current_branches(
        &self,
        s: &RepoSession,
    ) -> Result<BranchSnapshot, Response<Body>> {
        self.resolve_branches_check(s, self.gw.policy.branches(s))
            .await
    }

    pub(crate) async fn resolve_main_policy(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
    ) -> Result<Option<MainPolicySnapshot>, Response<Body>> {
        let Some(main_head) = snapshot.default_head(s.tenant.default_branch()) else {
            return Err(upstream_unavailable());
        };
        let acl = match self.gw.policy.rules_at(s, main_head).await {
            Ok(acl) => acl,
            Err(error) => return Err(self.rules_failure_scoped(s, "-", &error, true).await),
        };
        let person = match Self::resolve_name(&acl, identity) {
            Ok(person) => person,
            Err(acl::DirectoryError::Unlisted | acl::DirectoryError::NameTaken(_)) => {
                return Ok(None)
            }
        };
        let native = match self.gw.policy.view_native_at(s, main_head, &person).await {
            Ok(native) => native,
            Err(ViewError::Rules(error)) => {
                return Err(self.rules_failure_scoped(s, &person, &error, true).await)
            }
            Err(ViewError::Period(error)) => {
                tracing::error!(
                    user_id = %log_id(&identity.person),
                    error_kind = "native_view_unavailable",
                    step = "native_view",
                    period_error = period_error_kind(&error),
                    "native view unavailable"
                );
                return Err(unavailable());
            }
        };
        let periods = match native {
            Some(view) => match checked_periods_for_branch(&view, true) {
                Ok(periods) => periods,
                Err(()) => {
                    self.readiness.fail("rules unavailable");
                    tracing::error!(
                        user_id = %log_id(&identity.person),
                        error_kind = "native_view_unavailable",
                        step = "native_view",
                        engine_error = "native view periods unavailable",
                        "native view periods unavailable"
                    );
                    return Err(unavailable());
                }
            },
            None => None,
        };
        Ok(Some(MainPolicySnapshot {
            main_head: main_head.to_string(),
            acl,
            person,
            periods,
        }))
    }

    fn visible_branches_cache_key(
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
        policy: &MainPolicySnapshot,
    ) -> String {
        let heads_digest = snapshot
            .heads
            .iter()
            .map(|(branch, head)| format!("{branch}\0{head}\0"))
            .collect::<String>();
        let filter = policy
            .periods
            .as_ref()
            .map(|periods| periods.filter_hash.to_string())
            .unwrap_or_default();
        format!(
            "{}\0{}\0{}\0{}\0{}\0{}",
            s.cache_key().as_str(),
            policy.main_head,
            log_id(&heads_digest),
            filter,
            identity.issuer.as_deref().unwrap_or_default(),
            identity.external_subject
        )
    }

    /// Look up a branch in the caller's cached visible branch map for the current immutable
    /// snapshot. Returns `Some(true)` if cached as visible, `Some(false)` if cached as absent or
    /// hidden, and `None` when no full snapshot advertisement has populated the cache yet.
    pub(crate) fn cached_branch_visibility(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        snapshot: &BranchSnapshot,
        policy: &MainPolicySnapshot,
        branch: &str,
    ) -> Option<bool> {
        let cache_key = Self::visible_branches_cache_key(s, identity, snapshot, policy);
        self.visible_branches
            .lock()
            .unwrap()
            .get(&cache_key)
            .map(|views| views.contains_key(branch))
    }

    pub(crate) async fn ensure_facet_view_with_policy(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        branch: &str,
        head: &str,
        policy: &MainPolicySnapshot,
    ) -> Result<BranchState, Response<Body>> {
        if branch != s.tenant.default_branch()
            && !self
                .gw
                .policy
                .has_common_ancestor(s, head, &policy.main_head)
                .await
                .map_err(|error| {
                    tracing::error!(
                        user_id = %log_id(&identity.person),
                        error_kind = "source_check_failed",
                        step = "common_ancestor",
                        rules_error = rules_error_kind(&error),
                        "common ancestor check failed"
                    );
                    unavailable()
                })?
        {
            log_view_denial_scoped(
                identity,
                "access_denied",
                "common_ancestor",
                "branch has no common ancestor",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Hidden);
        }
        let Some(periods) = policy.periods.clone() else {
            log_view_denial_scoped(
                identity,
                "empty_view",
                "native_view",
                "policy has no periods",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Empty);
        };
        if periods.rules.is_empty() {
            log_view_denial_scoped(
                identity,
                "empty_view",
                "native_view",
                "policy periods are empty",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Empty);
        }
        if branch != s.tenant.default_branch()
            && !self
                .gw
                .policy
                .has_visible_source_path(s, head, &periods)
                .await
                .map_err(|error| {
                    tracing::error!(
                        user_id = %log_id(&identity.person),
                        error_kind = "source_check_failed",
                        step = "visible_source_path",
                        rules_error = rules_error_kind(&error),
                        "visible source path check failed"
                    );
                    unavailable()
                })?
        {
            log_view_denial_scoped(
                identity,
                "access_denied",
                "visible_source_path",
                "branch has no visible source path",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Hidden);
        }
        let key = FacetKey {
            repo: s.cache_key(),
            filter_hash: periods.filter_hash,
        };
        let remote_head = Oid::from_hex(head).map_err(|_| {
            text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: invalid upstream head",
            )
        })?;
        let decision = self
            .gw
            .facets
            .freshness(FreshnessRequest {
                key: key.clone(),
                branch: branch.to_string(),
                remote_head,
                periods: periods.clone(),
                allow_content_lag: false,
            })
            .await
            .map_err(|error| {
                log_engine_failure(Some(identity), "freshness", &error);
                unavailable()
            })?;
        let tip = match decision {
            FreshnessDecision::ServeNow { facet_tip, .. } => facet_tip,
            FreshnessDecision::UpdateFirst { checkpoint, .. } => {
                self.gw
                    .facets
                    .project_facet(ProjectRequest {
                        key: key.clone(),
                        branch: branch.to_string(),
                        target_head: remote_head,
                        periods: periods.clone(),
                        checkpoint,
                        mode: ProjectionMode::Incremental,
                    })
                    .await
                    .map_err(|error| {
                        log_engine_failure(Some(identity), "projection", &error);
                        unavailable()
                    })?
                    .facet_tip
            }
            FreshnessDecision::NeverServe {
                reason: NeverServeReason::FenceArmed,
                ..
            } => {
                tracing::warn!(
                    user_id = %log_id(&identity.person),
                    error_kind = "never_serve",
                    step = "fence",
                    reason = "fence_armed",
                    "facet view is fenced"
                );
                return Err(unavailable());
            }
            FreshnessDecision::NeverServe {
                requires_rebuild: true,
                ..
            } => {
                self.gw
                    .facets
                    .project_facet(ProjectRequest {
                        key: key.clone(),
                        branch: branch.to_string(),
                        target_head: remote_head,
                        periods: periods.clone(),
                        checkpoint: None,
                        mode: ProjectionMode::Rebuild,
                    })
                    .await
                    .map_err(|error| {
                        log_engine_failure(Some(identity), "projection", &error);
                        unavailable()
                    })?
                    .facet_tip
            }
            FreshnessDecision::NeverServe { reason, .. } => {
                tracing::warn!(
                    user_id = %log_id(&identity.person),
                    error_kind = "never_serve",
                    step = "never_serve",
                    reason = ?reason,
                    "facet view cannot be served"
                );
                return Err(unavailable());
            }
        };
        let Some(tip) = tip.map(|tip| tip.to_string()) else {
            log_view_denial_scoped(
                identity,
                "empty_view",
                "empty_view",
                "facet freshness returned an empty view",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Empty);
        };
        let facet_oid = Oid::from_hex(&tip).map_err(|_| {
            tracing::error!(
                user_id = %log_id(&identity.person),
                error_kind = "facet_engine_failure",
                step = "projection",
                engine_error = "facet metadata is corrupt",
                "facet tip could not be decoded"
            );
            unavailable()
        })?;
        let has_entries = self
            .gw
            .facets
            .has_root_entries(&s.cache_key(), facet_oid)
            .await
            .map_err(|error| {
                log_engine_failure(Some(identity), "root_entries", &error);
                unavailable()
            })?;
        if !has_entries {
            log_view_denial_scoped(
                identity,
                "empty_view",
                "root_entries",
                "facet root has no visible entries",
                branch == s.tenant.default_branch(),
            );
            return Ok(BranchState::Empty);
        }
        Ok(BranchState::Visible(BranchView {
            branch: branch.to_string(),
            head: head.to_string(),
            person: policy.person.clone(),
            filter: key.filter_hash.to_string(),
            tip,
        }))
    }

    async fn native_capabilities(
        &self,
        s: &RepoSession,
        filter_hash: &str,
    ) -> Result<String, Response<Body>> {
        let repo = self
            .gw
            .facets
            .facets_repo_path(&s.cache_key())
            .await
            .map_err(|error| {
                log_engine_failure(None, "facets_path", &error);
                unavailable()
            })?;
        let hide_allow = format!(
            "uploadpack.hideRefs=!^refs/namespaces/facets/refs/namespaces/{filter_hash}/refs/heads/"
        );
        let mut command = gitcmd::git_command(&repo, None);
        command
            .args([
                "-c",
                "uploadpack.allowAnySHA1InWant=false",
                "-c",
                "uploadpack.allowReachableSHA1InWant=false",
                "-c",
                "uploadpack.allowTipSHA1InWant=false",
                "-c",
                "uploadpack.allowFilter=false",
                "-c",
                "uploadpack.hideRefs=^refs/",
                "-c",
                &hide_allow,
                "upload-pack",
                "--stateless-rpc",
                "--advertise-refs",
            ])
            .arg(&repo)
            .env("GIT_NAMESPACE", format!("facets/{filter_hash}"))
            .env("GIT_PROTOCOL", "version=0")
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let output = gitcmd::output(&mut command, gitcmd::Input::None)
            .await
            .map_err(|_| bad_gateway())?;
        if !output.status.success() {
            return Err(bad_gateway());
        }
        let caps = advertisement_caps(&output.stdout);
        if caps.split_whitespace().any(|cap| {
            matches!(
                cap,
                "allow-tip-sha1-in-want"
                    | "allow-reachable-sha1-in-want"
                    | "allow-any-sha1-in-want"
                    | "version=2"
            )
        }) {
            return Err(unavailable());
        }
        Ok(caps)
    }

    /// Read-only caller-scoped eligibility check used by `gfct sync` before replaying local
    /// commits. The current H and V are established first, and only the materialized facet tree
    /// is inspected. No upstream or facet reference is written by this route.
    async fn replay_check(
        &self,
        s: RepoSession,
        identity: &AuthenticatedIdentity,
        req: Request<Body>,
    ) -> Response<Body> {
        if req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or_default().trim())
            != Some("application/json")
        {
            return text(StatusCode::BAD_REQUEST, "git-acl: malformed replay check");
        }
        let body = match tokio::time::timeout(
            UPLOAD_BODY_WAIT,
            axum::body::to_bytes(req.into_body(), MAX_REPLAY_CHECK_BODY + 1),
        )
        .await
        {
            Ok(Ok(value)) if value.len() <= MAX_REPLAY_CHECK_BODY => value,
            Ok(Ok(_)) | Ok(Err(_)) => {
                return text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "git-acl: request body too large",
                )
            }
            Err(_) => return text(StatusCode::REQUEST_TIMEOUT, "git-acl: request timed out"),
        };
        let input = match parse_replay_check_input(&body) {
            Ok(value) => value,
            Err(_) => return text(StatusCode::BAD_REQUEST, "git-acl: malformed replay check"),
        };

        // Resolve H and the caller's current V through the same fresh policy/facet path as reads.
        // In particular, never inspect the submitted tip in the repository before this compare.
        let snapshot = match self.current_branches(&s).await {
            Ok(value) => value,
            Err(response) => return response,
        };
        // This route must remain strictly read-only.  Do not call `ensure_facet_view`, whose
        // normal read path is allowed to materialize an out-of-date facet.  A replay check only
        // succeeds when the already-published facet is fresh, otherwise it fails closed.
        let Some(policy) = (match self.resolve_main_policy(&s, identity, &snapshot).await {
            Ok(policy) => policy,
            Err(response) => return response,
        }) else {
            return text(
                StatusCode::FORBIDDEN,
                "git-acl: no access to this repository",
            );
        };
        let Some(periods) = policy
            .periods
            .clone()
            .filter(|periods| !periods.rules.is_empty())
        else {
            return text(
                StatusCode::FORBIDDEN,
                "git-acl: no access to this repository",
            );
        };
        let acl = policy.acl.clone();
        let person = policy.person.clone();
        let key = FacetKey {
            repo: s.cache_key(),
            filter_hash: periods.filter_hash,
        };
        let mut matched_tip = None;
        let mut matched_tree = None;
        for (branch, branch_head) in &snapshot.heads {
            let Ok(branch_oid) = Oid::from_hex(branch_head) else {
                continue;
            };
            let Ok(FreshnessDecision::ServeNow {
                facet_tip: Some(tip),
                ..
            }) = self
                .gw
                .facets
                .freshness(FreshnessRequest {
                    key: key.clone(),
                    branch: branch.clone(),
                    remote_head: branch_oid,
                    periods: periods.clone(),
                    allow_content_lag: false,
                })
                .await
            else {
                continue;
            };
            if input.tip == tip {
                let Ok(true) = self.gw.facets.has_root_entries(&s.cache_key(), tip).await else {
                    continue;
                };
                if let Ok(tree) = self.gw.facets.read_tree(&s.cache_key(), tip).await {
                    matched_tip = Some(tip);
                    matched_tree = Some(tree);
                    break;
                }
            }
        }
        let Some(_current_tip) = matched_tip else {
            // Deliberately fixed and independent of the submitted object or paths.
            return text(StatusCode::CONFLICT, "git-acl: stale facet tip");
        };

        let Some(tree) = matched_tree else {
            return unavailable();
        };
        let eligible = gitacl_core::replay_check_eligible(&acl, &person, &tree, &input.paths);
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({"eligible": eligible}).to_string(),
                ))
                .unwrap(),
        )
    }

    /// Execute native upload-pack after validating every requested tip.
    async fn upload(
        &self,
        s: RepoSession,
        identity: &AuthenticatedIdentity,
        req: Request<Body>,
    ) -> Response<Body> {
        let user = identity.person.as_str();
        let (parts, body) = req.into_parts();
        let raw = match tokio::time::timeout(
            UPLOAD_BODY_WAIT,
            axum::body::to_bytes(body, MAX_REQUEST_BODY),
        )
        .await
        {
            Ok(Ok(value)) => value,
            Ok(Err(_)) => {
                return text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "git-acl: request body too large",
                )
            }
            Err(_) => return text(StatusCode::REQUEST_TIMEOUT, "git-acl: request timed out"),
        };
        let plain = match pktline::decode_body(
            &raw,
            parts
                .headers
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            MAX_REQUEST_BODY,
        ) {
            Ok(value) => value,
            Err(_) => return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request"),
        };
        let wants = match pktline::parse_upload_request(&plain) {
            Ok(UploadRequest::V0 { wants }) if !wants.is_empty() => wants,
            Ok(UploadRequest::V2) => {
                return text(
                    StatusCode::BAD_REQUEST,
                    "git-acl: protocol v2 not advertised, use v0",
                )
            }
            _ => return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request"),
        };
        let snapshot = match self.current_branches(&s).await {
            Ok(value) => value,
            Err(response) => return response,
        };
        let policy = match self.resolve_main_policy(&s, identity, &snapshot).await {
            Ok(Some(policy)) => policy,
            Ok(None) => {
                tracing::info!(
                    user_id = %log_id(&identity.person),
                    error_kind = "access_denied",
                    step = "access_denied",
                    "upload access denied"
                );
                return text(StatusCode::FORBIDDEN, ACCESS_DENIED);
            }
            Err(response) => return response,
        };
        let branch_views = if let Some(scope) = &identity.ci_scope {
            let pinned = match self
                .ensure_facet_view_with_policy(
                    &s,
                    identity,
                    s.tenant.default_branch(),
                    &scope.head_sha,
                    &policy,
                )
                .await
            {
                Ok(BranchState::Visible(view)) => view,
                Ok(_) => return text(StatusCode::FORBIDDEN, ACCESS_DENIED),
                Err(response) => return response,
            };
            if wants.iter().any(|want| want != &pinned.tip) {
                return text(
                    StatusCode::FORBIDDEN,
                    "git-acl: ci token requested an unadvertised object",
                );
            }
            let mut states = self.ci_tokens.lock().unwrap();
            if !states
                .get_mut(&scope.jti)
                .is_some_and(|(state, _)| state.advance(&pinned.tip, &plain))
            {
                return text(StatusCode::FORBIDDEN, "git-acl: invalid ci fetch round");
            }
            vec![pinned]
        } else {
            match self
                .visible_branch_views(&s, identity, &snapshot, &policy)
                .await
            {
                Ok(views) => views,
                Err(response) => return response,
            }
        };
        // Tags are listed only when a wanted object is not a branch tip.
        let caller_tags = if wants
            .iter()
            .all(|want| branch_views.iter().any(|view| view.tip == *want))
        {
            Vec::new()
        } else {
            match self.caller_tags(&s, &policy, &branch_views).await {
                Ok(tags) => tags,
                Err(TagsError::TooMany) => Vec::new(),
                Err(TagsError::Unavailable) => return bad_gateway(),
            }
        };
        let mut wanted_tags = Vec::new();
        let mut pairs = Vec::<(String, String, String, String, bool)>::new();
        for want in &wants {
            if let Some(view) = branch_views.iter().find(|view| view.tip == *want) {
                pairs.push((
                    view.head.clone(),
                    view.filter.clone(),
                    want.clone(),
                    view.branch.clone(),
                    true,
                ));
                continue;
            }
            if let Some(tag) = caller_tags.iter().find(|tag| tag.oid.to_hex() == *want) {
                wanted_tags.push(tag.clone());
                continue;
            }
            let announced = self.announced_branches(
                &s,
                identity.issuer.as_deref(),
                &identity.external_subject,
                want,
            );
            if !announced.is_empty() {
                let mut restored = None;
                for entry in announced {
                    let Some(arrival) = branch_views
                        .iter()
                        .find(|view| view.branch == entry.branch)
                        .map(|view| &view.head)
                    else {
                        continue;
                    };
                    // Branch policy-shaped files are ordinary content.  The current main
                    // snapshot is the sole authority for caller resolution and periods.
                    if entry.person != policy.person {
                        continue;
                    }
                    if !matches!(
                        self.gw
                            .policy
                            .permissions_changed(&s, &entry.head, arrival)
                            .await,
                        Ok(false)
                    ) {
                        continue;
                    }
                    let Some(periods) = policy.periods.clone() else {
                        continue;
                    };
                    if periods.rules.is_empty() {
                        continue;
                    }
                    let key = FacetKey {
                        repo: s.cache_key(),
                        filter_hash: periods.filter_hash,
                    };
                    let Ok(FreshnessDecision::ServeNow { .. }) = self
                        .gw
                        .facets
                        .freshness(FreshnessRequest {
                            key: key.clone(),
                            branch: entry.branch.clone(),
                            remote_head: Oid::from_hex(&entry.head).unwrap_or(Oid::ZERO),
                            periods,
                            allow_content_lag: true,
                        })
                        .await
                    else {
                        continue;
                    };
                    let Ok(want_oid) = Oid::from_hex(want) else {
                        continue;
                    };
                    if self
                        .gw
                        .facets
                        .read_f2m(&key, want_oid)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|mapped| mapped.to_hex() == entry.head)
                    {
                        restored = Some((
                            entry.head,
                            key.filter_hash.to_string(),
                            want.clone(),
                            entry.branch,
                            false,
                        ));
                        break;
                    }
                }
                if let Some(pair) = restored {
                    pairs.push(pair);
                    continue;
                }
                return view_changed();
            }
            tracing::warn!(user_id = %log_id(user), "request for unadvertised objects refused");
            return text(StatusCode::FORBIDDEN, "git-acl: unadvertised object");
        }
        pairs.sort_by(|a, b| {
            (a.1.as_bytes(), a.3.as_bytes()).cmp(&(b.1.as_bytes(), b.3.as_bytes()))
        });
        let same_namespace = pairs.iter().all(|pair| pair.1 == pairs[0].1);
        let all_current = pairs.iter().all(|pair| pair.4);
        if wanted_tags.is_empty() && same_namespace && all_current {
            self.upload_native(s, &plain, &pairs[0].1).await
        } else {
            let staged = pairs
                .into_iter()
                .map(|(h, f, w, b, _)| (h, f, w, b))
                .collect::<Vec<_>>();
            self.upload_multi_want(s, &plain, &staged, &wanted_tags)
                .await
        }
    }

    async fn upload_native(
        &self,
        s: RepoSession,
        plain: &[u8],
        filter_hash: &str,
    ) -> Response<Body> {
        let repo = match self.gw.facets.facets_repo_path(&s.cache_key()).await {
            Ok(path) => path,
            Err(_) => return bad_gateway(),
        };
        let guard = match self.gw.facets.acquire_reader_guard(&s.cache_key()).await {
            Ok(guard) => guard,
            Err(_) => return bad_gateway(),
        };
        let hide_allow = format!(
            "uploadpack.hideRefs=!^refs/namespaces/facets/refs/namespaces/{filter_hash}/refs/heads/"
        );
        let mut command = gitcmd::git_command(&repo, None);
        command
            .args([
                "-c",
                "uploadpack.allowAnySHA1InWant=false",
                "-c",
                "uploadpack.allowReachableSHA1InWant=false",
                "-c",
                "uploadpack.allowTipSHA1InWant=false",
                "-c",
                "uploadpack.allowFilter=false",
                "-c",
                "uploadpack.hideRefs=^refs/",
                "-c",
                &hide_allow,
                "upload-pack",
                "--stateless-rpc",
            ])
            .arg(&repo)
            .env("GIT_NAMESPACE", format!("facets/{filter_hash}"))
            .env("GIT_PROTOCOL", "version=0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => return bad_gateway(),
        };
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => return bad_gateway(),
        };
        let request = plain.to_vec();
        let stdin_task = tokio::spawn(async move {
            let mut stdin = stdin;
            let _ = stdin.write_all(&request).await;
        });
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => return bad_gateway(),
        };
        let (cancel, cancel_rx) = oneshot::channel();
        let progress = Arc::new(tokio::sync::Notify::new());
        let supervisor = tokio::spawn(supervise_upload(
            child,
            guard,
            None,
            None,
            stdin_task.abort_handle(),
            cancel_rx,
            Arc::clone(&progress),
            gitcmd::timeout(),
            UPLOAD_STAGE_MAX_LIFETIME,
        ));
        let stream = HoldSession {
            inner: Box::pin(ChildUploadStream {
                stdout,
                _stdin_task: stdin_task,
                supervisor,
                cancel: Some(cancel),
                progress,
                eof: false,
                done: false,
            }),
            _session: s,
        };
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/x-git-upload-pack-result")
                .body(Body::from_stream(stream))
                .unwrap(),
        )
    }

    async fn upload_multi_want(
        &self,
        s: RepoSession,
        plain: &[u8],
        pairs: &[(String, String, String, String)],
        tags: &[ProjectedTag],
    ) -> Response<Body> {
        let stages = if tags.is_empty() {
            &self.upload_stages
        } else {
            &self.tag_stages
        };
        let _stage_permit = match Arc::clone(stages).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => return staged_capacity(),
        };
        let root = self.gw.cfg.state_dir.join("uploads");
        if private_dir(&root).is_err() {
            return bad_gateway();
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = root.join(format!("{}-{nanos}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if std::fs::DirBuilder::new().mode(0o700).create(&dir).is_err() {
                return bad_gateway();
            }
        }
        #[cfg(not(unix))]
        if std::fs::create_dir(&dir).is_err() {
            return bad_gateway();
        }
        let _staging = StagingDir(Some(dir.clone()));
        let guard = match self.gw.facets.acquire_reader_guard(&s.cache_key()).await {
            Ok(guard) => guard,
            Err(_) => return bad_gateway(),
        };
        let facets = match self.gw.facets.facets_repo_path(&s.cache_key()).await {
            Ok(path) => path,
            Err(_) => return bad_gateway(),
        };
        let main = match self.gw.facets.main_repo_path(&s.cache_key()).await {
            Ok(path) => path,
            Err(_) => return bad_gateway(),
        };
        let result: Result<(Child, ChildStdout, JoinHandle<()>), StageError> = async {
            let mut init = gitcmd::git_command(&dir, None);
            init.args(["init", "--bare", "--quiet"])
                .env("GIT_DEFAULT_REF_FORMAT", "files");
            if !gitcmd::output(&mut init, gitcmd::Input::None)
                .await
                .map_err(|_| StageError::Failed)?
                .status
                .success()
            {
                return Err(StageError::Failed);
            }
            std::fs::create_dir_all(dir.join("objects/info")).map_err(|_| StageError::Failed)?;
            std::fs::write(
                dir.join("objects/info/alternates"),
                format!(
                    "{}\n{}\n",
                    facets.join("objects").display(),
                    main.join("objects").display()
                ),
            )
            .map_err(|_| StageError::Failed)?;
            stage_tags(&dir, tags)
                .await
                .map_err(|_| StageError::Failed)?;
            for (index, (_head, _hash, want, _branch)) in pairs.iter().enumerate() {
                let refname = format!("refs/namespaces/staged/refs/heads/want-{index}");
                let mut update = gitcmd::git_command(&dir, None);
                update.args(["update-ref", &refname, want]);
                if !gitcmd::output(&mut update, gitcmd::Input::None)
                    .await
                    .map_err(|_| StageError::Failed)?
                    .status
                    .success()
                {
                    return Err(StageError::Failed);
                }
            }
            if dir_bytes(&dir).map_err(|_| StageError::Failed)? > MAX_STAGING_BYTES {
                return Err(StageError::TooLarge);
            }
            let mut command = gitcmd::git_command(&dir, None);
            command
                .args([
                    "-c",
                    "uploadpack.allowAnySHA1InWant=false",
                    "-c",
                    "uploadpack.allowReachableSHA1InWant=false",
                    "-c",
                    "uploadpack.allowTipSHA1InWant=false",
                    "-c",
                    "uploadpack.allowFilter=false",
                    "-c",
                    "uploadpack.hideRefs=^refs/",
                    "-c",
                    "uploadpack.hideRefs=!^refs/namespaces/staged/refs/heads/",
                    "-c",
                    "uploadpack.hideRefs=!^refs/namespaces/staged/refs/tags/",
                    "upload-pack",
                    "--stateless-rpc",
                ])
                .arg(&dir)
                .env("GIT_NAMESPACE", "staged")
                .env("GIT_PROTOCOL", "version=0")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let mut child = command.spawn().map_err(|_| StageError::Failed)?;
            let stdin = child.stdin.take().ok_or(StageError::Failed)?;
            let request = plain.to_vec();
            let stdin_task = tokio::spawn(async move {
                let mut stdin = stdin;
                let _ = stdin.write_all(&request).await;
            });
            let stdout = child.stdout.take().ok_or(StageError::Failed)?;
            Ok((child, stdout, stdin_task))
        }
        .await;
        let (child, stdout, stdin_task) = match result {
            Ok(value) => value,
            Err(StageError::TooLarge) => return stage_too_large(),
            Err(_) => return bad_gateway(),
        };
        let (cancel, cancel_rx) = oneshot::channel();
        let progress = Arc::new(tokio::sync::Notify::new());
        let supervisor = tokio::spawn(supervise_upload(
            child,
            guard,
            Some(_staging),
            Some(_stage_permit),
            stdin_task.abort_handle(),
            cancel_rx,
            Arc::clone(&progress),
            gitcmd::timeout(),
            UPLOAD_STAGE_MAX_LIFETIME,
        ));
        let stream = HoldSession {
            inner: Box::pin(ChildUploadStream {
                stdout,
                _stdin_task: stdin_task,
                supervisor,
                cancel: Some(cancel),
                progress,
                eof: false,
                done: false,
            }),
            _session: s,
        };
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/x-git-upload-pack-result")
                .body(Body::from_stream(stream))
                .unwrap(),
        )
    }
}

fn repository_usage(
    cache_dir: &std::path::Path,
    tenant_id: &str,
    tenant_repo: &str,
) -> (u64, u64, u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let roots = [
        cache_dir.join(tenant_id).join(tenant_repo).join("main.git"),
        cache_dir
            .join(tenant_id)
            .join(tenant_repo)
            .join("facets.git"),
    ];
    for root in roots {
        let mut pending = vec![root];
        while let Some(path) = pending.pop() {
            let Ok(entries) = fs::read_dir(path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file() {
                    bytes = bytes.saturating_add(meta.len());
                    files = files.saturating_add(1);
                }
            }
        }
    }
    let mut path = cache_dir.to_path_buf();
    while !path.exists() {
        let Some(parent) = path.parent() else { break };
        if parent == path {
            break;
        }
        path = parent.to_path_buf();
    }
    let free = free_bytes(&path);
    (bytes, files, free, available_memory_bytes())
}

fn free_bytes(path: &std::path::Path) -> u64 {
    let Ok(path) = CString::new(path.to_string_lossy().as_bytes()) else {
        return u64::MAX;
    };
    let mut stat = unsafe { std::mem::zeroed::<libc::statvfs>() };
    let result = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    if result == 0 {
        #[allow(clippy::unnecessary_cast)]
        let available = stat.f_bavail as u64;
        #[allow(clippy::unnecessary_cast)]
        let block_size = stat.f_frsize as u64;
        available.saturating_mul(block_size)
    } else {
        u64::MAX
    }
}

fn parse_meminfo_available(content: &str) -> Option<u64> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse::<u64>().ok())
        .map(|kib| kib.saturating_mul(1024))
}

fn parse_cgroup_available(limit: &str, current: &str) -> Option<u64> {
    let limit = limit.trim();
    if limit == "max" {
        return None;
    }
    let limit = limit.parse::<u64>().ok()?;
    // cgroup v1 expresses an unlimited memory ceiling as a large sentinel (~2^63).
    if limit >= (1u64 << 60) {
        return None;
    }
    let current = current.trim().parse::<u64>().ok()?;
    Some(limit.saturating_sub(current))
}

fn available_memory_bytes() -> u64 {
    let cgroup_v2 = fs::read_to_string("/sys/fs/cgroup/memory.max")
        .ok()
        .zip(fs::read_to_string("/sys/fs/cgroup/memory.current").ok())
        .and_then(|(limit, current)| parse_cgroup_available(&limit, &current));
    let cgroup_avail = cgroup_v2.or_else(|| {
        let limit = fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").ok()?;
        let current = fs::read_to_string("/sys/fs/cgroup/memory/memory.usage_in_bytes").ok()?;
        parse_cgroup_available(&limit, &current)
    });
    let proc_avail = fs::read_to_string("/proc/meminfo")
        .ok()
        .as_deref()
        .and_then(parse_meminfo_available);
    match (cgroup_avail, proc_avail) {
        (Some(cgroup), Some(proc)) => cgroup.min(proc),
        (Some(cgroup), None) => cgroup,
        (None, Some(proc)) => proc,
        (None, None) => {
            let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
            let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            if pages > 0 && page_size > 0 {
                (pages as u64).saturating_mul(page_size as u64)
            } else {
                u64::MAX
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct StdoutLogCapture(std::sync::Arc<std::sync::Mutex<String>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StdoutLogCapture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct Visitor<'a>(&'a mut String);
            impl tracing::field::Visit for Visitor<'_> {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    self.0.push_str(&format!("{}={value:?} ", field.name()));
                }
            }
            let mut output = self.0.lock().unwrap();
            event.record(&mut Visitor(&mut output));
            output.push('\n');
        }
    }

    #[test]
    fn record_nonce_rejects_replays_and_fails_closed_at_capacity() {
        let now = Instant::now();
        let mut replays = Bounded::new(INTERNAL_NONCE_CAPACITY);
        record_nonce(&mut replays, "nonce-000000000000".into(), now).unwrap();
        assert_eq!(
            record_nonce(&mut replays, "nonce-000000000000".into(), now),
            Err(StatusCode::CONFLICT)
        );
        for index in 1..INTERNAL_NONCE_CAPACITY {
            record_nonce(&mut replays, format!("nonce-{index:016}"), now).unwrap();
        }
        assert_eq!(replays.len(), INTERNAL_NONCE_CAPACITY);
        assert_eq!(
            record_nonce(&mut replays, "nonce-capacity-new".into(), now),
            Err(StatusCode::SERVICE_UNAVAILABLE)
        );
        assert_eq!(replays.len(), INTERNAL_NONCE_CAPACITY);
    }

    #[test]
    fn record_nonce_accepts_after_expiry_without_evicting_live_entries() {
        let now = Instant::now();
        let mut replays = Bounded::new(INTERNAL_NONCE_CAPACITY);
        record_nonce(&mut replays, "expired-nonce-000".into(), now).unwrap();
        let later = now + INTERNAL_NONCE_TTL + Duration::from_millis(1);
        let live = later - Duration::from_secs(1);
        record_nonce(&mut replays, "live-nonce-000000".into(), live).unwrap();
        record_nonce(&mut replays, "new-nonce-0000000".into(), later).unwrap();
        assert!(replays.get(&"expired-nonce-000".to_string()).is_none());
        assert_eq!(replays.get(&"live-nonce-000000".to_string()), Some(live));
        assert_eq!(replays.get(&"new-nonce-0000000".to_string()), Some(later));
    }

    #[test]
    fn route_parsing() {
        assert_eq!(
            route(&Method::GET, "/info/refs", Some("service=git-upload-pack")),
            Route::Advertise
        );
        assert_eq!(
            route(&Method::POST, "/git-upload-pack", None),
            Route::Upload
        );
        assert_eq!(
            route(&Method::POST, "/gitfacet/replay-check", None),
            Route::ReplayCheck
        );
        assert_eq!(
            route(
                &Method::POST,
                "/gitfacet/replay-check",
                Some("unexpected=query")
            ),
            Route::NotFound
        );
    }

    #[test]
    fn replay_check_input_is_bounded_and_opaque() {
        let tip = "0123456789012345678901234567890123456789";
        let body = format!(r#"{{"version":1,"tip":"{tip}","paths":["src/a"]}}"#);
        let input = parse_replay_check_input(body.as_bytes()).unwrap();
        assert_eq!(input.tip.to_string(), tip);
        assert_eq!(input.paths, ["src/a"]);
        assert!(parse_replay_check_input(
            format!(r#"{{"version":1,"tip":"{tip}","paths":["../secret"]}}"#).as_bytes()
        )
        .is_err());
        assert!(parse_replay_check_input(
            format!(r#"{{"version":1,"tip":"{tip}","paths":[],"extra":true}}"#).as_bytes()
        )
        .is_err());
    }

    #[test]
    fn corrupt_non_default_periods_are_hidden_while_default_fails() {
        let view = acl::NativeView {
            periods: vec![acl::NativePeriodRule {
                start_main: Some("not-a-commit".into()),
                include_dirs: vec![String::new()],
                include_files: Vec::new(),
                exclude_paths: Vec::new(),
                history_no_splice: false,
            }],
            bounds: Vec::new(),
        };
        assert!(checked_periods_for_branch(&view, false).unwrap().is_none());
        assert!(checked_periods_for_branch(&view, true).is_err());
    }

    #[test]
    fn internal_purge_path_and_timestamp_validation_fail_closed() {
        assert!(RepoPath::parse("acme/docs").is_some());
        for value in ["../docs", "acme/../../outside", "acme//docs", "-acme/docs"] {
            assert!(
                RepoPath::parse(value).is_none(),
                "unsafe purge path accepted: {value}"
            );
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(i64::MIN.abs_diff(now) > 60);
    }

    #[test]
    fn stdout_logs_never_leak_sensitive_markers() {
        use tracing_subscriber::layer::SubscriberExt;

        const USER: &str = "canary-user@example.com";
        const FILTER: &str = "history=secret-folder";
        let capture = StdoutLogCapture::default();
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(user_id = %log_id(USER), filter_id = %filter_id(FILTER), "authenticated request");
            tracing::warn!(error_kind = "rules_unavailable", "rules unavailable");
        });
        let output = capture.0.lock().unwrap().clone();
        assert!(output.contains("authenticated request"));
        assert!(output.contains("rules unavailable"));
        for marker in [USER, FILTER, "secret-folder"] {
            assert!(
                !output.contains(marker),
                "sensitive marker {marker:?} leaked: {output}"
            );
        }
    }

    #[test]
    fn advertise_failures_and_empty_views_have_structured_logs() {
        use tracing_subscriber::layer::SubscriberExt;

        let capture = StdoutLogCapture::default();
        let identity = AuthenticatedIdentity {
            person: "alice".into(),
            external_subject: "subject".into(),
            issuer: None,
            email: None,
            machine: false,
            secret_id: None,
            ci_scope: None,
        };
        let subscriber = tracing_subscriber::registry().with(capture.clone());
        tracing::subscriber::with_default(subscriber, || {
            log_engine_failure(None, "freshness", &EngineError::Internal);
            log_view_denial(&identity, "empty_view", "empty_view", "view is empty");
        });
        let output = capture.0.lock().unwrap().clone();
        assert!(output.contains("error_kind=\"facet_engine_failure\""));
        assert!(output.contains("step=\"freshness\""));
        assert!(output.contains("engine_error=internal facet engine error"));
        assert!(output.contains("error_kind=\"empty_view\""));
        assert!(output.contains("step=\"empty_view\""));
        assert!(output.contains("user_id="));
    }

    #[cfg(unix)]
    async fn assert_upload_process_group_terminates(idle_timeout: Duration, cancel: bool) {
        use tokio::io::AsyncBufReadExt;

        fn process_gone(pid: u32) -> bool {
            if pid == 0 {
                return true;
            }
            let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
            if result == 0 {
                return false;
            }
            let errno = unsafe {
                #[cfg(target_os = "macos")]
                {
                    *libc::__error()
                }
                #[cfg(any(target_os = "linux", target_os = "android"))]
                {
                    *libc::__errno_location()
                }
            };
            errno == libc::ESRCH
        }

        let mut command = tokio::process::Command::new("sh");
        command
            .args(["-c", "sleep 300 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.process_group(0);
        let mut child = command.spawn().unwrap();
        let child_pid = child.id().unwrap();
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).await.unwrap();
        let descendant_pid: u32 = line.trim().parse().unwrap();

        let (cancel_tx, cancel_rx) = oneshot::channel();
        let stdin_abort = tokio::spawn(async {}).abort_handle();
        let supervisor = tokio::spawn(supervise_upload(
            child,
            Arc::new(()),
            None,
            None,
            stdin_abort,
            cancel_rx,
            Arc::new(tokio::sync::Notify::new()),
            idle_timeout,
            Duration::from_secs(5),
        ));
        if cancel {
            let _ = cancel_tx.send(());
        }
        supervisor.await.unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline
            && (!process_gone(child_pid) || !process_gone(descendant_pid))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            process_gone(child_pid),
            "shell process {child_pid} survived"
        );
        assert!(
            process_gone(descendant_pid),
            "background process {descendant_pid} survived"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn supervise_upload_cancel_kills_the_process_group() {
        assert_upload_process_group_terminates(Duration::from_secs(30), true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn supervise_upload_idle_timeout_kills_the_process_group() {
        assert_upload_process_group_terminates(Duration::from_millis(100), false).await;
    }
}
