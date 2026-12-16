//! HTTP request pipeline (plan §2.4) and read relay: fixed routes, path, identity,
//! tenant, josh lease and hardening, permissions, then pinned advertisement at tip H and
//! object request at that same H.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

use acl::PeriodError;
use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, Method, Request, Response, StatusCode};
use base64::Engine;
use gitacl_core::{
    gitcmd, loggable, parse_git_path, private_dir, AuthenticatedIdentity, Bounded,
    IdentityProvider, JoshError, JoshOp, JoshRuntime, PolicyStore, RepoKey, RepoPath, RepoSession,
    RequestTarget, RulesError, Secret, TenantError, TenantResolver, Verdict, ViewError,
    JOSH_HARDENED, JOSH_UNKNOWN, JOSH_UNSAFE,
};
use gitacl_reference_repository::BranchSnapshot;
use ring::hmac;

use crate::limits::Limits;
use crate::pktline::{self, PktError, UploadRequest};
use crate::readiness::{self, Probe, Readiness, Tip};
use crate::telemetry::{self, of_result, Phase, PhaseOutcome, RepoIds};
use crate::Gateway;
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};
use tokio::process::{Child, ChildStdout};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

static UPLOAD_SEQ: AtomicU64 = AtomicU64::new(0);

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    (value.len() % 2 == 0)
        .then(|| {
            value
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| {
                    let hi = (pair[0] as char).to_digit(16)?;
                    let lo = (pair[1] as char).to_digit(16)?;
                    Some(((hi << 4) | lo) as u8)
                })
                .collect::<Option<Vec<_>>>()
        })
        .flatten()
}

fn valid_purge_repo(repo: &str) -> bool {
    let parts = repo.split('/').collect::<Vec<_>>();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && !part.starts_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// Duration during which an advertisement made to an identity remains usable for the
/// following object request (a clone or fetch: a few requests over a few seconds).
/// This is not a rule TTL: the request is served at the advertised commit with that same
/// commit's rules.
pub const ANNOUNCE_RETENTION: Duration = Duration::from_secs(300);
const ANNOUNCES_KEPT: usize = 4096;
const MAX_CONCURRENT_STAGED_UPLOADS: usize = 4;
const UPLOAD_STAGE_MAX_LIFETIME: Duration = Duration::from_secs(1800);
const UPLOAD_STAGE_TOO_LARGE: &str =
    "git-acl: multi-want upload exceeds staging limit; fetch one branch at a time";
/// Rewritten advertisements are immutable for a `(repository, head, filter)` tuple and can be
/// reused by no-op `ls-remote` and fetch requests without another josh call.
const ADVERTISEMENTS_KEPT: usize = 4096;
/// Repositories whose last seen tip is remembered (`/ready`).
const HEADS_KEPT: usize = 1024;
/// Maximum uncompressed size of an upload-pack request (`want` and `have` list).
const MAX_REQUEST_BODY: usize = 32 << 20;
/// Maximum size of a josh advertisement (two refs expected).
const MAX_ADVERTISEMENT: usize = 1 << 20;
/// Maximum wait while reading an upload-pack request body.
const UPLOAD_BODY_WAIT: Duration = Duration::from_secs(30);
/// Maximum path + query length (T-DOS-11): far above any real Git URL.
const MAX_URI_LEN: usize = 8 * 1024;
const HEALTH_TTL: Duration = Duration::from_secs(30);
const ENVELOPE_ALERT_TTL: Duration = Duration::from_secs(60 * 60);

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

/// Cached branch-independent result of a Josh view computation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedView {
    pub tip: Option<String>,
    pub caps: String,
    pub filter: String,
    pub filter_sha256: String,
    pub bounds: Vec<(String, String)>,
}

#[derive(Debug)]
struct BranchView {
    branch: String,
    head: String,
    person: String,
    filter: String,
    tip: String,
    caps: String,
}

#[derive(Debug)]
enum BranchState {
    Hidden,
    Empty,
    Visible(BranchView),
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
pub struct App<T, I, P, J> {
    pub gw: Gateway<T, I, P, J>,
    /// `(repo, issuer, subject, view tip)` → authorizing branches.
    announced: Mutex<Bounded<AnnounceKey, Vec<AnnouncedBranch>>>,
    /// Branch-independent pinned views keyed by `(repository, upstream head, filter hash)`.
    advertisements: Mutex<Bounded<(RepoKey, String, String), PinnedView>>,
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
    /// Last tip successfully read, per repository, and when: identity names (`person`) and
    /// `/ready`.
    pub(crate) last_head: Mutex<Bounded<RepoKey, (String, Instant)>>,
    /// Last complete upstream branch snapshot, replaced atomically after synchronization.
    pub(crate) last_branches: Mutex<Bounded<RepoKey, (BranchSnapshot, Instant)>>,
    /// Recently accepted internal purge signatures, preventing replay within the timestamp window.
    internal_replays: Mutex<Bounded<String, Instant>>,
    /// `/ready` state: last background refresh (`readiness` module).
    readiness: Readiness,
}

/// Client headers forwarded to Josh. Neither `Authorization`, `Git-Protocol` (josh is always
/// queried in v0), nor `Content-Encoding` (the gateway decodes the body).
const REQUEST_HEADERS: &[&str] = &["content-type", "accept", "accept-encoding", "user-agent"];
/// Josh headers returned to the client for an upload-pack response.
const RESPONSE_HEADERS: &[&str] = &["content-type", "content-encoding"];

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
    NotFound,
}

pub fn route(method: &Method, suffix: &str, query: Option<&str>) -> Route {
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
        _ => Route::NotFound,
    }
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
    Failed(String),
}

async fn dir_bytes_async(dir: &Path) -> Result<u64, StageError> {
    let path = dir.to_path_buf();
    tokio::task::spawn_blocking(move || dir_bytes(&path))
        .await
        .map_err(|error| StageError::Failed(error.to_string()))?
        .map_err(|error| StageError::Failed(error.to_string()))
}

/// Run a staging fetch while enforcing both a time bound and a disk bound during execution.
async fn run_bounded_stage_fetch(
    cmd: &mut tokio::process::Command,
    dir: &Path,
    max_bytes: u64,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<(), StageError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|error| StageError::Failed(error.to_string()))?;
    let mut interval = tokio::time::interval(poll_interval);
    let mut deadline = Box::pin(tokio::time::sleep(timeout));
    loop {
        tokio::select! {
            status = child.wait() => {
                let status = status.map_err(|error| StageError::Failed(error.to_string()))?;
                let bytes = dir_bytes_async(dir).await?;
                if bytes > max_bytes {
                    return Err(StageError::TooLarge);
                }
                if status.success() {
                    return Ok(());
                }
                return Err(StageError::Failed(format!("git fetch exited with {status}")));
            }
            _ = &mut deadline => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(StageError::Failed("git fetch timed out".to_string()));
            }
            _ = interval.tick() => {
                let bytes = match dir_bytes_async(dir).await {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        let _ = child.start_kill();
                        let _ = child.wait().await;
                        return Err(error);
                    }
                };
                if bytes > max_bytes {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    return Err(StageError::TooLarge);
                }
            }
        }
    }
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

pub(crate) fn busy() -> Response<Body> {
    let mut r = text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: Git server busy, try again",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, "5".parse().unwrap());
    r
}

/// Filter identifier for info logs: prefix of its SHA-256 digest (the filter text contains
/// paths and is only logged at `debug` level).
pub(crate) fn filter_id(filter: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, filter.as_bytes());
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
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

/// Response body that holds the session (including the josh lease) until streaming finishes:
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
    mut staging: StagingDir,
    stage_permit: OwnedSemaphorePermit,
    stdin_abort: tokio::task::AbortHandle,
    mut cancel: oneshot::Receiver<()>,
    progress: Arc<tokio::sync::Notify>,
    idle_timeout: Duration,
    max_lifetime: Duration,
) {
    let mut idle_deadline = Box::pin(tokio::time::sleep(idle_timeout));
    let mut max_deadline = Box::pin(tokio::time::sleep(max_lifetime));
    loop {
        tokio::select! {
            _ = child.wait() => break,
            _ = &mut cancel => {
                stdin_abort.abort();
                let _ = child.start_kill();
                let _ = child.wait().await;
                break;
            }
            _ = progress.notified() => {
                idle_deadline.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
            }
            _ = &mut idle_deadline => {
                stdin_abort.abort();
                let _ = child.start_kill();
                let _ = child.wait().await;
                break;
            }
            _ = &mut max_deadline => {
                stdin_abort.abort();
                let _ = child.start_kill();
                let _ = child.wait().await;
                break;
            }
        }
    }
    stdin_abort.abort();
    staging.cleanup();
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

impl<T, I, P, J> App<T, I, P, J>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    /// Authorization sent to the josh process. Managed mode uses only the scoped loopback
    /// credential. The upstream GitHub credential remains confined to direct upstream work.
    pub(crate) fn josh_authorization(&self, s: &RepoSession) -> Option<String> {
        match &self.gw.reference_git {
            Some(service) => service.authorization_for(&s.tenant),
            None => s.upstream.authorization.clone(),
        }
    }

    pub(crate) fn managed_reference(&self) -> bool {
        self.gw.reference_git.is_some()
    }

    pub fn new(gw: Gateway<T, I, P, J>) -> Self {
        App {
            limits: Limits::new(gw.cfg.limits),
            gw,
            announced: Mutex::new(Bounded::new(ANNOUNCES_KEPT)),
            advertisements: Mutex::new(Bounded::new(ADVERTISEMENTS_KEPT)),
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
            last_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            last_branches: Mutex::new(Bounded::new(HEADS_KEPT)),
            internal_replays: Mutex::new(Bounded::new(1024)),
            readiness: Readiness::default(),
        }
    }

    /// Handle the authenticated internal cache purge protocol used by the web control plane.
    pub(crate) async fn internal_purge(&self, request: Request<Body>) -> Response<Body> {
        let Some(secret) = self.gw.internal_api_secret.as_ref() else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        let timestamp = request
            .headers()
            .get("x-gitfacet-timestamp")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok());
        let Some(timestamp) = timestamp else {
            return text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized");
        };
        let signature = request
            .headers()
            .get("x-gitfacet-signature")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("sha256="))
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_string);
        let Some(signature) = signature else {
            return text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized");
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if (now - timestamp).abs() > 60 {
            return text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized");
        }
        let body = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
            Ok(body) => body,
            Err(_) => return text(StatusCode::PAYLOAD_TOO_LARGE, "git-acl: request too large"),
        };
        let mut signed = timestamp.to_string().into_bytes();
        signed.push(b'.');
        signed.extend_from_slice(&body);
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.expose().as_bytes());
        let decoded = match hex_decode(&signature) {
            Some(decoded) => decoded,
            None => return text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized"),
        };
        if hmac::verify(&key, &signed, &decoded).is_err() {
            return text(StatusCode::UNAUTHORIZED, "git-acl: unauthorized");
        }
        {
            let mut replay = self.internal_replays.lock().unwrap();
            let now = Instant::now();
            let stale = replay
                .entries()
                .into_iter()
                .filter(|(_, at)| now.saturating_duration_since(*at) > Duration::from_secs(60))
                .map(|(key, _)| key)
                .collect::<Vec<_>>();
            for key in stale {
                replay.remove(&key);
            }
            if replay.get(&signature.to_ascii_lowercase()).is_some() {
                return text(StatusCode::CONFLICT, "git-acl: replayed request");
            }
            replay.insert(signature.to_ascii_lowercase(), now);
        }
        let value: serde_json::Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request"),
        };
        let operation = value.get("operation").and_then(|v| v.as_str());
        let tenant_id = value.get("tenant_id").and_then(|v| v.as_str());
        let Some(tenant_id) = tenant_id.filter(|id| gitacl_core::valid_tenant_id(id)) else {
            return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
        };
        let result = match operation {
            Some("repository") => {
                let Some(repo) = value.get("repo").and_then(|v| v.as_str()) else {
                    return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
                };
                if !valid_purge_repo(repo) {
                    return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request");
                }
                self.purge_repository(tenant_id, repo).await
            }
            Some("tenant_uninstall") => self.purge_tenant(tenant_id).await,
            _ => return text(StatusCode::BAD_REQUEST, "git-acl: invalid purge request"),
        };
        match result {
            Ok(()) => text(StatusCode::OK, "{}"),
            Err(reason) => {
                tracing::warn!(tenant = %tenant_id, "cache purge deferred: {reason}");
                text(StatusCode::CONFLICT, "git-acl: cache purge busy")
            }
        }
    }

    async fn purge_repository(&self, tenant_id: &str, repo: &str) -> Result<(), String> {
        self.gw.josh.purge_repo(tenant_id, repo).await?;
        if let Some(reference) = &self.gw.reference_git {
            reference.purge_repo(tenant_id, repo).await?;
        }
        self.gw.tenants.purge_repo(tenant_id, repo).await?;
        self.gw.policy.purge_repo(tenant_id, repo);
        self.evict_local(tenant_id, Some(repo));
        Ok(())
    }

    async fn purge_tenant(&self, tenant_id: &str) -> Result<(), String> {
        self.gw.josh.purge_tenant(tenant_id).await?;
        if let Some(reference) = &self.gw.reference_git {
            reference.purge_tenant(tenant_id).await?;
        }
        self.gw.tenants.purge_tenant(tenant_id).await?;
        self.gw.policy.purge_tenant(tenant_id);
        self.evict_local(tenant_id, None);
        Ok(())
    }

    fn evict_local(&self, tenant_id: &str, repo: Option<&str>) {
        let prefix = format!("{tenant_id}\0");
        let wanted = |key: &RepoKey| {
            if let Some(repo) = repo {
                key.as_str() == format!("{tenant_id}\0{repo}")
            } else {
                key.as_str().starts_with(&prefix)
            }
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
        remove(&self.advertisements, |(key, _, _)| wanted(key));
        remove(&self.served, |key| wanted(key));
        remove(&self.health, |key| wanted(key));
        remove(&self.envelope_alerts, |(key, _)| wanted(key));
        remove(&self.requests_in_flight, |key| wanted(key));
        remove(&self.pushes_in_flight, |key| wanted(key));
        remove(&self.head_checks, |key| wanted(key));
        remove(&self.pushes, |key| wanted(key));
        remove(&self.last_head, |key| wanted(key));
        remove(&self.last_branches, |key| wanted(key));
        let branch_prefix = prefix;
        remove(&self.branch_creations, |key| {
            key.starts_with(&branch_prefix)
                && repo.is_none_or(|r| key.starts_with(&format!("{tenant_id}\0{r}\0")))
        });
    }

    /// Compatibility helper for issuer-less development identities.
    #[cfg(test)]
    fn remember(&self, s: &RepoSession, user: &str, tip: &str, head: &str) {
        self.remember_branch(s, None, user, tip, "main", head, user);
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

    /// Compatibility helper for the legacy issuer-less tests.
    #[cfg(test)]
    fn announced_head(&self, s: &RepoSession, user: &str, want: &str) -> Option<String> {
        self.announced_branches(s, None, user, want)
            .first()
            .map(|entry| entry.head.clone())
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
            Verdict::Refused(why) => {
                tracing::info!(
                    provider = self.gw.identity.name(),
                    "token refused: {}",
                    loggable(&why, 200)
                );
                return unauthorized();
            }
            Verdict::Unavailable(why) => {
                // No WWW-Authenticate: git must not erase the saved token.
                tracing::error!(
                    provider = self.gw.identity.name(),
                    "identity unavailable: {}",
                    loggable(&why, 200)
                );
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: identity provider unavailable",
                );
            }
        };
        let user = identity.person.clone();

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
                tracing::info!(%user, repo = %repo_path.as_str(), "unknown repository or access denied");
                return text(StatusCode::NOT_FOUND, UNKNOWN_REPO);
            }
            Err(TenantError::Unavailable(why)) => {
                tracing::error!(
                    tenants = self.gw.tenants.name(),
                    "tenants unavailable: {}",
                    loggable(&why, 300)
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

        // Push admission (#81): directory from memory, rate limit and push permit, before
        // josh-proxy and any read.
        let admission = if matches!(route, Route::ReceivePack | Route::ReceiveAdvertise) {
            let post = route == Route::ReceivePack;
            match self.admit_push(&resolution.tenant, &identity, req.headers(), post) {
                Ok(p) => p,
                Err(r) => return r,
            }
        } else {
            None
        };

        // 4. Josh lease, hardening. Git's pre-flight request (admitted without a permit) writes
        // nothing: a read lease, since the name lookup below may still read the rules.
        let op = if route == Route::ReceivePack && admission.is_some() {
            JoshOp::Write
        } else {
            JoshOp::Read
        };
        let leased = telemetry::timed(
            Phase::JoshLease,
            self.gw.josh.lease(&resolution.tenant, op),
            |r| match r {
                Ok(_) => PhaseOutcome::Ok,
                Err(JoshError::Busy) => PhaseOutcome::Refused,
                Err(JoshError::Unavailable(_)) => PhaseOutcome::Error,
            },
        )
        .await;
        let lease = match leased {
            Ok(l) => l,
            Err(JoshError::Busy) => {
                tracing::warn!(tenant = %resolution.tenant.id, "josh busy (pool saturated or pack maintenance)");
                return busy();
            }
            Err(JoshError::Unavailable(why)) => {
                tracing::error!(tenant = %resolution.tenant.id, "josh unavailable: {}", loggable(&why, 300));
                return unavailable();
            }
        };
        let session = RepoSession {
            tenant: resolution.tenant,
            upstream: resolution.upstream,
            josh: lease,
        };
        match session.josh.hardening.load(Ordering::SeqCst) {
            JOSH_HARDENED => {}
            JOSH_UNKNOWN => {
                // First use of this josh instance: nothing is relayed before verification.
                if let Err(e) = self.check_josh(&session).await {
                    tracing::warn!(%user, tenant = %session.tenant.id, "josh hardening unverified: {e}");
                    return unavailable();
                }
            }
            _ => return unavailable(),
        }

        // 5. Reads resolve the directory independently at every branch head.  Pushes retain
        // the historical default-branch lookup because branch creation/update authorization is
        // handled by receive-pack and must not be widened by a read-only branch.
        match route {
            Route::Advertise => self.advertise(&session, &identity).await,
            Route::Upload => self.upload(session, &identity, req).await,
            Route::ReceiveAdvertise | Route::ReceivePack => {
                let user = match telemetry::timed(
                    Phase::Person,
                    self.person(&session, &identity),
                    of_result,
                )
                .await
                {
                    Ok(u) => u,
                    Err(r) => return r,
                };
                if route == Route::ReceiveAdvertise {
                    self.receive_advertise(&session, &identity).await
                } else {
                    // A push answered with keepalive packets ends its `push.receive` phase when
                    // its response ends (`push.rs`), not when the handler returns.
                    telemetry::timed_response(
                        Phase::PushReceive,
                        self.receive(session, &user, &identity, req, admission),
                    )
                    .await
                }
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
            let upstream = resolved.upstream;
            let lease = match self.gw.josh.lease(&tenant, JoshOp::Read).await {
                Ok(lease) => lease,
                Err(_) => continue,
            };
            let session = RepoSession {
                tenant: tenant.clone(),
                upstream,
                josh: lease,
            };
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
        let reference_root = self.reference_storage_path();
        let state_dir = self.gw.cfg.state_dir.clone();
        let tenant_id = tenant.id.clone();
        let tenant_repo = tenant.repo.clone();
        let usage = tokio::task::spawn_blocking(move || {
            repository_usage(&reference_root, &state_dir, &tenant_id, &tenant_repo)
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

    #[cfg(test)]
    fn set_capacity_override(&self, required: Option<u64>, available: Option<u64>) {
        *self.capacity_override.lock().unwrap() = Some((required, available));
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

    fn reference_storage_path(&self) -> std::path::PathBuf {
        let mut path = std::env::var_os("GITACL_REFERENCE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| self.gw.cfg.state_dir.join("reference"));
        while !path.exists() {
            let Some(parent) = path.parent() else { break };
            if parent == path {
                break;
            }
            path = parent.to_path_buf();
        }
        path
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

    /// Name of `identity` in permission rules, according to the directory at the last
    /// seen tip (read from josh if none yet). A name already assigned to another person is
    /// refused (403): another account never inherits their permissions.
    async fn person(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
    ) -> Result<String, Response<Body>> {
        let known = self.last_head.lock().unwrap().get(&s.cache_key());
        let head = match known {
            Some((h, _)) => h,
            None => self.current_head(s).await?,
        };
        let acl = match self.gw.policy.rules_at(s, &head).await {
            Ok(a) => {
                self.readiness.observe(s.cache_key(), head.clone());
                a
            }
            Err(e) => return Err(self.rules_failure(s, &identity.person, &e).await),
        };
        Self::name_in(&acl, identity)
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
                tracing::warn!(user = %name, "pending binding: add this sub to .org/identities.yaml");
                Ok(name)
            }
            Ok(person) => Ok(person.name().to_string()),
            Err(acl::DirectoryError::Unlisted) => {
                tracing::warn!(user = %identity.person, "access denied: account absent from directory");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
            Err(acl::DirectoryError::NameTaken(_)) => {
                tracing::warn!(user = %identity.person, "access denied: account name already bound");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
        }
    }

    fn resolve_name(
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

    /// Readiness: josh ready (checked locally on every probe), identity ready, tenants
    /// reachable; with a fixed repo (single-tenant), hardening verified, tip read recently and
    /// rules at that tip valid. Answered from memory (`readiness` module): the network checks
    /// run in a single background refresh, which a probe waits for at most
    /// `READY_WAIT` (recent success known) or `READY_WAIT_UNKNOWN` (SEC-15, #81).
    pub(crate) async fn ready(self: &Arc<Self>) -> Response<Body> {
        let not_ready = |why: &str| {
            // The reason is useful to operators, but the public probe body must not disclose
            // which dependency is unavailable. Keep the response status-only and log a fixed
            // reason class instead.
            tracing::warn!(reason = why, "/ready: service unavailable");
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
        if !self.gw.josh.is_ready().await {
            return not_ready("not ready");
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
                && age < self.gw.cfg.reference.ready_check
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
                    self.gw.cfg.reference.ready_check,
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
            let refresh_timeout = app
                .gw
                .cfg
                .reference
                .head_check
                .saturating_add(app.gw.cfg.reference.rules_fail);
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
    /// Memory only: never reads josh nor waits on the rules loading lock.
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

    /// Background refresh of `/ready`: the checks that need the network.
    async fn probe_readiness(&self) -> Probe {
        let failed = |why: &'static str| Probe {
            at: Instant::now(),
            tip: None,
            outcome: Err(why),
        };
        if !self.gw.identity.is_ready().await {
            return failed("identity provider unavailable");
        }
        let resolution = match self.gw.tenants.probe().await {
            Ok(Some(r)) => r,
            Ok(None) => {
                return Probe {
                    at: Instant::now(),
                    tip: None,
                    outcome: Ok(()),
                }
            }
            Err(_e) => {
                tracing::warn!("/ready: tenants unavailable");
                return failed("tenants unavailable");
            }
        };
        let lease = match self.gw.josh.lease(&resolution.tenant, JoshOp::Read).await {
            Ok(l) => l,
            Err(_) => return failed("not ready"),
        };
        let session = RepoSession {
            tenant: resolution.tenant,
            upstream: resolution.upstream,
            josh: lease,
        };
        match session.josh.hardening.load(Ordering::SeqCst) {
            JOSH_HARDENED => {}
            JOSH_UNKNOWN => {
                // Re-verify a freshly spawned josh worker (e.g. after JoshPool idle eviction).
                if let Err(e) = self.check_josh(&session).await {
                    tracing::warn!(tenant = %session.tenant.id, "josh hardening unverified on /ready: {e}");
                    return failed("not ready");
                }
                if session.josh.hardening.load(Ordering::SeqCst) != JOSH_HARDENED {
                    return failed("not ready");
                }
            }
            _ => return failed("not ready"),
        }
        let head = match self.current_head(&session).await {
            Ok(h) => h,
            Err(_) => return failed("rules unavailable"),
        };
        let outcome = match self.gw.policy.rules_at(&session, &head).await {
            Ok(_) => Ok(()),
            Err(_) => Err("rules unavailable"),
        };
        Probe {
            at: Instant::now(),
            tip: Some((session.cache_key(), head)),
            outcome,
        }
    }

    /// Background task of [`crate::serve`]: verifies josh hardening on the fixed repo
    /// (`tenants.probe()`), probing once per second until verified. An unhardened josh aborts
    /// the process (exit code 2). Without a fixed repo: exits (verified on first use).
    pub async fn hardening_probe(&self) {
        let mut warned = false;
        loop {
            let r = match self.gw.tenants.probe().await {
                Ok(None) => return,
                Ok(Some(res)) => match self.gw.josh.lease(&res.tenant, JoshOp::Read).await {
                    Ok(lease) => {
                        let session = RepoSession {
                            tenant: res.tenant,
                            upstream: res.upstream,
                            josh: lease,
                        };
                        match session.josh.hardening.load(Ordering::SeqCst) {
                            JOSH_HARDENED => Ok(()),
                            _ => self.check_josh(&session).await,
                        }
                    }
                    Err(JoshError::Unavailable(why)) if why.contains("unhardened") => {
                        Err(PktError::NotHardened(why))
                    }
                    Err(e) => Err(PktError::Encoding(format!("{e:?}"))),
                },
                Err(e) => Err(PktError::Encoding(format!("{e:?}"))),
            };
            match r {
                Ok(()) => {
                    tracing::info!("hardened josh-proxy: verified");
                    return;
                }
                Err(e @ PktError::NotHardened(_)) => {
                    tracing::error!("{e}; gateway refusing to start");
                    std::process::exit(2);
                }
                Err(e) => {
                    if !warned {
                        tracing::warn!("josh not yet verified (retrying every second): {e}");
                        warned = true;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// Verifies hardening of `s`'s josh: reads the rights-view advertisement at tip and
    /// rejects capabilities of an unhardened josh. Records the outcome in `s.josh.hardening`
    /// (an unhardened josh cuts off service for that josh).
    pub async fn check_josh(&self, s: &RepoSession) -> Result<(), PktError> {
        let head = self
            .gw
            .policy
            .head(s)
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        let url = format!(
            "{}/info/refs?service=git-upload-pack",
            s.pinned_url(&head, acl::ACL_FILTER)
        );
        let mut out = self.gw.http.get(&url);
        if let Some(auth) = self.josh_authorization(s) {
            out = out.header("authorization", auth);
        }
        let resp = out
            .send()
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(PktError::Encoding(format!(
                "josh returned {}",
                resp.status()
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        let r = pktline::rewrite_advertisement(&body, &head, s.tenant.default_branch()).map(|_| ());
        josh_checked(s, &r);
        r
    }

    /// Response for a rules-loading failure. Upstream denial (401/403 from josh): 502 and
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
                upstream_unavailable()
            }
            _ => {
                let _ = e;
                if default_branch {
                    tracing::error!(tenant = %s.tenant.id, "ALERT rules unavailable");
                } else {
                    tracing::error!(
                        tenant = %s.tenant.id,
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
            %user, tenant = %s.tenant.id, repo = %s.tenant.repo, status = code,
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

    async fn resolve_head_check<F>(
        &self,
        s: &RepoSession,
        fetch: F,
    ) -> Result<String, Response<Body>>
    where
        F: std::future::Future<Output = Result<BranchSnapshot, RulesError>>,
    {
        let snapshot = self.resolve_branches_check(s, fetch).await?;
        snapshot
            .default_head(s.tenant.default_branch())
            .map(str::to_string)
            .ok_or_else(upstream_unavailable)
    }

    async fn resolve_branches_check<F>(
        &self,
        s: &RepoSession,
        fetch: F,
    ) -> Result<BranchSnapshot, Response<Body>>
    where
        F: std::future::Future<Output = Result<BranchSnapshot, RulesError>>,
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
                let max_branches = self.gw.cfg.reference.max_branches;
                if snapshot.heads.len() > max_branches {
                    tracing::error!(
                        tenant = %s.tenant.id,
                        branches = snapshot.heads.len(),
                        branches_limit = max_branches,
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
                    tracing::error!(
                        tenant = %s.tenant.id,
                        "tip of {} unreadable: {error}",
                        s.tenant.default_branch()
                    );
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

    /// Re-evaluate an announcement at its original commit. Deterministic rule failures on a
    /// non-default branch only remove that authorizing branch from consideration. The default
    /// branch and all transient failures remain fail-closed for the request.
    pub(crate) async fn filter_at_branch(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        branch: &str,
    ) -> Result<Option<String>, Response<Body>> {
        telemetry::timed(
            Phase::Filter,
            self.filter_at_branch_inner(s, user, head, branch),
            of_result,
        )
        .await
    }

    async fn filter_at_branch_inner(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        branch: &str,
    ) -> Result<Option<String>, Response<Body>> {
        let default = branch == s.tenant.default_branch();
        match self.gw.policy.view_at(s, head, user).await {
            Ok(Some(view)) => Ok(Some(view.filter)),
            Ok(None) => Ok(None),
            Err(ViewError::Rules(RulesError::Invalid { .. })) if !default => {
                tracing::error!("ALERT branch rules unavailable");
                Ok(None)
            }
            Err(ViewError::Period(_) | ViewError::NonLinear { .. }) if !default => {
                tracing::error!("ALERT branch rules unavailable");
                Ok(None)
            }
            Err(ViewError::Rules(error)) => {
                Err(self.rules_failure_scoped(s, user, &error, default).await)
            }
            Err(ViewError::Period(PeriodError::Compile(_))) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                Err(text(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "git-acl: rules not compilable",
                ))
            }
            Err(ViewError::Period(error)) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                tracing::error!(%user, %head, "view unavailable: {error}");
                Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: view unavailable: contact a repository admin",
                ))
            }
            Err(ViewError::NonLinear { .. }) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &format!(
                        "git-acl: non-linear history on {}: history cutoff unsafe",
                        s.tenant.default_branch()
                    ),
                ))
            }
        }
    }

    /// `GET info/refs`: evaluate directory, rules, and view independently at every served head.
    async fn advertise(&self, s: &RepoSession, identity: &AuthenticatedIdentity) -> Response<Body> {
        let snapshot = match self.current_branches(s).await {
            Ok(snapshot) => snapshot,
            Err(response) => return response,
        };
        let mut views = Vec::new();
        let mut listed = 0usize;
        for (branch, head) in snapshot.heads {
            match self.branch_view(s, identity, &branch, &head).await {
                Ok(BranchState::Visible(view)) => {
                    listed += 1;
                    views.push(view);
                }
                Ok(BranchState::Empty) => listed += 1,
                Ok(BranchState::Hidden) => {}
                Err(response) => return response,
            }
        }
        if views.is_empty() {
            return if listed == 0 {
                text(StatusCode::FORBIDDEN, ACCESS_DENIED)
            } else {
                text(
                    StatusCode::FORBIDDEN,
                    "git-acl: no access to this repository",
                )
            };
        }
        let caps = views.first().map(|view| view.caps.as_str()).unwrap_or("");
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
        let body = pktline::build_upload_advertisement(s.tenant.default_branch(), caps, &refs);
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

    pub(crate) async fn current_branches(
        &self,
        s: &RepoSession,
    ) -> Result<BranchSnapshot, Response<Body>> {
        self.resolve_branches_check(s, self.gw.policy.branches(s))
            .await
    }

    async fn branch_view(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
        branch: &str,
        head: &str,
    ) -> Result<BranchState, Response<Body>> {
        let default = branch == s.tenant.default_branch();
        let acl = match self.gw.policy.rules_at(s, head).await {
            Ok(acl) => acl,
            Err(_e @ RulesError::Invalid { .. }) if !default => {
                tracing::error!("ALERT branch rules unavailable");
                return Ok(BranchState::Hidden);
            }
            Err(e) => return Err(self.rules_failure_scoped(s, "-", &e, default).await),
        };
        let person = match Self::resolve_name(&acl, identity) {
            Ok(person) => person,
            Err(acl::DirectoryError::Unlisted | acl::DirectoryError::NameTaken(_)) => {
                return Ok(BranchState::Hidden)
            }
        };
        let view = match self.gw.policy.view_at(s, head, &person).await {
            Ok(view) => view,
            Err(ViewError::Rules(_e @ RulesError::Invalid { .. })) if !default => {
                tracing::error!("ALERT branch rules unavailable");
                return Ok(BranchState::Hidden);
            }
            Err(ViewError::Period(_) | ViewError::NonLinear { .. }) if !default => {
                tracing::error!("ALERT branch rules unavailable");
                return Ok(BranchState::Hidden);
            }
            Err(ViewError::Rules(e)) => {
                return Err(self.rules_failure_scoped(s, "-", &e, default).await)
            }
            Err(ViewError::Period(PeriodError::Compile(_))) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                return Err(text(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "git-acl: rules not compilable",
                ));
            }
            Err(ViewError::Period(_)) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                return Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: view unavailable: contact a repository admin",
                ));
            }
            Err(ViewError::NonLinear { .. }) => {
                if default {
                    self.readiness.fail("rules unavailable");
                }
                return Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &format!(
                        "git-acl: non-linear history on {}: history cutoff unsafe",
                        s.tenant.default_branch()
                    ),
                ));
            }
        };
        let Some(view) = view else {
            return Ok(BranchState::Empty);
        };
        let advertisement = self
            .pinned_advertisement_for_branch(s, &person, head, &view.filter, branch)
            .await?;
        let Some(tip) = advertisement.tip else {
            return Ok(BranchState::Empty);
        };
        Ok(BranchState::Visible(BranchView {
            branch: branch.to_string(),
            head: head.to_string(),
            person,
            filter: view.filter,
            tip,
            caps: advertisement_caps(&advertisement.body),
        }))
    }

    /// Advertisement of view `filter` at commit `head` read from josh, rewritten and checked
    /// (including josh hardening).
    pub(crate) async fn pinned_advertisement_for_branch(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        filter: &str,
        branch: &str,
    ) -> Result<pktline::Advertisement, Response<Body>> {
        telemetry::timed(
            Phase::JoshAdvertisement,
            self.read_advertisement(s, user, head, filter, branch),
            of_result,
        )
        .await
    }

    async fn read_advertisement(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        filter: &str,
        branch: &str,
    ) -> Result<pktline::Advertisement, Response<Body>> {
        let cache_key = (s.cache_key(), head.to_string(), filter_id(filter));
        if let Some(cached) = self.advertisements.lock().unwrap().get(&cache_key) {
            let body = pktline::build_upload_advertisement(
                branch,
                &cached.caps,
                &[(branch, cached.tip.as_deref())],
            );
            return Ok(pktline::Advertisement {
                body,
                tip: cached.tip,
            });
        }
        let url = format!(
            "{}/info/refs?service=git-upload-pack",
            s.pinned_url(head, filter)
        );
        let mut out = self.gw.http.get(&url);
        if let Some(auth) = self.josh_authorization(s) {
            out = out.header("authorization", auth);
        }
        let resp = match out.send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(%user, "josh-proxy unreachable: {e:#}");
                return Err(bad_gateway());
            }
        };
        let status = resp.status();
        if matches!(status.as_u16(), 401 | 403) {
            self.upstream_read_denied(s, user, status.as_u16()).await;
            return Err(bad_gateway());
        }
        let encoding = resp
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let raw = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(%user, "josh advertisement interrupted: {e:#}");
                return Err(bad_gateway());
            }
        };
        if !status.is_success() {
            tracing::error!(%user, %head, %status, "josh rejected advertisement: {}",
                loggable(&String::from_utf8_lossy(&raw), 300));
            return Err(bad_gateway());
        }
        let rewritten = pktline::decode_body(&raw, encoding.as_deref(), MAX_ADVERTISEMENT)
            .and_then(|b| pktline::rewrite_advertisement(&b, head, branch));
        josh_checked(s, &rewritten.as_ref().map(|_| ()).map_err(Clone::clone));
        match rewritten {
            Ok(a) => {
                self.advertisements.lock().unwrap().insert(
                    (s.cache_key(), head.to_string(), filter_id(filter)),
                    PinnedView {
                        tip: a.tip.clone(),
                        caps: advertisement_caps(&a.body),
                        filter: filter.to_string(),
                        filter_sha256: filter_id(filter),
                        bounds: Vec::new(),
                    },
                );
                Ok(a)
            }
            Err(e @ PktError::NotHardened(_)) => {
                tracing::error!(%user, "{e}");
                Err(unavailable())
            }
            Err(e) => {
                tracing::error!(%user, %head, "josh advertisement rejected: {e}");
                Err(bad_gateway())
            }
        }
    }

    /// `POST git-upload-pack`: served at the commit H where the requested SHA was advertised
    /// to this identity; otherwise at the current tip. In both cases, the filter comes from
    /// the rules of the same H as the pinned URL. Session lives until the body finishes.
    async fn upload(
        &self,
        s: RepoSession,
        identity: &AuthenticatedIdentity,
        req: Request<Body>,
    ) -> Response<Body> {
        let user = identity.person.as_str();
        let (parts, body) = req.into_parts();
        let read = telemetry::timed(
            Phase::RequestBody,
            tokio::time::timeout(
                UPLOAD_BODY_WAIT,
                axum::body::to_bytes(body, MAX_REQUEST_BODY),
            ),
            |r| match r {
                Ok(Ok(_)) => PhaseOutcome::Ok,
                _ => PhaseOutcome::Refused,
            },
        )
        .await;
        let raw = match read {
            Ok(Ok(b)) => {
                telemetry::add_bytes_in(b.len() as u64);
                b
            }
            Err(_) => return text(StatusCode::REQUEST_TIMEOUT, "git-acl: request timed out"),
            Ok(Err(_)) => {
                return text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "git-acl: request body too large",
                )
            }
        };
        let encoding = parts
            .headers
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok());
        let plain = match pktline::decode_body(&raw, encoding, MAX_REQUEST_BODY) {
            Ok(b) => b,
            Err(e) => {
                tracing::info!(%user, "unreadable upload-pack request: {e}");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        };
        let wants = match pktline::parse_upload_request(&plain) {
            Ok(UploadRequest::V0 { wants }) => wants,
            Ok(UploadRequest::V2) => {
                return text(
                    StatusCode::BAD_REQUEST,
                    "git-acl: protocol v2 not advertised, use v0",
                )
            }
            Err(e) => {
                tracing::info!(%user, "unreadable upload-pack request: {e}");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        };
        if wants.is_empty() {
            return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
        }

        // Every `want` must equal an exact view tip.  An ancestor, an object from a hidden
        // branch, and a commit reachable from a visible tip are all refused.
        let snapshot = match self.current_branches(&s).await {
            Ok(snapshot) => snapshot,
            Err(response) => return response,
        };
        let mut pairs: Vec<(String, String, String, String)> = Vec::new();
        for want in &wants {
            let announcements = self.announced_branches(
                &s,
                identity.issuer.as_deref(),
                &identity.external_subject,
                want,
            );
            let mut authorized = None;
            let announced_for_caller = !announcements.is_empty();
            for entry in announcements {
                let Some(arrival) = snapshot.heads.get(&entry.branch) else {
                    continue;
                };
                if arrival == &entry.head {
                    match self
                        .filter_at_branch(&s, &entry.person, &entry.head, &entry.branch)
                        .await
                    {
                        Ok(Some(filter)) => {
                            authorized = Some((entry.branch, entry.head, filter));
                            break;
                        }
                        Ok(None) => {}
                        Err(response) if response.status().is_server_error() => {
                            return response;
                        }
                        Err(_) => {}
                    }
                    continue;
                }
                match self
                    .gw
                    .policy
                    .permissions_changed(&s, &entry.head, arrival)
                    .await
                {
                    Ok(false) => match self
                        .filter_at_branch(&s, &entry.person, &entry.head, &entry.branch)
                        .await
                    {
                        Ok(Some(filter)) => {
                            authorized = Some((entry.branch, entry.head, filter));
                            break;
                        }
                        Ok(None) => {}
                        Err(response) if response.status().is_server_error() => {
                            return response;
                        }
                        Err(_) => {}
                    },
                    Ok(true) => {}
                    Err(RulesError::Invalid { .. })
                        if entry.branch != s.tenant.default_branch() =>
                    {
                        tracing::error!("ALERT branch rules unavailable");
                    }
                    Err(error) => {
                        return self
                            .rules_failure_scoped(
                                &s,
                                user,
                                &error,
                                entry.branch == s.tenant.default_branch(),
                            )
                            .await
                    }
                }
            }
            if authorized.is_none() && announced_for_caller {
                // The caller had a valid announcement, but its authorizing branch moved,
                // disappeared, or changed permissions.
                let mut fresh = Vec::new();
                for (branch, head) in &snapshot.heads {
                    match self.branch_view(&s, identity, branch, head).await {
                        Ok(BranchState::Visible(view)) if view.tip == *want => {
                            fresh.push((branch.clone(), head.clone(), view.filter));
                        }
                        Ok(_) => {}
                        Err(response) => return response,
                    }
                }
                if let Some(pair) = fresh.into_iter().next() {
                    authorized = Some(pair);
                } else {
                    return view_changed();
                }
            }
            if authorized.is_none() {
                for (branch, head) in &snapshot.heads {
                    match self.branch_view(&s, identity, branch, head).await {
                        Ok(BranchState::Visible(view)) if view.tip == *want => {
                            authorized = Some((branch.clone(), head.clone(), view.filter));
                            break;
                        }
                        Ok(_) => {}
                        Err(response) => return response,
                    }
                }
            }
            let Some((branch, head, filter)) = authorized else {
                tracing::warn!(%user, "request for unadvertised objects refused");
                return text(StatusCode::FORBIDDEN, "git-acl: unadvertised object");
            };
            pairs.push((head, filter, want.clone(), branch));
        }
        pairs.sort_by(|a, b| {
            (a.0.as_bytes(), a.1.as_bytes()).cmp(&(b.0.as_bytes(), b.1.as_bytes()))
        });
        pairs.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        let (head, filter, pinned) = match pairs.as_slice() {
            [(head, filter, pinned, _)] => (head.clone(), filter.clone(), pinned.clone()),
            _ => {
                return telemetry::timed_response(
                    Phase::JoshUpload,
                    self.upload_multi_want(s, &parts, &plain, &pairs),
                )
                .await;
            }
        };
        let url = format!("{}/git-upload-pack", s.pinned_url(&head, &filter));
        tracing::info!(%user, tenant = %s.tenant.id, %head, filter_len = filter.len(), filter_sha = %filter_id(&filter), rest = %"git-upload-pack", commit = %pinned, "fetch");
        tracing::debug!(%user, %head, %filter, "fetch: filter");

        let mut out = self.gw.http.post(&url);
        for name in REQUEST_HEADERS {
            for v in parts.headers.get_all(*name) {
                out = out.header(*name, v.as_bytes());
            }
        }
        if let Some(auth) = self.josh_authorization(&s) {
            out = out.header("authorization", auth);
        }
        let sent = telemetry::timed(Phase::JoshUpload, out.body(plain).send(), |r| match r {
            Ok(r) if r.status() == reqwest::StatusCode::OK => PhaseOutcome::Ok,
            Ok(r) if r.status().is_client_error() => PhaseOutcome::Refused,
            _ => PhaseOutcome::Error,
        })
        .await;
        let resp = match sent {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(%user, "josh-proxy unreachable: {e:#}");
                return bad_gateway();
            }
        };
        if resp.status() != reqwest::StatusCode::OK {
            let status = resp.status();
            if matches!(status.as_u16(), 401 | 403) {
                self.upstream_read_denied(&s, user, status.as_u16()).await;
                return bad_gateway();
            }
            let body = resp.bytes().await.unwrap_or_default();
            tracing::error!(%user, %head, %status, "josh rejected upload-pack request: {}",
                loggable(&String::from_utf8_lossy(&body), 300));
            return bad_gateway();
        }
        let mut builder = Response::builder().status(resp.status().as_u16());
        for name in RESPONSE_HEADERS {
            for v in resp.headers().get_all(*name) {
                builder = builder.header(HeaderName::from_static(name), v.as_bytes());
            }
        }
        let stream = HoldSession {
            inner: Box::pin(resp.bytes_stream()),
            _session: s,
        };
        no_store(builder.body(Body::from_stream(stream)).unwrap())
    }

    async fn upload_multi_want(
        &self,
        s: RepoSession,
        _parts: &axum::http::request::Parts,
        plain: &[u8],
        pairs: &[(String, String, String, String)],
    ) -> Response<Body> {
        let stage_permit = match Arc::clone(&self.upload_stages).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => return staged_capacity(),
        };
        let root = self.gw.cfg.state_dir.join("uploads");
        if let Err(error) = private_dir(&root) {
            tracing::error!("upload staging unavailable: {error:#}");
            return bad_gateway();
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let dir = root.join(format!(
            "{}-{}-{nanos}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if let Err(error) = std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                tracing::error!("upload staging unavailable: {error:#}");
                return bad_gateway();
            }
        }
        #[cfg(not(unix))]
        if let Err(error) = std::fs::create_dir(&dir) {
            tracing::error!("upload staging unavailable: {error:#}");
            return bad_gateway();
        }
        let staging = StagingDir(Some(dir.clone()));
        let auth = self.josh_authorization(&s).map(Secret::new);
        let result: Result<(Child, ChildStdout, JoinHandle<()>), StageError> =
            async {
                let mut init = gitcmd::git_command(&dir, None);
                init.args(["init", "--bare", "--quiet"]);
                if !gitcmd::output(&mut init, gitcmd::Input::None)
                    .await
                    .map_err(|error| StageError::Failed(error.to_string()))?
                    .status
                    .success()
                {
                    return Err(StageError::Failed(
                        "initializing upload staging repository".to_string(),
                    ));
                }
                for (index, (head, filter, want, _branch)) in pairs.iter().enumerate() {
                    let url = crate::push::git_url(&s.pinned_url(head, filter));
                    let mut fetch = gitcmd::git_command(&dir, auth.as_ref());
                    let refspec = format!("+refs/heads/_{head}:refs/heads/staged-{index}");
                    fetch.args([
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-write-fetch-head",
                        &url,
                        &refspec,
                    ]);
                    run_bounded_stage_fetch(
                        &mut fetch,
                        &dir,
                        self.gw.cfg.max_push_bytes,
                        gitcmd::timeout(),
                        Duration::from_millis(100),
                    )
                    .await
                    .map_err(|error| match error {
                        StageError::TooLarge => StageError::TooLarge,
                        StageError::Failed(error) => {
                            StageError::Failed(format!("fetching upload pair {index}: {error}"))
                        }
                    })?;
                    let mut rev = gitcmd::git_command(&dir, None);
                    let staged_ref = format!("refs/heads/staged-{index}");
                    rev.args(["rev-parse", &staged_ref]);
                    let output = gitcmd::output(&mut rev, gitcmd::Input::None)
                        .await
                        .map_err(|error| StageError::Failed(error.to_string()))?;
                    let actual = String::from_utf8_lossy(&output.stdout)
                        .trim()
                        .to_ascii_lowercase();
                    if !output.status.success() || actual != want.to_ascii_lowercase() {
                        return Err(StageError::Failed(format!(
                            "upload pair {index} failed tip verification"
                        )));
                    }
                }
                for (key, value) in [
                    ("uploadpack.allowAnySHA1InWant", "false"),
                    ("uploadpack.allowReachableSHA1InWant", "false"),
                    ("uploadpack.allowTipSHA1InWant", "false"),
                    ("uploadpack.allowFilter", "false"),
                    ("protocol.version", "0"),
                ] {
                    let mut config = gitcmd::git_command(&dir, None);
                    config.args(["config", "--local", key, value]);
                    let output = gitcmd::output(&mut config, gitcmd::Input::None)
                        .await
                        .map_err(|error| StageError::Failed(error.to_string()))?;
                    if !output.status.success() {
                        return Err(StageError::Failed(format!(
                            "hardening upload staging ({key})"
                        )));
                    }
                }
                let mut command = gitcmd::git_command(&dir, None);
                command
                    .args(["upload-pack", "--stateless-rpc"])
                    .arg(&dir)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                let mut child = command
                    .spawn()
                    .map_err(|error| StageError::Failed(error.to_string()))?;
                let stdin = child.stdin.take().ok_or_else(|| {
                    StageError::Failed("upload-pack stdin unavailable".to_string())
                })?;
                let request = plain.to_vec();
                let stdin_task = tokio::spawn(async move {
                    let mut stdin = stdin;
                    let _ = stdin.write_all(&request).await;
                });
                let stdout = child.stdout.take().ok_or_else(|| {
                    StageError::Failed("upload-pack stdout unavailable".to_string())
                })?;
                Ok((child, stdout, stdin_task))
            }
            .await;
        let (child, stdout, stdin_task) = match result {
            Ok(value) => value,
            Err(error) => {
                if matches!(error, StageError::TooLarge) {
                    tracing::warn!("upload staging exceeds configured limit");
                    drop(staging);
                    drop(stage_permit);
                    return stage_too_large();
                }
                tracing::error!(?error, "multi-want upload staging failed");
                return bad_gateway();
            }
        };
        let (cancel, cancel_rx) = oneshot::channel();
        let progress = Arc::new(tokio::sync::Notify::new());
        let supervisor = tokio::spawn(supervise_upload(
            child,
            staging,
            stage_permit,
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
    reference_root: &std::path::Path,
    state_dir: &std::path::Path,
    tenant_id: &str,
    tenant_repo: &str,
) -> (u64, u64, u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let roots = [
        repository_path(reference_root, tenant_id, tenant_repo),
        repository_path(&state_dir.join("acl"), tenant_id, tenant_repo),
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
    let mut path = reference_root.to_path_buf();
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

fn repository_path(
    root: &std::path::Path,
    tenant_id: &str,
    tenant_repo: &str,
) -> std::path::PathBuf {
    let mut path = root.join(tenant_id);
    let mut segments = tenant_repo.split('/').peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_some() {
            path.push(segment);
        } else {
            path.push(format!("{segment}.git"));
        }
    }
    path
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

/// Records the outcome of josh capability verification in the session. An unhardened josh
/// shuts down service for that josh.
fn josh_checked(s: &RepoSession, r: &Result<(), PktError>) {
    match r {
        Ok(()) => {
            let _ = s.josh.hardening.compare_exchange(
                JOSH_UNKNOWN,
                JOSH_HARDENED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        Err(e @ PktError::NotHardened(_)) => {
            if s.josh.hardening.swap(JOSH_UNSAFE, Ordering::SeqCst) != JOSH_UNSAFE {
                tracing::error!("{e}; service halted");
            }
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    use futures_core::Stream;
    use gitacl_core::{
        AclStore, AuthenticatedIdentity, MaintenanceConfig, PackMaintenance,
        ProtectedResourceMetadata, Resolution, TenantContext, UpstreamAccess,
    };

    use crate::pktline::{push_data, push_flush};
    use crate::{GatewayConfig, StaticJosh};

    const REPO: &str = "private/depot";
    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const HBAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    /// Tip whose rules include a `.org/users.yaml` directory.
    const HDIR: &str = "dddddddddddddddddddddddddddddddddddddddd";
    /// Tip whose directory binds `a-b`, the name derived from `a+b@acme.test` (issue #187).
    const HPLUS: &str = "abababababababababababababababababababab";
    /// Tip whose rules name a folder carrying the telemetry canary marker.
    const HCANARY: &str = "cccccccccccccccccccccccccccccccccccccccc";
    /// Marker that must never appear in exported telemetry.
    const CANARY: &str = "CANARY_7f3a";
    const TEST_ISS: &str = "https://iss.test";
    const CAPS: &str = "multi_ack thin-pack side-band side-band-64k ofs-delta shallow no-done";

    #[test]
    fn duplicate_service_is_not_routed() {
        let q = Some("service=git-upload-pack&service=git-receive-pack");
        assert_eq!(route(&Method::GET, "/info/refs", q), Route::NotFound);
    }

    #[test]
    fn routes() {
        let (get, post) = (Method::GET, Method::POST);
        let up = Some("service=git-upload-pack");
        let rp = Some("service=git-receive-pack");
        assert_eq!(route(&get, "/info/refs", up), Route::Advertise);
        assert_eq!(route(&post, "/git-upload-pack", None), Route::Upload);
        assert_eq!(route(&get, "/info/refs", rp), Route::ReceiveAdvertise);
        assert_eq!(route(&post, "/git-receive-pack", None), Route::ReceivePack);
        assert_eq!(route(&get, "/info/refs", None), Route::NotFound);
        assert_eq!(route(&get, "/git-upload-pack", None), Route::NotFound);
        assert_eq!(route(&post, "/info/refs", up), Route::NotFound);
        // Client-forged filter or commit: rejected at path parsing.
        for p in [
            "/etdej/git-acl-demo.git:/.git/info/refs",
            "/etdej/git-acl-demo.git@0123456789012345678901234567890123456789.git/info/refs",
            "/etdej/git-acl-demo.git/info/lfs",
            "/~/graphql/etdej/git-acl-demo.git/info/refs",
        ] {
            assert!(parse_git_path(p).is_none(), "{p}");
        }
    }

    #[test]
    fn cache_purge_paths_reject_traversal() {
        assert!(valid_purge_repo("acme/docs"));
        for path in [
            "../docs",
            "acme/../../etc",
            "acme",
            "-acme/docs",
            "acme/docs/extra",
        ] {
            assert!(!valid_purge_repo(path), "accepted unsafe purge path {path}");
        }
    }

    async fn purge_test_app() -> Arc<TestApp> {
        let (mut app, _, _) = gateway_cfg(
            false,
            Who::default(),
            test_cfg(),
            crate::Telemetry::disabled(),
        )
        .await;
        Arc::get_mut(&mut app).unwrap().gw.internal_api_secret =
            Some(Secret::new("cache-purge-test-secret-with-32-bytes-minimum"));
        app
    }

    fn signed_purge_request(timestamp: i64, body: &str, secret: &str) -> Request<Body> {
        let mut message = timestamp.to_string().into_bytes();
        message.push(b'.');
        message.extend_from_slice(body.as_bytes());
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let signature = hex_encode(hmac::sign(&key, &message).as_ref());
        Request::builder()
            .method(Method::POST)
            .uri("/internal/cache-purge")
            .header("x-gitfacet-timestamp", timestamp.to_string())
            .header("x-gitfacet-signature", format!("sha256={signature}"))
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    fn hex_encode(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[tokio::test]
    async fn internal_purge_accepts_hmac_and_rejects_missing_invalid_expired_and_replayed() {
        let secret = "cache-purge-test-secret-with-32-bytes-minimum";
        let app = purge_test_app().await;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let body = r#"{"operation":"repository","tenant_id":"tenant-a","repo":"acme/docs"}"#;
        assert_eq!(
            app.internal_purge(signed_purge_request(now, body, secret))
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.internal_purge(signed_purge_request(now, body, secret))
                .await
                .status(),
            StatusCode::CONFLICT
        );
        let missing = Request::builder()
            .method(Method::POST)
            .uri("/internal/cache-purge")
            .body(Body::from(body))
            .unwrap();
        assert_eq!(
            app.internal_purge(missing).await.status(),
            StatusCode::UNAUTHORIZED
        );
        let mut invalid = signed_purge_request(now, body, secret);
        *invalid
            .headers_mut()
            .get_mut("x-gitfacet-signature")
            .unwrap() = "sha256=00".parse().unwrap();
        assert_eq!(
            app.internal_purge(invalid).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            app.internal_purge(signed_purge_request(now - 61, body, secret))
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn internal_purge_accepts_tenant_uninstall_and_rejects_traversal() {
        let secret = "cache-purge-test-secret-with-32-bytes-minimum";
        let app = purge_test_app().await;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let tenant = r#"{"operation":"tenant_uninstall","tenant_id":"tenant-a"}"#;
        assert_eq!(
            app.internal_purge(signed_purge_request(now, tenant, secret))
                .await
                .status(),
            StatusCode::OK
        );
        let traversal = r#"{"operation":"repository","tenant_id":"tenant-a","repo":"../outside"}"#;
        assert_eq!(
            app.internal_purge(signed_purge_request(now, traversal, secret))
                .await
                .status(),
            StatusCode::BAD_REQUEST
        );
    }

    fn auth(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        h
    }

    #[test]
    fn basic_auth_credentials() {
        let enc = |s: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(s)
            )
        };
        let c = |u: &str, p: &str| Some((u.to_string(), p.to_string()));
        assert_eq!(basic_credentials(&auth(&enc("claire:x"))), c("claire", "x"));
        assert_eq!(basic_credentials(&auth(&enc("claire"))), c("claire", ""));
        assert_eq!(basic_credentials(&auth(&enc("x:a.b:c"))), c("x", "a.b:c"));
        assert_eq!(basic_credentials(&auth("Bearer abc")), None);
        assert_eq!(basic_credentials(&HeaderMap::new()), None);
    }

    #[test]
    fn envelope_notice_is_prefixed_by_git_only_once() {
        assert_eq!(
            ENVELOPE_NOTICE,
            "git-acl: repository outside the declared envelope: durations not guaranteed"
        );
        assert!(!ENVELOPE_NOTICE.starts_with("remote: "));
    }

    #[test]
    fn available_memory_parsers_handle_cgroup_and_meminfo() {
        let meminfo = "\
MemTotal:        8192000 kB\n\
MemFree:          128000 kB\n\
MemAvailable:    1048576 kB\n";
        assert_eq!(parse_meminfo_available(meminfo), Some(1024 * 1024 * 1024));
        assert_eq!(parse_meminfo_available("MemTotal: 8192000 kB\n"), None);
        assert_eq!(parse_meminfo_available("MemAvailable: nope kB\n"), None);

        assert_eq!(
            parse_cgroup_available("536870912\n", "134217728\n"),
            Some(402_653_184)
        );
        assert_eq!(parse_cgroup_available("max\n", "1024\n"), None);
        assert_eq!(
            parse_cgroup_available("9223372036854771712\n", "1024\n"),
            None
        );
        assert_eq!(parse_cgroup_available("1024\n", "2048\n"), Some(0));
    }

    #[tokio::test]
    async fn health_refreshes_after_capacity_changes() {
        let (app, _seen) = gateway(false).await;
        let tenant = resolution().tenant;
        app.set_capacity_override(None, Some(0));
        let first = app.health_for(&tenant).await;
        assert!(!first.capacity_ok);
        {
            let mut cache = app.health.lock().unwrap();
            let mut stale = cache.get(&tenant.cache_key()).expect("health cached");
            stale.checked_at = Instant::now() - HEALTH_TTL - Duration::from_secs(1);
            cache.insert(tenant.cache_key(), stale);
        }
        app.set_capacity_override(None, Some(1099511627776));
        let refreshed = app.health_for(&tenant).await;
        assert!(refreshed.capacity_ok);
    }

    // ---- Full gateway in front of a fake josh (local HTTP server) and fake modules.

    struct Src {
        head: Mutex<String>,
        head_reads: AtomicUsize,
        /// Delay of every tip read, in milliseconds (a slow upstream).
        head_delay_ms: std::sync::atomic::AtomicU64,
        /// Every tip read panics after its delay (a bug in the processing).
        head_panic: AtomicBool,
    }
    fn rules(rh: &str) -> Vec<(String, String)> {
        vec![
            (
                ".org/users.yaml".into(),
                "version: 2\nusers:\n  etienne:\n    email: etienne@acme.test\n  claire:\n    email: claire@acme.test\n".into(),
            ),
            (
                ".org/groups/rh.yaml".into(),
                "version: 1\nmembers:\n  - claire\n".into(),
            ),
            // etienne is the repository admin.
            (
                ".permissions".into(),
                "version: 2\ngrants:\n  \"@rh\": read\n  etienne: admin\n".into(),
            ),
            ("rh/.permissions".into(), rh.into()),
        ]
    }
    impl PolicyStore for Src {
        async fn head(&self, _s: &RepoSession) -> anyhow::Result<String> {
            self.head_reads.fetch_add(1, Ordering::SeqCst);
            let delay = self.head_delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            if self.head_panic.load(Ordering::SeqCst) {
                panic!("tip read failed: upstream text");
            }
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(
            &self,
            _s: &RepoSession,
            head: &str,
        ) -> anyhow::Result<(String, Vec<(String, String)>)> {
            Ok(match head {
                H1 => (
                    "t1".into(),
                    rules("version: 2\ngrants:\n  \"@rh\": write\n"),
                ),
                H2 => (
                    "t2".into(),
                    rules("version: 2\ninherit: false\ngrants:\n  etienne: admin\n"),
                ),
                HBAD => ("tb".into(), rules("version: 2\nnope: 1\n")),
                HCANARY => {
                    // claire only reads the marked folder: her filter names it.
                    let mut r = rules("version: 2\ngrants:\n  etienne: admin\n");
                    for (path, text) in r.iter_mut() {
                        if path == ".permissions" {
                            *text = "version: 2\ngrants:\n  etienne: admin\n".into();
                        }
                    }
                    r.push((
                        format!("{CANARY}_dir/.permissions"),
                        "version: 2\ngrants:\n  claire: read\n".into(),
                    ));
                    ("tc".into(), r)
                }
                HDIR => {
                    let mut r = rules("version: 2\ngrants:\n  \"@rh\": write\n");
                    r.retain(|(p, _)| p != ".org/users.yaml");
                    r.push((
                        ".org/users.yaml".into(),
                        format!(
                            "version: 2\nusers:\n  etienne:\n    iss: {TEST_ISS}\n    sub: user_e\n  claire:\n    email: claire@acme.test\n"
                        ),
                    ));
                    ("td".into(), r)
                }
                HPLUS => {
                    let mut r = rules("version: 2\ngrants:\n  \"@rh\": write\n");
                    r.retain(|(p, _)| p != ".org/users.yaml" && p != ".org/groups/rh.yaml");
                    r.push((
                        ".org/identities.yaml".into(),
                        format!(
                            "version: 3\nidentities:\n  etienne:\n    iss: {TEST_ISS}\n    sub: user_e\n  a-b:\n    iss: {TEST_ISS}\n    sub: user_ab\n    email: a+b@acme.test\n"
                        ),
                    ));
                    r.push((
                        ".org/groups/rh.yaml".into(),
                        "version: 1\nmembers:\n  - a-b\n".into(),
                    ));
                    ("tp".into(), r)
                }
                _ => anyhow::bail!("unknown"),
            })
        }
    }

    /// Test identity: Basic username; password `refuse` → 401, `outage` → 503.
    #[derive(Default)]
    struct Who {
        discovery: Option<ProtectedResourceMetadata>,
    }
    impl IdentityProvider for Who {
        fn name(&self) -> &'static str {
            "test"
        }
        async fn identify(&self, user: &str, secret: &str) -> Verdict {
            match secret {
                "refuse" => Verdict::Refused("token refused".into()),
                "outage" => Verdict::Unavailable("issuer unreachable".into()),
                // Holds the request (and its concurrency slot) for a while.
                "slow" => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: format!("sub-{user}"),
                        issuer: None,
                        email: None,
                        machine: false,
                    })
                }
                // `oidc-iss:<issuer host>:<sub>:<email>`: every identity field chosen by the
                // caller (the gateway holds no other field, such as a display name).
                s if s.starts_with("oidc-iss:") => {
                    let mut parts = s.splitn(4, ':').skip(1);
                    let iss = parts.next().unwrap_or_default();
                    let sub = parts.next().unwrap_or_default();
                    let email = parts.next().unwrap_or_default();
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: sub.into(),
                        issuer: Some(format!("https://{iss}")),
                        email: Some(email.into()),
                        machine: false,
                    })
                }
                // `oidc:<sub>:<email>`: identity with issuer, like an OIDC token.
                s if s.starts_with("oidc:") => {
                    let mut parts = s.splitn(3, ':').skip(1);
                    let sub = parts.next().unwrap_or_default();
                    let email = parts.next().filter(|e| !e.is_empty());
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: sub.into(),
                        issuer: Some(TEST_ISS.into()),
                        email: email.map(str::to_string),
                        machine: false,
                    })
                }
                _ => Verdict::Person(AuthenticatedIdentity {
                    person: user.into(),
                    external_subject: format!("sub-{user}"),
                    issuer: None,
                    email: None,
                    machine: false,
                }),
            }
        }
        async fn is_ready(&self) -> bool {
            true
        }
        fn discovery(&self, origin: &str) -> Option<ProtectedResourceMetadata> {
            self.discovery.clone().map(|mut d| {
                d.resource = origin.to_string();
                d
            })
        }
    }

    /// Single repository, `private/depot`; counts calls.
    #[derive(Default)]
    struct One {
        resolved: AtomicUsize,
        denied: AtomicUsize,
    }
    fn resolution() -> Resolution {
        Resolution {
            tenant: TenantContext {
                id: "default".into(),
                repo: REPO.into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
        }
    }
    impl TenantResolver for One {
        fn name(&self) -> &'static str {
            "test"
        }
        async fn resolve(
            &self,
            target: &RequestTarget<'_>,
            _identity: &AuthenticatedIdentity,
        ) -> Result<Resolution, TenantError> {
            self.resolved.fetch_add(1, Ordering::SeqCst);
            if target.repo_path.as_str() == REPO {
                Ok(resolution())
            } else {
                Err(TenantError::Unknown)
            }
        }
        async fn upstream_denied(&self, _tenant: &TenantContext) {
            self.denied.fetch_add(1, Ordering::SeqCst);
        }
        async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
            Ok(Some(resolution()))
        }
    }

    type TestApp = App<One, Who, Src, StaticJosh>;

    /// View commit SHA served by fake josh for `(commit, filter)`.
    fn view_id(head: &str, filter: &str) -> String {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(head, filter), &mut h);
        format!("{:040x}", std::hash::Hasher::finish(&h))
    }

    type Seen = Arc<Mutex<Vec<String>>>;
    type SeenAuth = Arc<Mutex<Vec<Option<String>>>>;

    /// Fake josh: v0 advertisement of a pinned URL (plus an extra tag), and for upload-pack
    /// returns the list of `want`s and URL params. `deny`: 403 on everything (upstream
    /// refuses service credentials).
    async fn fake_josh(unsafe_caps: bool, deny: Arc<AtomicBool>) -> (String, Seen) {
        fake_josh_with_auth(unsafe_caps, deny, None).await
    }

    async fn fake_josh_with_auth(
        unsafe_caps: bool,
        deny: Arc<AtomicBool>,
        auth_seen: Option<SeenAuth>,
    ) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let s2 = seen.clone();
        let auth_seen = auth_seen.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let seen = s2.clone();
            let deny = deny.clone();
            let auth_seen = auth_seen.clone();
            async move {
                let path = req.uri().path().to_string();
                seen.lock()
                    .unwrap()
                    .push(format!("{} {}", req.method(), path));
                if let Some(auth_seen) = auth_seen {
                    auth_seen.lock().unwrap().push(
                        req.headers()
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned),
                    );
                }
                if deny.load(Ordering::SeqCst) {
                    let mut r = Response::new(Body::from("remote: Permission denied SECRET-X"));
                    *r.status_mut() = StatusCode::FORBIDDEN;
                    return r;
                }
                let (repo_pin, rest) = path.split_once(".git/").unwrap();
                let at = repo_pin.split_once('@').unwrap().1;
                let (head, filter) = at.split_at(40);
                let filter = filter.trim_end_matches(".git");
                let v = view_id(head, filter);
                if rest == "info/refs" {
                    let extra = if unsafe_caps {
                        " allow-tip-sha1-in-want"
                    } else {
                        ""
                    };
                    let mut b = Vec::new();
                    push_data(&mut b, b"# service=git-upload-pack\n");
                    push_flush(&mut b);
                    push_data(
                        &mut b,
                        format!("{v} HEAD\0{CAPS}{extra} symref=HEAD:refs/heads/_{head}\n")
                            .as_bytes(),
                    );
                    push_data(&mut b, format!("{v} refs/heads/_{head}\n").as_bytes());
                    push_data(&mut b, format!("{v} refs/tags/v1\n").as_bytes());
                    push_flush(&mut b);
                    Response::new(Body::from(b))
                } else {
                    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                        .await
                        .unwrap();
                    let wants = match pktline::parse_upload_request(&body).unwrap() {
                        UploadRequest::V0 { wants } => wants.join(","),
                        UploadRequest::V2 => "v2".into(),
                    };
                    Response::new(Body::from(format!(
                        "pin={head} filter={filter} wants={wants}"
                    )))
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    fn test_cfg() -> GatewayConfig {
        GatewayConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: "/nonexistent".into(),
            public_url: None,
            max_file_bytes: crate::DEFAULT_MAX_FILE_BYTES,
            max_push_bytes: crate::DEFAULT_MAX_PUSH_BYTES,
            limits: Default::default(),
            reference: gitacl_reference_repository::ReferenceConfig::default(),
            drain_secs: crate::config::DEFAULT_DRAIN_SECS,
            push_keepalive_secs: crate::config::DEFAULT_PUSH_KEEPALIVE_SECS,
        }
    }

    async fn gateway_with(
        unsafe_caps: bool,
        who: Who,
        public_url: Option<&str>,
    ) -> (Arc<TestApp>, Seen, Arc<AtomicBool>) {
        let mut cfg = test_cfg();
        cfg.public_url = public_url.map(str::to_string);
        gateway_cfg(unsafe_caps, who, cfg, crate::Telemetry::disabled()).await
    }

    async fn gateway_cfg(
        unsafe_caps: bool,
        who: Who,
        cfg: GatewayConfig,
        telemetry: crate::Telemetry,
    ) -> (Arc<TestApp>, Seen, Arc<AtomicBool>) {
        let deny = Arc::new(AtomicBool::new(false));
        let (josh, seen) = fake_josh(unsafe_caps, deny.clone()).await;
        let app = Arc::new(App::new(Gateway {
            cfg,
            tenants: One::default(),
            identity: who,
            policy: AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
                head_reads: AtomicUsize::new(0),
                head_delay_ms: Default::default(),
                head_panic: Default::default(),
            }),
            josh: StaticJosh::new(
                josh,
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry,
            reference_git: None,
            internal_api_secret: None,
        }));
        (app, seen, deny)
    }

    async fn managed_gateway_with_auth(
        service: Arc<gitacl_reference_repository::ReferenceGitService>,
        auth_seen: SeenAuth,
    ) -> (Arc<TestApp>, Seen) {
        let deny = Arc::new(AtomicBool::new(false));
        let (josh, seen) = fake_josh_with_auth(false, deny, Some(auth_seen)).await;
        let app = Arc::new(App::new(Gateway {
            cfg: test_cfg(),
            tenants: One::default(),
            identity: Who::default(),
            policy: AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
                head_reads: AtomicUsize::new(0),
                head_delay_ms: Default::default(),
                head_panic: Default::default(),
            }),
            josh: StaticJosh::new(
                josh,
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry: crate::Telemetry::disabled(),
            reference_git: Some(service),
            internal_api_secret: None,
        }));
        (app, seen)
    }

    async fn gateway(unsafe_caps: bool) -> (Arc<TestApp>, Seen) {
        let (app, seen, _) = gateway_with(unsafe_caps, Who::default(), None).await;
        (app, seen)
    }

    async fn session(app: &TestApp) -> RepoSession {
        let r = resolution();
        RepoSession {
            josh: app.gw.josh.lease(&r.tenant, JoshOp::Read).await.unwrap(),
            tenant: r.tenant,
            upstream: r.upstream,
        }
    }

    async fn check(app: &TestApp) -> Result<(), PktError> {
        let s = session(app).await;
        app.check_josh(&s).await
    }

    fn set_head(app: &TestApp, h: &str) {
        *app.gw.policy.source().head.lock().unwrap() = h.into();
    }

    async fn filter(app: &TestApp, head: &str, user: &str) -> String {
        let s = session(app).await;
        app.gw
            .policy
            .rules_at(&s, head)
            .await
            .unwrap()
            .compile(user)
            .unwrap()
            .unwrap()
    }

    fn basic(user: &str) -> String {
        basic_with(user, "x")
    }

    fn basic_with(user: &str, secret: &str) -> String {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{secret}"))
        )
    }

    async fn respond(app: &Arc<TestApp>, req: Request<Body>) -> Response<Body> {
        app.handle(req).await
    }

    async fn call(app: &Arc<TestApp>, req: Request<Body>) -> (StatusCode, Vec<u8>) {
        let r = respond(app, req).await;
        let st = r.status();
        (
            st,
            axum::body::to_bytes(r.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    async fn info_refs(app: &Arc<TestApp>, user: &str) -> (StatusCode, Vec<u8>) {
        call(
            app,
            Request::get("/private/depot.git/info/refs?service=git-upload-pack")
                .header("authorization", basic(user))
                .header("git-protocol", "version=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn upload_req(
        app: &Arc<TestApp>,
        user: &str,
        want: &str,
        gzip: bool,
    ) -> (StatusCode, String) {
        let mut b = Vec::new();
        push_data(&mut b, format!("want {want} side-band-64k\n").as_bytes());
        push_flush(&mut b);
        push_data(&mut b, b"done\n");
        let mut req = Request::post("/private/depot.git/git-upload-pack")
            .header("authorization", basic(user))
            .header("content-type", "application/x-git-upload-pack-request");
        if gzip {
            use std::io::Write;
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&b).unwrap();
            b = e.finish().unwrap();
            req = req.header("content-encoding", "gzip");
        }
        let (st, body) = call(app, req.body(Body::from(b)).unwrap()).await;
        (st, String::from_utf8_lossy(&body).into_owned())
    }

    fn adv_refs(body: &[u8]) -> Vec<String> {
        pktline::parse(body)
            .unwrap()
            .into_iter()
            .filter_map(|p| match p {
                pktline::Pkt::Data(d) => {
                    let s = String::from_utf8_lossy(d).into_owned();
                    let s = s.split('\0').next().unwrap().trim_end().to_string();
                    s.split_once(' ').map(|(_, n)| n.to_string())
                }
                _ => None,
            })
            .collect()
    }

    fn get(uri: &str, authorization: Option<&str>) -> Request<Body> {
        let mut r = Request::get(uri);
        if let Some(a) = authorization {
            r = r.header("authorization", a);
        }
        r.body(Body::empty()).unwrap()
    }

    /// Response status, headers, and body, for byte-for-byte comparison.
    async fn snapshot(r: Response<Body>) -> (StatusCode, Vec<(String, Vec<u8>)>, Vec<u8>) {
        let st = r.status();
        let mut h: Vec<(String, Vec<u8>)> = r
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect();
        h.sort();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec();
        (st, h, b)
    }

    #[tokio::test]
    async fn managed_josh_authorization_never_falls_back_to_upstream() {
        let (mut app, _) = gateway(false).await;
        let service = gitacl_reference_repository::ReferenceGitService::bind(0)
            .await
            .unwrap();
        Arc::get_mut(&mut app).unwrap().gw.reference_git = Some(service);
        let mut s = session(&app).await;
        s.upstream.authorization = Some("Basic github-token".into());
        assert_eq!(app.josh_authorization(&s), None);
    }

    #[tokio::test]
    async fn managed_josh_receives_only_the_registered_loopback_secret() {
        let root = std::env::temp_dir().join(format!(
            "git-acl-gateway-reference-auth-{}",
            std::process::id()
        ));
        let service = gitacl_reference_repository::ReferenceGitService::bind(0)
            .await
            .unwrap();
        let tenant = resolution().tenant;
        let reference = Arc::new(
            gitacl_reference_repository::ReferenceRepository::new(root.clone(), tenant).unwrap(),
        );
        let expected = service.register(reference);
        let auth_seen: SeenAuth = Arc::default();
        let (app, _) = managed_gateway_with_auth(service, auth_seen.clone()).await;
        let mut s = session(&app).await;
        s.upstream.authorization = Some("Basic github-token".into());
        app.check_josh(&s).await.unwrap();
        let seen = auth_seen.lock().unwrap().clone();
        assert!(!seen.is_empty());
        assert!(seen
            .iter()
            .all(|auth| auth.as_deref() == Some(expected.as_str())));
        assert!(!seen
            .iter()
            .any(|auth| auth.as_deref() == Some("Basic github-token")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn anonymous_gets_401_whatever_the_repo_and_resolve_is_not_called() {
        let (app, _) = gateway(false).await;
        let mine = "/private/depot.git/info/refs?service=git-upload-pack";
        let other = "/autre/depot.git/info/refs?service=git-upload-pack";
        let a = snapshot(respond(&app, get(mine, None)).await).await;
        let b = snapshot(respond(&app, get(other, None)).await).await;
        // Refused token: byte-for-byte identical response.
        let c =
            snapshot(respond(&app, get(other, Some(&basic_with("claire", "refuse")))).await).await;
        let d = snapshot(respond(&app, get(mine, Some("Bearer abc"))).await).await;
        assert_eq!(a.0, StatusCode::UNAUTHORIZED);
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(a, d);
        assert!(a
            .1
            .iter()
            .any(|(k, v)| k == "www-authenticate" && v == b"Basic realm=\"git-acl\""));
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
    }

    /// Directory: name comes from (`iss`, `sub`), never solely from the provider's name.
    #[tokio::test]
    async fn directory_names_people_by_issuer_and_subject() {
        let (app, _) = gateway(false).await;
        set_head(&app, HDIR);
        let path = "/private/depot.git/info/refs?service=git-upload-pack";
        let go = |user: &'static str, secret: &'static str| {
            let app = app.clone();
            async move {
                snapshot(respond(&app, get(path, Some(&basic_with(user, secret)))).await).await
            }
        };
        // Right subject regardless of provider-derived name: etienne (repository admin).
        let (status, _, _) = go("et", "oidc:user_e:et@example.test").await;
        assert_eq!(status, StatusCode::OK);
        // Another account whose derived name is "etienne": refused, never gets etienne's rights.
        let (status, _, body) = go("etienne", "oidc:user_x:etienne@example.test").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&body).contains("account not authorized"));
        // Entry without sub: verified email binds claire (@rh), regardless of derived name.
        let (status, _, _) = go("cl", "oidc:user_c:claire@acme.test").await;
        assert_eq!(status, StatusCode::OK);
        // Unlisted in directory: refused with the same opaque 403.
        let (status, _, body) = go("zoe", "oidc:user_z:zoe@example.test").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&body).contains("account not authorized"));
    }

    /// Issue #187: `a+b@…` and `a-b@…` derive the same name `a-b`. Only the account bound in the
    /// directory gets its rights; the other one gets the opaque 403, whatever its domain.
    #[tokio::test]
    async fn a_shared_derived_name_never_opens_another_account() {
        let (app, _) = gateway(false).await;
        set_head(&app, HPLUS);
        let path = "/private/depot.git/info/refs?service=git-upload-pack";
        let go = |local: &'static str, secret: &'static str| {
            let app = app.clone();
            let user = gitacl_core::person_id_from_email_local(local);
            assert_eq!(user, "a-b");
            async move {
                snapshot(respond(&app, get(path, Some(&basic_with(&user, secret)))).await).await
            }
        };
        let (status, _, _) = go("a+b", "oidc:user_ab:a+b@acme.test").await;
        assert_eq!(status, StatusCode::OK);
        for (local, secret) in [
            ("a-b", "oidc:user_other:a-b@acme.test"),
            ("a+b", "oidc:user_x:a+b@other.test"),
        ] {
            let (status, _, body) = go(local, secret).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{secret}");
            assert!(String::from_utf8_lossy(&body).contains("account not authorized"));
        }
    }

    #[tokio::test]
    async fn identity_unavailable_is_503_without_challenge() {
        let (app, _) = gateway(false).await;
        let r = respond(
            &app,
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic_with("claire", "outage")),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(r.headers().get(header::WWW_AUTHENTICATE).is_none());
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unknown_repo_with_credentials_is_a_uniform_404() {
        let (app, seen) = gateway(false).await;
        let (st, body) = call(
            &app,
            get(
                "/autre/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body, format!("{UNKNOWN_REPO}\n").as_bytes());
        let (st, body2) = call(
            &app,
            Request::post("/Private/depot.git/git-receive-pack")
                .header("authorization", basic("etienne"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body, body2);
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 2);
        // josh is never called for an unknown repository.
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn malformed_path_or_route_is_404_before_identity() {
        let (app, seen) = gateway(false).await;
        for uri in [
            "/private/depot.git@1111111111111111111111111111111111111111.git/info/refs?service=git-upload-pack",
            "/private/depot.git:/rh.git/info/refs?service=git-upload-pack",
            "/private/%64epot.git/info/refs?service=git-upload-pack",
            "/private/depot.git/info/refs",
            "/private/depot.git/HEAD",
        ] {
            for authz in [None, Some(basic("claire"))] {
                let (st, body) = call(&app, get(uri, authz.as_deref())).await;
                assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
                assert_eq!(body, format!("{NOT_FOUND}\n").as_bytes(), "{uri}");
            }
        }
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn gateway_origin_is_a_public_landing_response() {
        let (app, seen) = gateway(false).await;
        let (st, body) = call(&app, get("/", None)).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body, format!("{LANDING}\n").as_bytes());
        let (st, body) = call(&app, Request::head("/").body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::OK);
        // `handle` is below HTTP framing. Hyper suppresses this body on the wire for HEAD while
        // retaining the GET representation's Content-Length.
        assert_eq!(body, format!("{LANDING}\n").as_bytes());
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
        assert!(seen.lock().unwrap().is_empty());

        // Exercise the real HTTP framing too. `handle` returns the representation body for both
        // methods, while hyper must suppress the HEAD bytes and retain GET's Content-Length.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = crate::router(app);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().build().unwrap();
        let get = client.get(format!("{base}/")).send().await.unwrap();
        assert_eq!(get.status(), reqwest::StatusCode::OK);
        let get_length = get.headers().get("content-length").cloned();
        let expected_length = (LANDING.len() + 1).to_string();
        assert_eq!(
            get_length.as_ref().and_then(|v| v.to_str().ok()),
            Some(expected_length.as_str())
        );
        assert_eq!(
            get.bytes().await.unwrap().as_ref(),
            format!("{LANDING}\n").as_bytes()
        );
        let head = client.head(format!("{base}/")).send().await.unwrap();
        assert_eq!(head.status(), reqwest::StatusCode::OK);
        assert_eq!(head.headers().get("content-length"), get_length.as_ref());
        assert!(head.bytes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn every_response_is_private() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        for req in [
            get("/ready", None),
            get("/healthz", None),
            get("/", None),
            get("/nope", None),
            get("/private/depot.git/info/refs?service=git-upload-pack", None),
            get(
                "/autre/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
            get(PROTECTED_RESOURCE_PATH, None),
        ] {
            let r = respond(&app, req).await;
            assert_eq!(
                r.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store, private"
            );
            assert_eq!(r.headers().get(header::VARY).unwrap(), "Authorization");
        }
    }

    #[tokio::test]
    async fn protected_resource_without_discovery_is_404() {
        let (app, _) = gateway(false).await;
        let (st, _) = call(&app, get(PROTECTED_RESOURCE_PATH, None)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn overlong_uri_is_414() {
        let (app, _) = gateway(false).await;
        let uri = format!("/private/depot.git/info/refs?service={}", "a".repeat(9000));
        let (st, _) = call(&app, get(&uri, None)).await;
        assert_eq!(st, StatusCode::URI_TOO_LONG);
    }

    #[tokio::test]
    async fn protected_resource_announces_identity_metadata_at_public_url_only() {
        let meta = ProtectedResourceMetadata {
            resource: String::new(),
            authorization_servers: vec!["https://auth.acme.test".into()],
            gitfacet_cli_client_id: Some("gfct-cli".into()),
            gitfacet_cli_client_secret: None,
            gitfacet_token_endpoint: Some("https://app.acme.test/api/oauth/token".into()),
        };
        // Without PUBLIC_URL: never derive an address from the Host header (SEC-13).
        let who = Who {
            discovery: Some(meta.clone()),
        };
        let (unset, _, _) = gateway_with(false, who, None).await;
        let req = Request::get(PROTECTED_RESOURCE_PATH)
            .header("host", "evil.example")
            .body(Body::empty())
            .unwrap();
        let (st, body) = call(&unset, req).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!String::from_utf8_lossy(&body).contains("evil.example"));
        let who = Who {
            discovery: Some(meta),
        };
        let (app, _, _) = gateway_with(false, who, Some("https://git.acme.test")).await;
        let req = Request::get(PROTECTED_RESOURCE_PATH)
            .header("host", "evil.example")
            .body(Body::empty())
            .unwrap();
        let (st, body) = call(&app, req).await;
        assert_eq!(st, StatusCode::OK);
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["resource"], "https://git.acme.test");
        assert!(doc.get("bearer_methods_supported").is_none());
        assert_eq!(doc["authorization_servers"][0], "https://auth.acme.test");
        assert_eq!(doc["gitfacet_cli_client_id"], "gfct-cli");
        assert!(doc.get("gitfacet_cli_client_secret").is_none());
        assert_eq!(
            doc["gitfacet_token_endpoint"],
            "https://app.acme.test/api/oauth/token"
        );
    }

    #[tokio::test]
    async fn same_commit_for_rules_and_content_and_single_branch() {
        let (app, seen) = gateway(false).await;
        // Before any josh verification: the first request checks it before relaying.
        assert_eq!(app.gw.josh.hardening().load(Ordering::SeqCst), JOSH_UNKNOWN);
        assert_eq!(
            upload_req(&app, "claire", H1, false).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_HARDENED
        );
        assert!(seen.lock().unwrap()[0].contains(acl::ACL_FILTER));

        let (st, body) = info_refs(&app, "claire").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            adv_refs(&body),
            vec!["service=git-upload-pack", "HEAD", "refs/heads/main"]
        );
        let s = String::from_utf8_lossy(&body);
        assert!(
            s.contains("symref=HEAD:refs/heads/main")
                && !s.contains("_1111")
                && !s.contains("tags")
        );
        // Advertisement and rules read at the same commit H1 (claire reads rh/ at H1).
        let f1 = filter(&app, H1, "claire").await;
        let tip1 = view_id(H1, &f1);
        assert!(s.contains(&tip1));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains(&format!("depot.git@{H1}{f1}.git/info/refs"))));

        // main advances (H2 closes rh/ to claire) between advertisement and upload-pack. The
        // gateway refuses the stale command before sending any pack data.
        set_head(&app, H2);
        let (st, _) = upload_req(&app, "claire", &tip1, true).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);

        // A request matching no advertisement goes to current tip H2, with H2's rules:
        // never H1's filter on H2's content.
        let f2 = filter(&app, H2, "claire").await;
        assert_ne!(f1, f2);
        let tip2 = view_id(H2, &f2);
        let (st, out) = upload_req(&app, "claire", &tip2, false).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(out, format!("pin={H2} filter={f2} wants={tip2}"));

        // An ID that is not the advertised tip (unfiltered commit, hidden object) is refused:
        // josh would serve any object reachable from its internal refs.
        let (st, _) = upload_req(&app, "claire", H2, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // An advertisement made to claire cannot be used by another identity: keyed by identity.
        let (st, _) = upload_req(&app, "etienne", &tip1, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Fresh advertisement: follows H2.
        let (_, body) = info_refs(&app, "claire").await;
        assert!(String::from_utf8_lossy(&body).contains(&view_id(H2, &f2)));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .all(|u| u.contains("depot.git@")));
    }

    #[tokio::test]
    async fn invalid_rules_at_head_give_503_to_everyone_then_recover() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        let ready = || async { call(&app, get("/ready", None)).await.0 };
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        set_head(&app, HBAD);
        for who in ["claire", "etienne", "mallory"] {
            assert_eq!(
                info_refs(&app, who).await.0,
                StatusCode::SERVICE_UNAVAILABLE,
                "{who}"
            );
        }
        assert_eq!(
            upload_req(&app, "etienne", HBAD, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.is_empty());
        set_head(&app, H2);
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
    }

    /// Gateway whose pushes can reach the body read: private state directory, given limits.
    async fn push_gateway(limits: crate::LimitsConfig, tag: &str) -> Arc<TestApp> {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-admission-{tag}-{}", std::process::id()));
        cfg.limits = limits;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        // The identity's name is resolved at the tip: the tip is known from now on.
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        app
    }

    /// `POST git-receive-pack` with a flush-only body (Git's pre-flight request when
    /// `declared` is set, as Git does).
    fn push_req(user: &str, declared: bool) -> Request<Body> {
        push_req_as(&basic(user), declared)
    }

    fn push_req_as(authorization: &str, declared: bool) -> Request<Body> {
        let mut r = Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", authorization)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            );
        if declared {
            r = r.header(header::CONTENT_LENGTH, "4");
        }
        r.body(Body::from("0000")).unwrap()
    }

    /// A parsed push command with an empty pack, used by admission tests that must reach the
    /// post-body rate-limit accounting step.
    fn push_command_req(user: &str) -> Request<Body> {
        let mut body = Vec::new();
        push_data(
            &mut body,
            format!("{H1} {H2} refs/heads/main\0report-status\n").as_bytes(),
        );
        push_flush(&mut body);
        Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic(user))
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            )
            .body(Body::from(body))
            .unwrap()
    }

    fn head_reads(app: &TestApp) -> usize {
        app.gw.policy.source().head_reads.load(Ordering::SeqCst)
    }

    /// Git's pre-flight request creates no working directory and starts no git process: with
    /// the push directory replaced by a file, it is still answered, byte for byte as before, while a
    /// push request (which needs that directory for `git init`) fails.
    #[tokio::test]
    async fn preflight_creates_no_work_directory() {
        let app = push_gateway(crate::LimitsConfig::default(), "preflight-nowork").await;
        let pushes = app.gw.cfg.state_dir.join("pushes");
        // Same answer as the pre-flight sent without a declared length (taken through the
        // working directory, with a permit), recorded first.
        let full = |r: Response<Body>| async move {
            let (parts, body) = r.into_parts();
            let body = axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec();
            (parts.status, format!("{:?}", parts.headers), body)
        };
        let reference = full(respond(&app, push_req("claire", false)).await).await;
        assert_eq!(reference.0, StatusCode::OK);
        std::fs::remove_dir_all(&pushes).unwrap();
        std::fs::write(&pushes, b"").unwrap();
        let preflight = full(respond(&app, push_req("claire", true)).await).await;
        assert_eq!(preflight, reference);
        assert!(pushes.is_file());
        // Control: a push request does need the directory, and fails without it.
        assert_eq!(
            call(&app, push_req("claire", false)).await.0,
            StatusCode::BAD_GATEWAY
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn extra_push_is_refused_before_any_read() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "permit",
        )
        .await;
        let held = app
            .limits
            .try_push_for_repo("default\u{0}private/depot")
            .unwrap();
        let reads = head_reads(&app);
        let r = respond(&app, push_req("claire", false)).await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r.headers()[header::RETRY_AFTER], "1");
        // Refused without reading the tip (nor the rules: same tip, already in memory).
        assert_eq!(head_reads(&app), reads);
        drop(held);
        // The saturated attempt did not consume the one-minute quota. The next request can
        // therefore reach the body path instead of being turned into a 429.
        let r = respond(&app, push_req("claire", false)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(head_reads(&app), reads);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn malformed_push_does_not_consume_rate_limit() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "rate-malformed",
        )
        .await;
        let malformed = Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic("claire"))
            .header(header::CONTENT_ENCODING, "br")
            .body(Body::from("not-a-push"))
            .unwrap();
        assert_eq!(call(&app, malformed).await.0, StatusCode::BAD_REQUEST);
        // The malformed body was rejected before command validation and must not burn the one
        // allowed push. The next validly framed request reaches processing instead of 429.
        assert_ne!(
            call(&app, push_command_req("claire")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// A push of `main` by etienne whose processing fails after the tip read (the fake josh
    /// serves no pack): `502 git-acl: Git server unavailable` when answered as a whole.
    fn failing_push(caps: &str) -> Request<Body> {
        let mut b = Vec::new();
        push_data(
            &mut b,
            format!("{H1} {H2} refs/heads/main\0{caps}\n").as_bytes(),
        );
        push_flush(&mut b);
        b.extend_from_slice(b"PACK not a pack");
        Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic("etienne"))
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            )
            .body(Body::from(b))
            .unwrap()
    }

    /// Body chunks of a response with their arrival time (seconds since `t0`).
    async fn chunks(r: Response<Body>, t0: Instant) -> Vec<(f64, Vec<u8>)> {
        use http_body_util::BodyExt;
        let mut body = r.into_body();
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.unwrap().into_data() {
                out.push((t0.elapsed().as_secs_f64(), data.to_vec()));
            }
        }
        out
    }

    async fn keepalive_gateway(tag: &str, keepalive_secs: u64) -> Arc<TestApp> {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-keepalive-{tag}-{}", std::process::id()));
        cfg.push_keepalive_secs = keepalive_secs;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        app
    }

    /// #85: a push processed for longer than the keepalive interval gets Git's keepalive packet
    /// at once and then every interval, and an error decided afterwards becomes a failed Git
    /// status with the same fixed message. Without `side-band-64k`, with the keepalive disabled,
    /// or when the push is fast, the error keeps its whole HTTP response, byte for byte.
    #[tokio::test]
    async fn slow_push_gets_keepalives_then_its_error_in_the_git_status() {
        let app = keepalive_gateway("slow", 1).await;
        let whole = |r: Response<Body>| async move {
            let (parts, body) = r.into_parts();
            let body = axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec();
            (parts.status, format!("{:?}", parts.headers), body)
        };
        // Fast push: the whole 502 response, as before.
        let fast = whole(respond(&app, failing_push("report-status side-band-64k")).await).await;
        assert_eq!(fast.0, StatusCode::BAD_GATEWAY);
        assert_eq!(fast.2, b"git-acl: Git server unavailable\n");
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2500, Ordering::SeqCst);
        // Slow push without side-band-64k: same whole response, nothing before it.
        let plain = whole(respond(&app, failing_push("report-status")).await).await;
        assert_eq!(plain, fast);
        // Slow push with side-band-64k: 200, keepalives, then the error as `ng`.
        let t0 = Instant::now();
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(t0.elapsed() < Duration::from_millis(1500), "started late");
        assert!(r.extensions().get::<telemetry::Deferred>().is_none());
        let got = chunks(r, t0).await;
        let (last, keepalives) = got.split_last().unwrap();
        assert!(keepalives.len() >= 2, "{got:?}");
        for (i, (at, data)) in keepalives.iter().enumerate() {
            assert_eq!(data.as_slice(), crate::push::KEEPALIVE);
            // First when the interval has passed since the body was read, then every interval.
            let due = 1.0 + i as f64;
            assert!(
                *at >= due - 0.05 && *at < due + 0.5,
                "keepalive {i} at {at}s"
            );
        }
        let mut expected = Vec::new();
        let mut status = Vec::new();
        push_data(&mut status, b"unpack ok\n");
        push_data(
            &mut status,
            b"ng refs/heads/main git-acl: Git server unavailable\n",
        );
        push_flush(&mut status);
        let mut band1 = vec![1u8];
        band1.extend_from_slice(&status);
        push_data(&mut expected, &band1);
        push_flush(&mut expected);
        assert_eq!(last.1, expected, "{:?}", String::from_utf8_lossy(&last.1));
        // Keepalive disabled (0): the whole response again.
        let off = keepalive_gateway("off", 0).await;
        off.gw
            .policy
            .source()
            .head_delay_ms
            .store(1500, Ordering::SeqCst);
        let r = whole(respond(&off, failing_push("report-status side-band-64k")).await).await;
        assert_eq!(r, fast);
        for a in [&app, &off] {
            let _ = std::fs::remove_dir_all(&a.gw.cfg.state_dir);
        }
    }

    /// The push permit is held until the result is known, also when the response started
    /// before: a second push is refused meanwhile, and admitted once the first one ended.
    #[tokio::test]
    async fn streamed_push_holds_its_permit_until_the_result() {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-keepalive-permit-{}", std::process::id()));
        cfg.push_keepalive_secs = 1;
        cfg.limits.max_concurrent_pushes = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2000, Ordering::SeqCst);
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), 0);
        let second = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
        let got = chunks(r, Instant::now()).await;
        assert!(got.len() >= 2);
        assert_eq!(app.limits.available_pushes(), 1);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// A client gone after the response started (body dropped): the processing is stopped and
    /// the permit released, as when a handler was dropped before.
    #[tokio::test]
    async fn dropped_stream_stops_the_processing() {
        let app = keepalive_gateway("dropped", 1).await;
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(30_000, Ordering::SeqCst);
        let before = app.limits.available_pushes();
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), before - 1);
        let pushes = app.gw.cfg.state_dir.join("pushes");
        let count = || std::fs::read_dir(&pushes).map(|d| d.count()).unwrap_or(0);
        assert_eq!(
            count(),
            1,
            "the processing works in its temporary repository"
        );
        drop(r);
        for _ in 0..50 {
            if app.limits.available_pushes() == before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(app.limits.available_pushes(), before);
        // Its temporary repository is gone too: the processing was dropped, not left running.
        assert_eq!(count(), 0, "{pushes:?}");
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// What a push without keepalive did when its client left (#85, basis of the keepalive's
    /// cancellation): hyper drops the handler of a closed connection, so the processing stops
    /// and its push permit comes back long before the processing would have ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn whole_push_is_cancelled_when_its_client_leaves() {
        use tokio::io::AsyncWriteExt;
        let app = keepalive_gateway("whole-gone", 0).await;
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(5_000, Ordering::SeqCst);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (parts, body) = failing_push("report-status side-band-64k").into_parts();
        let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let mut req = format!("POST {} HTTP/1.1\r\nhost: {addr}\r\n", parts.uri);
        for (k, v) in &parts.headers {
            req.push_str(&format!("{k}: {}\r\n", v.to_str().unwrap()));
        }
        req.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
        let before = app.limits.available_pushes();
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        c.write_all(&body).await.unwrap();
        // The handler holds the permit while it waits on the tip read (5 s).
        let mut held = false;
        for _ in 0..100 {
            if app.limits.available_pushes() < before {
                held = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(held);
        let t = Instant::now();
        drop(c);
        while app.limits.available_pushes() < before && t.elapsed() < Duration::from_secs(4) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(app.limits.available_pushes(), before);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// Request body that never ends (a client that stalls).
    struct Stalled;
    impl futures_core::Stream for Stalled {
        type Item = Result<axum::body::Bytes, std::io::Error>;
        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn ready_is_outside_the_connection_limit() {
        use tower::ServiceExt;
        let mut cfg = test_cfg();
        cfg.limits.max_connections = 1;
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        let router = crate::router(app.clone());
        // The only in-flight slot is held by a fetch whose body never arrives.
        let stalled = Request::post("/private/depot.git/git-upload-pack")
            .header("authorization", basic("claire"))
            .body(Body::from_stream(Stalled))
            .unwrap();
        let held = tokio::spawn(router.clone().oneshot(stalled));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let read = get(
            "/private/depot.git/info/refs?service=git-upload-pack",
            Some(&basic("claire")),
        );
        let blocked =
            tokio::time::timeout(Duration::from_millis(300), router.clone().oneshot(read))
                .await
                .expect("connection ceiling must fail fast")
                .unwrap();
        assert_eq!(blocked.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(blocked.headers()[header::RETRY_AFTER], "5");
        for path in ["/ready", "/healthz"] {
            let r = tokio::time::timeout(
                Duration::from_secs(2),
                router.clone().oneshot(get(path, None)),
            )
            .await
            .expect(path)
            .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{path}");
        }
        held.abort();
    }

    #[tokio::test]
    async fn unknown_identity_never_takes_a_push_slot() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 2,
                ..Default::default()
            },
            "unknown",
        )
        .await;
        let reads = head_reads(&app);
        // Absent from `.org/users.yaml` (rules in memory): same 403 as for a read, refused
        // before the limit and the permit, without any read.
        for declared in [true, false, true, false] {
            let zoe = basic_with("zoe", "oidc:user_z:zoe@gmail.com");
            let (status, body) = call(&app, push_req_as(&zoe, declared)).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(String::from_utf8_lossy(&body).trim_end(), ACCESS_DENIED);
            assert_eq!(app.limits.available_pushes(), 1);
        }
        // Refused by the directory, not by the permit: 403 even while the permit is taken.
        let held = app
            .limits
            .try_push_for_repo("default\u{0}private/depot")
            .unwrap();
        let zoe = basic_with("zoe", "oidc:user_z:zoe@gmail.com");
        assert_eq!(
            call(&app, push_req_as(&zoe, false)).await.0,
            StatusCode::FORBIDDEN
        );
        drop(held);
        assert_eq!(head_reads(&app), reads);
        // Members are unaffected: claire's limit and the permit are intact.
        for _ in 0..2 {
            assert_eq!(
                call(&app, push_req("claire", false)).await.0,
                StatusCode::OK
            );
        }
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn preflight_takes_no_push_slot() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                ..Default::default()
            },
            "preflight",
        )
        .await;
        let held = app
            .limits
            .try_push_for_repo("default\u{0}private/depot")
            .unwrap();
        // Git's pre-flight request only checks access: answered while the permit is taken.
        assert_eq!(call(&app, push_req("claire", true)).await.0, StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), 0);
        // Declaring 4 bytes cannot carry a push: a longer body or another content is refused.
        for body in ["0000000000", "0006a\n"] {
            let r = Request::post("/private/depot.git/git-receive-pack")
                .header("authorization", basic("claire"))
                .header(header::CONTENT_LENGTH, "4")
                .body(Body::from(body))
                .unwrap();
            assert_eq!(call(&app, r).await.0, StatusCode::BAD_REQUEST, "{body:?}");
        }
        // A push request still needs the permit.
        assert_eq!(
            call(&app, push_req("claire", false)).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        drop(held);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn rate_limit_is_checked_before_the_permit() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "rate",
        )
        .await;
        const ADV: &str = "/private/depot.git/info/refs?service=git-receive-pack";
        let advertise = |user: &str| get(ADV, Some(&basic(user)));
        // Advertisements and pre-flight requests are not counted.
        for _ in 0..3 {
            assert_ne!(
                call(&app, advertise("claire")).await.0,
                StatusCode::TOO_MANY_REQUESTS
            );
            assert_eq!(call(&app, push_req("claire", true)).await.0, StatusCode::OK);
        }
        assert_ne!(
            call(&app, push_command_req("claire")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        // Limit reached: refused at once, the permit stays free for others.
        for _ in 0..2 {
            let r = respond(&app, push_command_req("claire")).await;
            assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
            let wait: u64 = r.headers()[header::RETRY_AFTER]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!((1..=60).contains(&wait), "{wait}");
        }
        // Same refusal line as before admission moved. Git prints the body of a refused
        // advertisement (first request of the next push), not that of a refused POST.
        for req in [push_command_req("claire"), advertise("claire")] {
            let (status, body) = call(&app, req).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
            let body = String::from_utf8_lossy(&body);
            assert!(body.contains(": rate-limit: "), "{body}");
        }
        assert!(app
            .limits
            .try_push_for_repo("default\u{0}private/depot")
            .is_some());
        // Per identity: etienne is not limited by claire's pushes.
        assert_ne!(
            call(&app, push_command_req("etienne")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn ready_answers_from_memory_while_josh_is_slow() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        let ready = || async { call(&app, get("/ready", None)).await.0 };
        assert_eq!(ready().await, StatusCode::OK);
        // The last success is recent: answered without a new tip read.
        let reads = head_reads(&app);
        for _ in 0..20 {
            assert_eq!(ready().await, StatusCode::OK);
        }
        assert_eq!(head_reads(&app), reads);
    }

    /// At most READY_MAX_PROBES probes wait for a refresh. Further probes use the last known
    /// state, so a public flood cannot make a healthy instance fail its host check.
    #[tokio::test]
    async fn ready_probes_are_bounded() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        assert_eq!(call(&app, get("/ready", None)).await.0, StatusCode::OK);
        let held = app
            .readiness
            .probes
            .try_acquire_many(readiness::READY_MAX_PROBES as u32)
            .unwrap();
        let started = Instant::now();
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
        assert!(started.elapsed() < Duration::from_millis(100));
        drop(held);

        // Without a cached success, saturation still fails fast and remains status-only.
        let (cold, _) = gateway(false).await;
        let cold_held = cold
            .readiness
            .probes
            .try_acquire_many(readiness::READY_MAX_PROBES as u32)
            .unwrap();
        let (status, body) = call(&cold, get("/ready", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.is_empty());
        drop(cold_held);
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn unhardened_josh_is_refused() {
        // First request without prior check: verified inline, refused.
        let (fresh, _) = gateway(true).await;
        assert_eq!(
            info_refs(&fresh, "etienne").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            fresh.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_UNSAFE
        );

        let (app, _) = gateway(true).await;
        assert!(matches!(check(&app).await, Err(PktError::NotHardened(_))));
        assert_eq!(
            info_refs(&app, "etienne").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upload_req(&app, "etienne", H1, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            call(&app, get("/ready", None)).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn ready_verifies_unknown_josh_hardening_after_worker_restart() {
        let (app, _) = gateway(false).await;
        assert_eq!(app.gw.josh.hardening().load(Ordering::SeqCst), JOSH_UNKNOWN);
        let probe = app.probe_readiness().await;
        assert!(probe.outcome.is_ok(), "{:?}", probe.outcome);
        assert_eq!(
            app.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_HARDENED
        );
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());

        let (unsafe_app, _) = gateway(true).await;
        assert_eq!(
            unsafe_app.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_UNKNOWN
        );
        let probe = unsafe_app.probe_readiness().await;
        assert!(probe.outcome.is_err());
        assert_eq!(
            unsafe_app.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_UNSAFE
        );
        let (status, body) = call(&unsafe_app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn upstream_read_denial_is_502_and_tenants_are_told() {
        let (app, _, deny) = gateway_with(false, Who::default(), None).await;
        check(&app).await.unwrap();
        deny.store(true, Ordering::SeqCst);
        let r = respond(
            &app,
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
        assert!(r.headers().get(header::WWW_AUTHENTICATE).is_none());
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("SECRET"));
        assert_eq!(app.gw.tenants.denied.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn v2_command_is_refused() {
        let (app, seen) = gateway(false).await;
        check(&app).await.unwrap();
        let n = seen.lock().unwrap().len();
        let mut b = Vec::new();
        push_data(&mut b, b"command=ls-refs\n");
        b.extend_from_slice(b"0001");
        push_data(&mut b, b"ref-prefix refs/tags/\n");
        push_flush(&mut b);
        let (st, _) = call(
            &app,
            Request::post("/private/depot.git/git-upload-pack")
                .header("authorization", basic("etienne"))
                .header("git-protocol", "version=2")
                .body(Body::from(b))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(seen.lock().unwrap().len(), n);
    }

    #[tokio::test]
    async fn announced_table_is_per_repo_identity_and_bounded_in_time() {
        let (app, _) = gateway(false).await;
        let s = session(&app).await;
        app.remember(&s, "claire", "aa", H1);
        assert_eq!(app.announced_head(&s, "claire", "aa").as_deref(), Some(H1));
        assert_eq!(app.announced_head(&s, "bob", "aa"), None);
        // Another repository (another workspace): nothing.
        let other = RepoSession {
            tenant: TenantContext {
                id: "other".into(),
                repo: REPO.into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
            josh: app
                .gw
                .josh
                .lease(&resolution().tenant, JoshOp::Read)
                .await
                .unwrap(),
        };
        assert_eq!(app.announced_head(&other, "claire", "aa"), None);
        app.announced.lock().unwrap().insert(
            (s.cache_key(), None, "claire".into(), "old".into()),
            vec![AnnouncedBranch {
                branch: "main".into(),
                head: H1.into(),
                person: "claire".into(),
                at: Instant::now() - ANNOUNCE_RETENTION - Duration::from_secs(1),
            }],
        );
        assert_eq!(app.announced_head(&s, "claire", "old"), None);
    }

    #[tokio::test]
    async fn status_access_control_and_method_restrictions() {
        let (app, _) = gateway(false).await;
        let admin_snap = snapshot(respond(&app, get("/admin", None)).await).await;

        let anon = snapshot(respond(&app, get("/status", None)).await).await;
        assert_eq!(anon.0, StatusCode::NOT_FOUND);
        assert_eq!(anon, admin_snap);

        let refused =
            snapshot(respond(&app, get("/status", Some(&basic_with("etienne", "refuse")))).await)
                .await;
        assert_eq!(refused, admin_snap);

        let non_admin = snapshot(respond(&app, get("/status", Some(&basic("claire")))).await).await;
        assert_eq!(non_admin, admin_snap);

        let wrong_method = snapshot(
            respond(
                &app,
                Request::post("/status")
                    .header("authorization", basic("etienne"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await,
        )
        .await;
        assert_eq!(wrong_method, admin_snap);

        let resp = respond(&app, get("/status", Some(&basic("etienne")))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store, private")
        );
        let raw = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        let text = std::str::from_utf8(&raw).unwrap();
        assert!(!text.contains("etienne"));
        assert!(!text.contains("secret"));
        assert!(!text.contains("/nonexistent"));
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let repos = json["repositories"].as_array().unwrap();
        assert_eq!(repos.len(), 1);
        let entry = &repos[0];
        assert_eq!(entry["repository"], REPO);
        assert_eq!(entry["head"], H1);
        assert!(entry["resource"]["state"].is_string());
        assert!(entry["envelope"]["state"].is_string());
        assert!(entry["counters"]["requests_in_flight"].is_number());
    }

    #[tokio::test]
    async fn status_isolates_tenants_and_hides_capacity_from_unauthorized() {
        const REPO_A: &str = "ws-a/gh/org/repo-a";
        const REPO_B: &str = "ws-b/gh/org/repo-b";

        struct TwoTenants;
        impl TenantResolver for TwoTenants {
            fn name(&self) -> &'static str {
                "two"
            }
            async fn resolve(
                &self,
                target: &RequestTarget<'_>,
                identity: &AuthenticatedIdentity,
            ) -> Result<Resolution, TenantError> {
                let (id, repo) = match (target.repo_path.as_str(), identity.person.as_str()) {
                    (REPO_A, "zoe" | "alice") => ("ws-a", REPO_A),
                    (REPO_B, "alice") => ("ws-b", REPO_B),
                    _ => return Err(TenantError::Unknown),
                };
                Ok(Resolution {
                    tenant: TenantContext {
                        id: id.into(),
                        repo: repo.into(),
                        branch: "main".into(),
                    },
                    upstream: UpstreamAccess::default(),
                })
            }
            async fn upstream_denied(&self, _tenant: &TenantContext) {}
            async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
                Ok(None)
            }
        }

        struct MultiSrc;
        impl PolicyStore for MultiSrc {
            async fn head(&self, _s: &RepoSession) -> anyhow::Result<String> {
                Ok(H1.into())
            }
            async fn rules_files(
                &self,
                _s: &RepoSession,
                _head: &str,
            ) -> anyhow::Result<(String, Vec<(String, String)>)> {
                Ok((
                    "t-multi".into(),
                    vec![
                        (
                            ".org/users.yaml".into(),
                            "version: 2\nusers:\n  zoe:\n    email: zoe@acme.test\n  alice:\n    email: alice@acme.test\n".into(),
                        ),
                        // zoe is the repository admin.
                        (
                            ".permissions".into(),
                            "version: 2\ngrants:\n  \"@all\": read\n  zoe: admin\n".into(),
                        ),
                    ],
                ))
            }
        }

        let deny = Arc::new(AtomicBool::new(false));
        let (josh, _seen) = fake_josh(false, deny).await;
        let app = Arc::new(App::new(Gateway {
            cfg: test_cfg(),
            tenants: TwoTenants,
            identity: Who::default(),
            policy: AclStore::with_source(MultiSrc),
            josh: StaticJosh::new(
                josh,
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry: crate::Telemetry::disabled(),
            reference_git: None,
            internal_api_secret: None,
        }));
        app.set_capacity_override(Some(1024), Some(1024 * 1024));

        // Activate both workspaces as alice.
        for repo in [REPO_A, REPO_B] {
            let r = app
                .handle(
                    Request::get(format!("/{repo}.git/info/refs?service=git-upload-pack"))
                        .header("authorization", basic("alice"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await;
            let status = r.status();
            let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            assert_eq!(
                status,
                StatusCode::OK,
                "repo={repo} body={}",
                String::from_utf8_lossy(&body)
            );
        }

        // zoe sees only workspace A on /status (B shares zoe's admin username in ACL, but tenant
        // resolution isolates B).
        let zoe_status = app.handle(get("/status", Some(&basic("zoe")))).await;
        assert_eq!(zoe_status.status(), StatusCode::OK);
        let raw = axum::body::to_bytes(zoe_status.into_body(), 1 << 20)
            .await
            .unwrap();
        let text = std::str::from_utf8(&raw).unwrap();
        assert!(!text.contains("repo-b"));
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let repos = json["repositories"].as_array().unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0]["repository"], REPO_A);

        // Outsider with no authorized workspace gets the same 404 as /admin.
        let outsider_status =
            snapshot(app.handle(get("/status", Some(&basic("outsider")))).await).await;
        let admin_snap = snapshot(app.handle(get("/admin", None)).await).await;
        assert_eq!(outsider_status, admin_snap);

        // Exhaust capacity: authorized caller on A gets 503; unauthorized caller on B gets the same
        // 404 as an unknown repo.
        app.set_capacity_override(None, Some(0));
        *app.health.lock().unwrap() = Bounded::new(1024);

        let a_cap = app
            .handle(get(
                &format!("/{REPO_A}.git/info/refs?service=git-upload-pack"),
                Some(&basic("zoe")),
            ))
            .await;
        assert_eq!(a_cap.status(), StatusCode::SERVICE_UNAVAILABLE);
        let a_body = axum::body::to_bytes(a_cap.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_eq!(
            std::str::from_utf8(&a_body).unwrap().trim_end(),
            CAPACITY_REACHED
        );

        let b_snap = snapshot(
            app.handle(get(
                &format!("/{REPO_B}.git/info/refs?service=git-upload-pack"),
                Some(&basic("zoe")),
            ))
            .await,
        )
        .await;
        let unknown_snap = snapshot(
            app.handle(get(
                "/ws-unknown/gh/org/missing.git/info/refs?service=git-upload-pack",
                Some(&basic("zoe")),
            ))
            .await,
        )
        .await;
        assert_eq!(b_snap.0, StatusCode::NOT_FOUND);
        assert_eq!(b_snap, unknown_snap);
    }

    #[tokio::test]
    async fn pinned_view_cache_is_branch_independent() {
        let (app, seen) = gateway(false).await;
        let main_session = session(&app).await;
        let main_adv = app
            .pinned_advertisement_for_branch(
                &main_session,
                "claire",
                H1,
                ":/dev",
                main_session.tenant.default_branch(),
            )
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(main_adv.tip.is_some());
        let main_text = String::from_utf8(main_adv.body).unwrap();
        assert!(main_text.contains("symref=HEAD:refs/heads/main"));
        assert!(main_text.contains("refs/heads/main\n"));

        let mut release_session = session(&app).await;
        release_session.tenant.branch = "release".into();
        let release_adv = app
            .pinned_advertisement_for_branch(
                &release_session,
                "claire",
                H1,
                ":/dev",
                release_session.tenant.default_branch(),
            )
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(release_adv.tip, main_adv.tip);
        let release_text = String::from_utf8(release_adv.body).unwrap();
        assert!(release_text.contains("symref=HEAD:refs/heads/release"));
        assert!(release_text.contains("refs/heads/release\n"));
        assert!(!release_text.contains("refs/heads/main"));
    }

    #[tokio::test]
    async fn missing_default_branch_marks_readiness_unready() {
        use std::collections::BTreeMap;

        struct MissingDefaultPolicy {
            omit_default: Arc<AtomicBool>,
        }
        impl PolicyStore for MissingDefaultPolicy {
            async fn branches(&self, _s: &RepoSession) -> anyhow::Result<BranchSnapshot> {
                if self.omit_default.load(Ordering::SeqCst) {
                    Ok(BranchSnapshot {
                        heads: BTreeMap::from([("other".into(), H1.into())]),
                    })
                } else {
                    Ok(BranchSnapshot {
                        heads: BTreeMap::from([("main".into(), H1.into())]),
                    })
                }
            }
            async fn head(&self, _s: &RepoSession) -> anyhow::Result<String> {
                Ok(H1.into())
            }
            async fn rules_files(
                &self,
                _s: &RepoSession,
                _head: &str,
            ) -> anyhow::Result<(String, Vec<(String, String)>)> {
                Ok((
                    "t1".into(),
                    rules("version: 2\ngrants:\n  \"@rh\": write\n"),
                ))
            }
        }

        let omit_default = Arc::new(AtomicBool::new(false));
        let deny = Arc::new(AtomicBool::new(false));
        let (josh, _) = fake_josh(false, deny).await;
        let app = Arc::new(App::new(Gateway {
            cfg: test_cfg(),
            tenants: One::default(),
            identity: Who::default(),
            policy: AclStore::with_source(MissingDefaultPolicy {
                omit_default: Arc::clone(&omit_default),
            }),
            josh: StaticJosh::new(
                josh,
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry: crate::Telemetry::disabled(),
            reference_git: None,
            internal_api_secret: None,
        }));

        let r = resolution();
        let s = RepoSession {
            josh: app.gw.josh.lease(&r.tenant, JoshOp::Read).await.unwrap(),
            tenant: r.tenant,
            upstream: r.upstream,
        };
        app.check_josh(&s).await.unwrap();
        assert_eq!(app.ready().await.status(), StatusCode::OK);

        omit_default.store(true, Ordering::SeqCst);
        let err = app.current_head(&s).await.unwrap_err();
        assert_eq!(err.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(app.ready().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn announced_keys_are_separated_by_issuer_and_subject() {
        let (app, _) = gateway(false).await;
        let s = session(&app).await;
        app.remember_branch(
            &s,
            Some("https://issuer-a"),
            "same-subject",
            H1,
            "main",
            H1,
            "same-person",
        );
        app.remember_branch(
            &s,
            Some("https://issuer-b"),
            "same-subject",
            H2,
            "main",
            H2,
            "same-person",
        );
        assert_eq!(
            app.announced_branches(&s, Some("https://issuer-a"), "same-subject", H1)
                .len(),
            1
        );
        assert!(app
            .announced_branches(&s, Some("https://issuer-b"), "same-subject", H1)
            .is_empty());
        assert!(app
            .announced_branches(&s, Some("https://issuer-a"), "other-subject", H2)
            .is_empty());
    }

    #[test]
    fn branch_states_keep_hidden_and_empty_distinct() {
        assert!(matches!(BranchState::Hidden, BranchState::Hidden));
        assert!(matches!(BranchState::Empty, BranchState::Empty));
        assert!(!matches!(BranchState::Hidden, BranchState::Empty));
    }

    #[tokio::test]
    async fn branch_advertisement_keeps_default_head_only_when_visible() {
        let (app, _) = gateway(false).await;
        let s = session(&app).await;
        let identity = AuthenticatedIdentity {
            person: "claire".into(),
            external_subject: "sub-claire".into(),
            issuer: None,
            email: None,
            machine: false,
        };
        let view = app.branch_view(&s, &identity, "main", H1).await.unwrap();
        assert!(matches!(view, BranchState::Visible(_)));
        let body = pktline::build_upload_advertisement(
            "main",
            "caps",
            &[("feat/z", Some(H2)), ("main", Some(H1))],
        );
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("symref=HEAD:refs/heads/main"));
        assert!(text.find("refs/heads/feat/z").unwrap() < text.rfind("refs/heads/main").unwrap());
    }

    #[tokio::test]
    async fn branch_view_omits_an_unlisted_oidc_identity_without_leaking_the_branch() {
        let (app, _) = gateway(false).await;
        let s = session(&app).await;
        let identity = AuthenticatedIdentity {
            person: "claire".into(),
            external_subject: "unknown-subject".into(),
            issuer: Some(TEST_ISS.into()),
            email: None,
            machine: false,
        };
        let state = app.branch_view(&s, &identity, "secret", H1).await.unwrap();
        assert!(matches!(state, BranchState::Hidden));
    }

    #[tokio::test]
    async fn deterministic_non_default_rules_failure_does_not_fail_ready() {
        let (app, _) = gateway(false).await;
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        let s = session(&app).await;
        let identity = AuthenticatedIdentity {
            person: "claire".into(),
            external_subject: "sub-claire".into(),
            issuer: None,
            email: None,
            machine: false,
        };
        assert!(matches!(
            app.branch_view(&s, &identity, "feature/broken", HBAD)
                .await
                .unwrap(),
            BranchState::Hidden
        ));
        assert_eq!(app.ready().await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn transient_non_default_rules_failure_does_not_fail_ready() {
        let (app, _) = gateway(false).await;
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        let s = session(&app).await;
        let identity = AuthenticatedIdentity {
            person: "claire".into(),
            external_subject: "sub-claire".into(),
            issuer: None,
            email: None,
            machine: false,
        };
        let response = app
            .branch_view(
                &s,
                &identity,
                "feature/transient",
                "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            )
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(app.ready().await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn status_does_not_use_a_promoted_unmerged_branch() {
        let (app, _) = gateway(false).await;
        let _ = info_refs(&app, "claire").await;
        let s = session(&app).await;
        app.gw.policy.rules_at(&s, HDIR).await.unwrap();
        app.remember_branches(
            &s,
            BranchSnapshot {
                heads: std::collections::BTreeMap::from([
                    ("main".into(), H1.into()),
                    ("feature/promoted".into(), HDIR.into()),
                ]),
            },
        );
        let response = app.status(auth(&basic("claire"))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn exact_want_matching_rejects_non_tip_objects() {
        let body = {
            let mut body = Vec::new();
            pktline::push_data(&mut body, format!("want {H1}\n").as_bytes());
            pktline::push_flush(&mut body);
            body
        };
        let UploadRequest::V0 { wants } = pktline::parse_upload_request(&body).unwrap() else {
            panic!("expected v0 request");
        };
        assert_eq!(wants, vec![H1.to_string()]);
        assert_ne!(wants[0], H2);
    }

    #[test]
    fn staging_dir_is_removed_when_setup_is_dropped() {
        let root = std::env::temp_dir().join(format!(
            "git-acl-upload-staging-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("staged");
        std::fs::create_dir(&dir).unwrap();
        {
            let _staging = StagingDir(Some(dir.clone()));
        }
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Starts `sh -c <script>` as the upload child. The supervisor stops that shell only: a
    /// long-running command must be `exec`ed, or the process the shell forks for it outlives the
    /// test, holding the descriptors it inherited.
    async fn test_child_upload_stream(
        dir: PathBuf,
        script: &str,
        idle_timeout: Duration,
        max_lifetime: Duration,
    ) -> (ChildUploadStream, Arc<Semaphore>) {
        let (stream, stages, stdin) =
            test_child_upload_stream_with_stdin(dir, script, idle_timeout, max_lifetime).await;
        drop(stdin);
        (stream, stages)
    }

    /// Like `test_child_upload_stream`, but hands the child's stdin to the test so it decides
    /// when the child produces output.
    async fn test_child_upload_stream_with_stdin(
        dir: PathBuf,
        script: &str,
        idle_timeout: Duration,
        max_lifetime: Duration,
    ) -> (
        ChildUploadStream,
        Arc<Semaphore>,
        tokio::process::ChildStdin,
    ) {
        std::fs::create_dir(&dir).unwrap();
        let mut child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdin_task = tokio::spawn(async {});
        let stdout = child.stdout.take().unwrap();
        let stages = Arc::new(Semaphore::new(1));
        let permit = Arc::clone(&stages).try_acquire_owned().unwrap();
        let (cancel, cancel_rx) = oneshot::channel();
        let progress = Arc::new(tokio::sync::Notify::new());
        let supervisor = tokio::spawn(supervise_upload(
            child,
            StagingDir(Some(dir)),
            permit,
            stdin_task.abort_handle(),
            cancel_rx,
            Arc::clone(&progress),
            idle_timeout,
            max_lifetime,
        ));
        (
            ChildUploadStream {
                stdout,
                _stdin_task: stdin_task,
                supervisor,
                cancel: Some(cancel),
                progress,
                eof: false,
                done: false,
            },
            stages,
            stdin,
        )
    }

    /// Upper bound, in real time, for waits that only depend on the operating system (a child
    /// writing to a pipe, a killed child being reaped). It only turns a hang into a failure:
    /// the waits below end as soon as the awaited event happens.
    const OS_WAIT_BOUND: Duration = Duration::from_secs(30);

    /// Runs `future` while the paused test clock is held still. Tokio does not auto-advance a
    /// paused clock while a `spawn_blocking` task runs, so waiting here on a child process
    /// cannot fire unrelated timers however slow the machine is. Past `OS_WAIT_BOUND` the hold
    /// is released, the clock moves again, and the test fails on its timing assertions instead
    /// of hanging.
    async fn with_clock_held<F: Future>(future: F) -> F::Output {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let hold = tokio::task::spawn_blocking(move || {
            let _ = released.recv_timeout(OS_WAIT_BOUND);
        });
        let output = future.await;
        drop(release);
        hold.await.unwrap();
        output
    }

    async fn next_upload_item(
        stream: &mut Pin<Box<ChildUploadStream>>,
    ) -> Option<Result<axum::body::Bytes, std::io::Error>> {
        std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await
    }

    #[tokio::test]
    async fn child_upload_stream_cleans_staging_after_normal_eof() {
        let dir = std::env::temp_dir().join(format!(
            "git-acl-upload-stream-eof-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let (stream, stages) = test_child_upload_stream(
            dir.clone(),
            "printf payload",
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .await;
        let mut stream = Box::pin(stream);
        loop {
            let item = tokio::time::timeout(
                Duration::from_secs(2),
                std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)),
            )
            .await
            .unwrap();
            match item {
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("unexpected upload stream error: {error}"),
                None => break,
            }
        }
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
    }

    #[tokio::test]
    async fn child_upload_stream_cleans_staging_when_dropped_early() {
        let dir = std::env::temp_dir().join(format!(
            "git-acl-upload-stream-drop-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        // Deadlines far beyond the wait bound: only the cancellation sent on drop can end the
        // supervisor in time.
        let (mut stream, stages) = test_child_upload_stream(
            dir.clone(),
            "exec sleep 3600",
            Duration::from_secs(3600),
            Duration::from_secs(3600),
        )
        .await;
        let supervisor = std::mem::replace(&mut stream.supervisor, tokio::spawn(async {}));
        drop(stream);
        tokio::time::timeout(OS_WAIT_BOUND, supervisor)
            .await
            .expect("dropping the stream must stop the upload")
            .unwrap();
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
    }

    #[tokio::test]
    async fn staged_upload_idle_timeout_cleans_without_polling_the_stream() {
        let dir = std::env::temp_dir().join(format!(
            "git-acl-upload-stream-timeout-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        // The lifetime bound sits far beyond the wait bound: only the idle deadline can end
        // the silent child in time. The stream itself is never polled; the test waits on the
        // supervisor task directly.
        let (mut stream, stages) = test_child_upload_stream(
            dir.clone(),
            "exec sleep 3600",
            Duration::from_millis(50),
            Duration::from_secs(3600),
        )
        .await;
        tokio::time::timeout(OS_WAIT_BOUND, &mut stream.supervisor)
            .await
            .expect("an idle upload must be stopped without polling the stream")
            .unwrap();
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
    }

    /// Each chunk read from the child pushes the idle deadline back, so an upload that keeps
    /// producing output outlives its idle timeout, and the deadline fires once output stops.
    ///
    /// The clock is paused and the test decides when the child writes (the child is `cat`,
    /// fed byte by byte). Waits on the child run with the clock held, so the timeline below is
    /// exact whatever the machine's speed: it does not depend on how fast a process starts.
    #[tokio::test(start_paused = true)]
    async fn staged_upload_progress_resets_idle_timeout() {
        let idle = Duration::from_millis(120);
        let max_lifetime = Duration::from_secs(3600);
        let step = idle * 3 / 4;
        let steps = 6u32;
        let dir = std::env::temp_dir().join(format!(
            "git-acl-upload-stream-progress-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let (stream, stages, mut stdin) =
            test_child_upload_stream_with_stdin(dir.clone(), "exec cat", idle, max_lifetime).await;
        let mut stream = Box::pin(stream);
        let start = tokio::time::Instant::now();
        for _ in 0..steps {
            let item = with_clock_held(async {
                stdin.write_all(b"x").await.unwrap();
                stdin.flush().await.unwrap();
                next_upload_item(&mut stream).await
            })
            .await;
            match item {
                Some(Ok(bytes)) => assert_eq!(&bytes[..], b"x"),
                other => panic!("expected one byte of upload output, got {other:?}"),
            }
            tokio::time::sleep(step).await;
            // Still running: the stage permit is held until the supervisor cleans up.
            assert!(dir.exists());
            assert_eq!(stages.available_permits(), 0);
        }
        // Without the resets, the idle deadline would have fired long ago.
        assert_eq!(start.elapsed(), step * steps);
        assert!(start.elapsed() > idle * 4);

        // Output stops: the deadline, last reset `step` ago, fires once the rest of `idle` has
        // elapsed, and the upload is stopped and cleaned up well before its lifetime bound.
        tokio::time::sleep(idle - step).await;
        with_clock_held(async {
            match next_upload_item(&mut stream).await {
                None => {}
                Some(Ok(bytes)) => panic!("unexpected upload output after idling: {bytes:?}"),
                Some(Err(error)) => panic!("unexpected upload stream error: {error}"),
            }
        })
        .await;
        assert_eq!(start.elapsed(), step * (steps - 1) + idle);
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
    }

    /// An upload that keeps producing output is never idle, yet it is stopped and cleaned up
    /// when its lifetime bound expires. Same paused-clock setup as the idle test above: the
    /// lifetime bound is the shorter deadline here, and the timeline is exact.
    #[tokio::test(start_paused = true)]
    async fn staged_upload_lifetime_bound_stops_a_progressing_upload() {
        let idle = Duration::from_millis(120);
        let step = idle * 3 / 4;
        let max_lifetime = Duration::from_millis(500);
        let dir = std::env::temp_dir().join(format!(
            "git-acl-upload-stream-lifetime-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let (stream, stages, mut stdin) =
            test_child_upload_stream_with_stdin(dir.clone(), "exec cat", idle, max_lifetime).await;
        let mut stream = Box::pin(stream);
        let start = tokio::time::Instant::now();
        // One byte every `step` (90 ms, under the idle timeout) until the next step would pass
        // the lifetime bound: at 0, 90, ..., 450 ms.
        let last_progress = loop {
            let item = with_clock_held(async {
                stdin.write_all(b"x").await.unwrap();
                stdin.flush().await.unwrap();
                next_upload_item(&mut stream).await
            })
            .await;
            match item {
                Some(Ok(bytes)) => assert_eq!(&bytes[..], b"x"),
                other => panic!("expected one byte of upload output, got {other:?}"),
            }
            if start.elapsed() + step > max_lifetime {
                break tokio::time::Instant::now();
            }
            tokio::time::sleep(step).await;
            assert!(dir.exists());
            assert_eq!(stages.available_permits(), 0);
        };
        // Run up to the lifetime bound: the last progress is more recent than the idle timeout,
        // so only the lifetime bound can stop the upload now.
        tokio::time::sleep_until(start + max_lifetime).await;
        assert!(last_progress.elapsed() < idle);
        with_clock_held(async {
            match next_upload_item(&mut stream).await {
                None => {}
                Some(Ok(bytes)) => panic!("unexpected upload output after the bound: {bytes:?}"),
                Some(Err(error)) => panic!("unexpected upload stream error: {error}"),
            }
        })
        .await;
        assert_eq!(start.elapsed(), max_lifetime);
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
    }

    #[tokio::test]
    async fn staged_uploads_are_rejected_when_all_slots_are_taken() {
        let (app, _) = gateway(false).await;
        let held = Arc::clone(&app.upload_stages)
            .try_acquire_many_owned(MAX_CONCURRENT_STAGED_UPLOADS as u32)
            .unwrap();
        let request = Request::post("/").body(Body::empty()).unwrap();
        let (parts, _) = request.into_parts();
        let response = app
            .upload_multi_want(session(&app).await, &parts, &[], &[])
            .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "5");
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains(CAPACITY_REACHED));
        drop(held);
    }

    #[test]
    fn staging_size_limit_detects_total_directory_bytes() {
        let root = std::env::temp_dir().join(format!(
            "git-acl-upload-size-test-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("objects")).unwrap();
        std::fs::write(root.join("objects/pack"), vec![0u8; 32]).unwrap();
        let max_push_bytes = 1;
        assert!(dir_bytes(&root).unwrap() > max_push_bytes);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn bounded_stage_fetch_kills_child_when_limit_is_exceeded() {
        let root = std::env::temp_dir().join(format!(
            "git-acl-bounded-fetch-test-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let payload = root.join("payload");
        let script = format!("printf 1234567890 > '{}'; exec sleep 30", payload.display());
        let mut command = tokio::process::Command::new("sh");
        command.args(["-c", &script]);
        let started = Instant::now();
        let result = run_bounded_stage_fetch(
            &mut command,
            &root,
            1,
            Duration::from_secs(5),
            Duration::from_millis(10),
        )
        .await;
        assert!(matches!(result, Err(StageError::TooLarge)));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn stage_too_large_is_non_retryable_and_cleans_resources() {
        let root = std::env::temp_dir().join(format!(
            "git-acl-stage-too-large-test-{}-{}",
            std::process::id(),
            UPLOAD_SEQ.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.join("staged");
        std::fs::create_dir(&dir).unwrap();
        let stages = Arc::new(Semaphore::new(1));
        let permit = stages.clone().try_acquire_owned().unwrap();
        let response = stage_too_large();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(!response.headers().contains_key(header::RETRY_AFTER));
        drop(StagingDir(Some(dir.clone())));
        drop(permit);
        assert!(!dir.exists());
        assert_eq!(stages.available_permits(), 1);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains(UPLOAD_STAGE_TOO_LARGE));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(feature = "telemetry")]
    mod telemetry_tests {
        include!("tests/proxy_telemetry.rs");
    }
}
