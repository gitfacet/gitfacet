//! Local bare reference repositories used by the gateway.
//!
//! The repository is deliberately a small, private implementation detail. It contains only the
//! upstream branch and is never exposed as a client-facing Git endpoint. Credentials are supplied
//! to Git through its environment and are never included in command arguments or logs.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};
use std::{future::Future, pin::Pin, process::ExitStatus};

use anyhow::{bail, Context, Result};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode as HttpStatusCode};
use axum::response::Response;
use axum::Router;
use base64::Engine;
use futures_util::StreamExt;
use gitacl_core::{
    gitcmd, private_dir, valid_branch, valid_tenant_id, Bounded, Secret, TenantContext,
    UpstreamDenied,
};
use reqwest::{Client, StatusCode};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::process::{Child, ChildStdout};
use tokio::sync::{Mutex, Notify};
use tokio_util::io::ReaderStream;

pub const DEFAULT_HEAD_CHECK_SECS: u64 = 3;
pub const DEFAULT_READY_CHECK_SECS: u64 = 10;
pub const DEFAULT_RULES_FAIL_SECS: u64 = 15;
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub const PATH_CACHE_ENTRIES: usize = 64;
const MAX_CACHED_PATHS_BYTES: usize = 32 * 1024 * 1024;
const PERMISSION_FILE_CACHE_ENTRIES: usize = 256;
const BRANCH_RESPONSE_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_MAX_BRANCHES: usize = 200;
pub const DEFAULT_REFERENCE_PORT: u16 = 18_001;
const REFERENCE_REGISTRY_ENTRIES: usize = 1024;
pub const MAX_UPLOAD_BODY: usize = 32 * 1024 * 1024;

#[derive(Debug)]
struct SnapshotValidationError(String);

impl std::fmt::Display for SnapshotValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SnapshotValidationError {}

pub use gitacl_core::BranchSnapshot;

/// Resolve the root holding per-tenant bare repositories.
pub fn reference_root(get: impl Fn(&str) -> Option<String>, state_dir: &Path) -> PathBuf {
    get("GITACL_REFERENCE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir.join("reference"))
}

/// Resolve and validate the upstream base URL. The repository path is appended by the caller.
pub fn upstream_base(get: impl Fn(&str) -> Option<String>) -> Result<String> {
    let base = get("GITACL_UPSTREAM_URL")
        .or_else(|| get("JOSH_REMOTE"))
        .unwrap_or_else(|| "https://github.com".to_string());
    let base = base.trim().trim_end_matches('/').to_string();
    if !(base.starts_with("http://") || base.starts_with("https://"))
        || base.contains('\n')
        || base.contains('\r')
        || base.contains('\0')
    {
        bail!("invalid upstream URL")
    }
    Ok(base)
}

pub fn upstream_repo_url(
    get: impl Fn(&str) -> Option<String>,
    tenant: &TenantContext,
) -> Result<String> {
    let base = upstream_base(get)?;
    if tenant.repo.is_empty() || tenant.repo.split('/').any(|p| !valid_repo_segment(p)) {
        bail!("invalid repository identifier")
    }
    Ok(format!("{base}/{}.git", tenant.repo))
}

/// Validated timeouts for the reference repository subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceConfig {
    pub head_check: Duration,
    pub ready_check: Duration,
    pub rules_fail: Duration,
    /// Loopback Git service port. `0` asks the kernel for an ephemeral test port.
    pub git_port: u16,
    pub max_branches: usize,
    pub max_branch_response_bytes: usize,
}

impl Default for ReferenceConfig {
    fn default() -> Self {
        Self {
            head_check: Duration::from_secs(DEFAULT_HEAD_CHECK_SECS),
            ready_check: Duration::from_secs(DEFAULT_READY_CHECK_SECS),
            rules_fail: Duration::from_secs(DEFAULT_RULES_FAIL_SECS),
            git_port: DEFAULT_REFERENCE_PORT,
            max_branches: DEFAULT_MAX_BRANCHES,
            max_branch_response_bytes: BRANCH_RESPONSE_MAX_BYTES,
        }
    }
}

impl ReferenceConfig {
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        fn seconds(
            get: &impl Fn(&str) -> Option<String>,
            name: &str,
            default: u64,
        ) -> Result<Duration> {
            match get(name).filter(|v| !v.is_empty()) {
                None => Ok(Duration::from_secs(default)),
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .map(Duration::from_secs)
                    .with_context(|| format!("invalid {name}: positive seconds expected")),
            }
        }
        Ok(Self {
            head_check: seconds(&get, "GITACL_HEAD_CHECK_SECS", DEFAULT_HEAD_CHECK_SECS)?,
            ready_check: seconds(&get, "GITACL_READY_CHECK_SECS", DEFAULT_READY_CHECK_SECS)?,
            rules_fail: seconds(&get, "GITACL_RULES_FAIL_SECS", DEFAULT_RULES_FAIL_SECS)?,
            git_port: match get("GITACL_REFERENCE_PORT").filter(|v| !v.is_empty()) {
                None => DEFAULT_REFERENCE_PORT,
                Some(v) => v.trim().parse::<u16>().with_context(|| {
                    format!("invalid GITACL_REFERENCE_PORT: {v:?} (0 to 65535 expected)")
                })?,
            },
            max_branches: match get("GITACL_MAX_BRANCHES").filter(|v| !v.is_empty()) {
                None => DEFAULT_MAX_BRANCHES,
                Some(v) => v
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .with_context(|| "invalid GITACL_MAX_BRANCHES: positive integer expected")?,
            },
            max_branch_response_bytes: match get("GITACL_MAX_BRANCH_RESPONSE_BYTES")
                .filter(|v| !v.is_empty())
            {
                None => BRANCH_RESPONSE_MAX_BYTES,
                Some(v) => v
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .with_context(|| {
                        "invalid GITACL_MAX_BRANCH_RESPONSE_BYTES: positive integer expected"
                    })?,
            },
        })
    }
}

/// Result of a synchronization. Only aggregate values are retained for structured logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReport {
    pub before: Option<[u8; 20]>,
    pub after: [u8; 20],
    pub bytes: u64,
    pub duration: Duration,
    pub changed: bool,
}

impl SyncReport {
    /// Hexadecimal commit OID actually present in the local reference repository after sync.
    pub fn after_hex(&self) -> String {
        hex_oid(self.after)
    }

    pub fn log(&self, cause: &'static str) {
        let before = self.before.map(hex_oid);
        let after = hex_oid(self.after);
        tracing::info!(
            cause,
            before = before.as_deref().unwrap_or("none"),
            after,
            changed = self.changed,
            bytes = self.bytes,
            duration_ms = self.duration.as_millis() as u64,
            "reference repository synchronized"
        );
    }
}

/// A private bare repository for one served tenant.
pub struct ReferenceRepository {
    root: PathBuf,
    tenant: TenantContext,
    path: PathBuf,
    config: ReferenceConfig,
    /// FIFO lock serializing pushes and background maintenance per repository (lock rank 1).
    /// Readers never wait on this lock.
    push_lock: Arc<Mutex<()>>,
    /// Lock serializing local `git fetch`, ref updates, and maintenance on the bare repository
    /// (lock rank 2; always acquire after [`Self::push_lock`] when holding both).
    fetch_lock: Arc<Mutex<()>>,
    head: Mutex<Option<String>>,
    branches: Mutex<Option<BranchSnapshot>>,
    http: Client,
    paths: Mutex<Bounded<String, Arc<Vec<String>>>>,
    permission_digests: Mutex<Bounded<String, String>>,
    permission_files: Mutex<Bounded<String, Vec<(String, String)>>>,
    last_maintenance: Mutex<Instant>,
    maintenance_running: AtomicBool,
}

impl std::fmt::Debug for ReferenceRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceRepository")
            .field("tenant", &self.tenant.id)
            .finish()
    }
}

/// Read-only loopback Git smart-HTTP service used as the managed josh upstream.
///
/// The registry is deliberately kept separate from the bare repositories. Secrets are generated
/// once per `(workspace, repository)`, retained only in this process, and never included in a
/// `Debug` implementation or a log line.
pub struct ReferenceGitService {
    registry: StdMutex<Bounded<String, Arc<InternalEntry>>>,
    address: SocketAddr,
    upstream_base: Option<String>,
    root: PathBuf,
}

struct InternalEntry {
    tenant: TenantContext,
    reference: Arc<ReferenceRepository>,
    secret: Vec<u8>,
}

impl std::fmt::Debug for InternalEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InternalEntry")
            .field("tenant", &self.tenant.id)
            .field("repo", &self.tenant.repo)
            .field("secret", &"***")
            .finish()
    }
}

impl std::fmt::Debug for ReferenceGitService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceGitService")
            .field("address", &self.address)
            .field(
                "entries",
                &self.registry.lock().map(|r| r.len()).unwrap_or(0),
            )
            .finish()
    }
}

impl ReferenceGitService {
    /// Bind strictly to loopback and spawn the HTTP server. The returned address includes the
    /// effective kernel-selected port when `port == 0`.
    pub async fn bind(port: u16) -> Result<Arc<Self>> {
        Self::bind_with_upstream_and_root(port, None, PathBuf::from("/cache/reference")).await
    }

    pub async fn bind_with_upstream(port: u16, upstream_base: Option<String>) -> Result<Arc<Self>> {
        Self::bind_with_upstream_and_root(port, upstream_base, PathBuf::from("/cache/reference"))
            .await
    }

    pub async fn bind_with_upstream_and_root(
        port: u16,
        upstream_base: Option<String>,
        root: PathBuf,
    ) -> Result<Arc<Self>> {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .with_context(|| format!("binding reference Git service on 127.0.0.1:{port}"))?;
        let address = listener.local_addr()?;
        if !address.ip().is_loopback() {
            bail!("reference Git service must listen on loopback")
        }
        let service = Arc::new(Self {
            registry: StdMutex::new(Bounded::new(REFERENCE_REGISTRY_ENTRIES)),
            address,
            upstream_base,
            root,
        });
        let state = service.clone();
        tokio::spawn(async move {
            let app = Router::new().fallback(reference_handler).with_state(state);
            if let Err(error) = axum::serve(listener, app).await {
                tracing::error!("reference Git service stopped: {error}");
            }
        });
        Ok(service)
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.address.port())
    }

    pub fn upstream_repo_url(&self, tenant: &TenantContext) -> Option<String> {
        self.upstream_base
            .as_ref()
            .map(|base| format!("{}/{}.git", base.trim_end_matches('/'), tenant.repo))
    }

    /// Register an active reference and return its scoped Basic authorization value.
    pub fn register(&self, reference: Arc<ReferenceRepository>) -> String {
        let tenant = reference.tenant().clone();
        let key = tenant.cache_key().as_str().to_string();
        let mut registry = self.registry.lock().expect("reference registry poisoned");
        if let Some(entry) = registry.get(&key) {
            return authorization_value(&entry.tenant.id, &entry.secret);
        }
        let mut secret = [0u8; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .expect("system random unavailable");
        let entry = Arc::new(InternalEntry {
            tenant: tenant.clone(),
            reference,
            secret: hex_bytes(&secret).into_bytes(),
        });
        let auth = authorization_value(&tenant.id, &entry.secret);
        registry.insert(key, entry);
        auth
    }

    /// Return the scoped Basic value for a registered repository, if any.
    pub fn authorization_for(&self, tenant: &TenantContext) -> Option<String> {
        let key = tenant.cache_key().as_str().to_string();
        self.registry
            .lock()
            .ok()
            .and_then(|r| r.get(&key))
            .map(|entry| authorization_value(&entry.tenant.id, &entry.secret))
    }

    /// Remove one repository and its loopback registry credential. Missing paths are successful.
    pub async fn purge_repo(&self, tenant_id: &str, repo: &str) -> Result<(), String> {
        let path = safe_repository_path(&self.root, tenant_id, repo)?;
        ensure_safe_parent(&self.root, &path)?;
        let key = format!("{tenant_id}\0{repo}");
        let entry = self
            .registry
            .lock()
            .map_err(|_| "reference registry lock poisoned".to_string())?
            .remove(&key);
        if let Some(entry) = entry {
            entry.reference.purge().await.map_err(|e| e.to_string())
        } else {
            remove_any(&path).map_err(|e| e.to_string())
        }
    }

    /// Remove every repository and the tenant directory. Missing paths are successful.
    pub async fn purge_tenant(&self, tenant_id: &str) -> Result<(), String> {
        if !valid_tenant_id(tenant_id) {
            return Err("invalid workspace identifier".into());
        }
        let prefix = format!("{tenant_id}\0");
        let keys = self
            .registry
            .lock()
            .map_err(|_| "reference registry lock poisoned".to_string())?
            .entries()
            .into_iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        let removed = {
            let mut registry = self
                .registry
                .lock()
                .map_err(|_| "reference registry lock poisoned".to_string())?;
            keys.iter()
                .filter_map(|key| registry.remove(key))
                .collect::<Vec<_>>()
        };
        for entry in removed {
            entry.reference.purge().await.map_err(|e| e.to_string())?;
        }
        ensure_safe_parent(&self.root, &self.root.join(tenant_id))?;
        remove_any(&self.root.join(tenant_id)).map_err(|e| e.to_string())
    }
}

fn safe_repository_path(root: &Path, tenant_id: &str, repo: &str) -> Result<PathBuf, String> {
    if !valid_tenant_id(tenant_id) || repo.is_empty() {
        return Err("invalid cache purge path".into());
    }
    let segments = repo.split('/').collect::<Vec<_>>();
    if segments.iter().any(|part| !valid_repo_segment(part)) {
        return Err("invalid cache purge path".into());
    }
    let mut path = root.join(tenant_id);
    for part in &segments[..segments.len() - 1] {
        path.push(part);
    }
    path.push(format!("{}.git", segments.last().unwrap()));
    Ok(path)
}

fn ensure_safe_parent(root: &Path, path: &Path) -> Result<(), String> {
    let root_meta = match std::fs::symlink_metadata(root) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if root_meta.file_type().is_symlink() {
        return Err("invalid cache purge path".into());
    }
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "invalid cache purge path".to_string())?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("invalid cache purge path".into())
            }
            Ok(meta) if !meta.is_dir() => return Err("invalid cache purge path".into()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn authorization_value(tenant: &str, secret: &[u8]) -> String {
    let raw = format!("{tenant}:{}", String::from_utf8_lossy(secret));
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
    )
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn path_repo(path: &str) -> Option<(&str, &str)> {
    let wanted = path.strip_prefix('/')?;
    let (repo, endpoint) = if let Some(repo) = wanted.strip_suffix("/info/refs") {
        (repo, "info/refs")
    } else {
        (wanted.strip_suffix("/git-upload-pack")?, "git-upload-pack")
    };
    let repo = repo.strip_suffix(".git")?;
    (!repo.is_empty() && !repo.contains("//") && !repo.split('/').any(|p| p == "." || p == ".."))
        .then_some((repo, endpoint))
}

fn parse_basic(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let encoded = value
        .strip_prefix("Basic ")
        .or_else(|| value.strip_prefix("basic "))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (user, secret) = text.split_once(':')?;
    Some((user.to_string(), secret.to_string()))
}

fn auth_response(status: HttpStatusCode) -> Response<Body> {
    let mut response = Response::builder().status(status);
    if status == HttpStatusCode::UNAUTHORIZED {
        response = response.header(
            header::WWW_AUTHENTICATE,
            "Basic realm=\"git-acl-reference\"",
        );
    }
    response.body(Body::empty()).expect("valid auth response")
}

async fn reference_handler(
    State(service): State<Arc<ReferenceGitService>>,
    request: Request<Body>,
) -> Response<Body> {
    let path = request.uri().path().to_string();
    let Some((requested_repo, endpoint)) = path_repo(&path) else {
        return Response::builder()
            .status(HttpStatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };
    let method = request.method().clone();
    let query = request.uri().query();
    let is_advertisement = endpoint == "info/refs"
        && method == axum::http::Method::GET
        && query == Some("service=git-upload-pack");
    let is_upload =
        endpoint == "git-upload-pack" && method == axum::http::Method::POST && query.is_none();
    if !is_advertisement && !is_upload {
        return Response::builder()
            .status(HttpStatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    }
    let Some((user, supplied)) = parse_basic(request.headers()) else {
        return auth_response(HttpStatusCode::UNAUTHORIZED);
    };
    let entries = service
        .registry
        .lock()
        .map(|r| r.entries())
        .unwrap_or_default();
    let supplied = supplied.into_bytes();
    let tenant_authenticated = entries
        .iter()
        .any(|(_, entry)| entry.tenant.id == user && constant_time_equal(&supplied, &entry.secret));
    if !tenant_authenticated {
        return auth_response(HttpStatusCode::FORBIDDEN);
    }

    let Some((_, entry)) = entries.into_iter().find(|(_, entry)| {
        entry.tenant.id == user
            && entry.tenant.repo == requested_repo
            && constant_time_equal(&supplied, &entry.secret)
    }) else {
        return Response::builder()
            .status(HttpStatusCode::NOT_FOUND)
            .body(Body::empty())
            .unwrap();
    };

    let protocol = request
        .headers()
        .get("git-protocol")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    if let Some(value) = protocol.as_deref() {
        if value != "version=2" && value != "version=0" {
            return Response::builder()
                .status(HttpStatusCode::BAD_REQUEST)
                .body(Body::empty())
                .unwrap();
        }
    }

    let encoding = request
        .headers()
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(str::to_ascii_lowercase);
    let body = if is_upload {
        let encoded = match axum::body::to_bytes(request.into_body(), MAX_UPLOAD_BODY).await {
            Ok(body) => body,
            Err(_) => {
                return Response::builder()
                    .status(HttpStatusCode::PAYLOAD_TOO_LARGE)
                    .body(Body::empty())
                    .unwrap()
            }
        };
        if encoding.as_deref() == Some("gzip") {
            match decode_gzip(&encoded) {
                Ok(body) => body,
                Err(()) => {
                    return Response::builder()
                        .status(HttpStatusCode::BAD_REQUEST)
                        .body(Body::empty())
                        .unwrap()
                }
            }
        } else if encoding.is_some() {
            return Response::builder()
                .status(HttpStatusCode::BAD_REQUEST)
                .body(Body::empty())
                .unwrap();
        } else {
            encoded.to_vec()
        }
    } else {
        Vec::new()
    };
    run_upload_pack(entry, is_advertisement, body, protocol).await
}

fn decode_gzip(encoded: &[u8]) -> Result<Vec<u8>, ()> {
    let decoder = flate2::read::GzDecoder::new(encoded);
    let mut output = Vec::new();
    decoder
        .take((MAX_UPLOAD_BODY as u64) + 1)
        .read_to_end(&mut output)
        .map_err(|_| ())?;
    if output.len() > MAX_UPLOAD_BODY {
        return Err(());
    }
    Ok(output)
}

#[allow(deprecated)]
fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    ring::constant_time::verify_slices_are_equal(left, right).is_ok()
}

async fn run_upload_pack(
    entry: Arc<InternalEntry>,
    advertisement: bool,
    body: Vec<u8>,
    protocol: Option<String>,
) -> Response<Body> {
    let mut command = upload_pack_command(&entry, advertisement, protocol);
    if advertisement {
        let output = match gitcmd::output(&mut command, gitcmd::Input::None).await {
            Ok(output) if output.status.success() => output.stdout,
            Ok(output) => {
                tracing::warn!(status = ?output.status, "reference upload-pack advertisement failed");
                return Response::builder()
                    .status(HttpStatusCode::BAD_GATEWAY)
                    .body(Body::empty())
                    .unwrap();
            }
            Err(error) => {
                tracing::warn!("reference upload-pack advertisement failed: {error}");
                return Response::builder()
                    .status(HttpStatusCode::BAD_GATEWAY)
                    .body(Body::empty())
                    .unwrap();
            }
        };
        let mut body_out = b"001e# service=git-upload-pack\n0000".to_vec();
        body_out.extend_from_slice(&output);
        return Response::builder()
            .status(HttpStatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-upload-pack-advertisement",
            )
            .body(Body::from(body_out))
            .unwrap();
    }

    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!("reference upload-pack failed to start: {error}");
            return Response::builder()
                .status(HttpStatusCode::BAD_GATEWAY)
                .body(Body::empty())
                .unwrap();
        }
    };
    let Some(stdout) = child.stdout.take() else {
        return Response::builder()
            .status(HttpStatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .unwrap();
    };
    if let Some(mut stdin) = child.stdin.take() {
        tokio::spawn(async move {
            if let Err(error) = stdin.write_all(&body).await {
                tracing::debug!("reference upload-pack request write ended: {error}");
            }
        });
    }
    Response::builder()
        .status(HttpStatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-git-upload-pack-result")
        .body(Body::from_stream(UploadPackStream::new(stdout, child)))
        .unwrap()
}

struct UploadPackStream {
    stdout: ReaderStream<ChildStdout>,
    child: Option<Child>,
    waiting: Option<Pin<Box<dyn Future<Output = std::io::Result<ExitStatus>> + Send>>>,
}

impl UploadPackStream {
    fn new(stdout: ChildStdout, child: Child) -> Self {
        Self {
            stdout: ReaderStream::new(stdout),
            child: Some(child),
            waiting: None,
        }
    }
}

impl futures_core::Stream for UploadPackStream {
    type Item = Result<axum::body::Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        if let Some(waiting) = self.waiting.as_mut() {
            return match waiting.as_mut().poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(status)) => {
                    if !status.success() {
                        tracing::warn!(status = ?status, "reference upload-pack failed");
                    }
                    self.waiting = None;
                    Poll::Ready(None)
                }
                Poll::Ready(Err(error)) => {
                    tracing::warn!("reference upload-pack wait failed: {error}");
                    self.waiting = None;
                    Poll::Ready(None)
                }
            };
        }

        match Pin::new(&mut self.stdout).poll_next(cx) {
            Poll::Ready(None) => {
                let Some(mut child) = self.child.take() else {
                    return Poll::Ready(None);
                };
                self.waiting = Some(Box::pin(async move { child.wait().await }));
                self.poll_next(cx)
            }
            other => other,
        }
    }
}

impl Drop for UploadPackStream {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
    }
}

fn upload_pack_command(
    entry: &InternalEntry,
    advertisement: bool,
    protocol: Option<String>,
) -> Command {
    let mut command = gitcmd::git_command(entry.reference.path(), None);
    command
        .arg("-c")
        .arg("uploadpack.allowReachableSHA1InWant=true")
        .arg("-c")
        .arg("uploadpack.allowTipSHA1InWant=true")
        .arg("upload-pack")
        .arg("--stateless-rpc");
    if advertisement {
        command.arg("--advertise-refs");
    }
    command.arg(entry.reference.path());
    if let Some(protocol) = protocol {
        command.env("GIT_PROTOCOL", protocol);
    }
    command
}

impl ReferenceRepository {
    pub fn new(root: PathBuf, tenant: TenantContext) -> Result<Self> {
        Self::with_config(root, tenant, ReferenceConfig::default())
    }

    pub fn with_config(
        root: PathBuf,
        tenant: TenantContext,
        config: ReferenceConfig,
    ) -> Result<Self> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("building upstream HTTP client")?;
        Self::with_http(root, tenant, config, http)
    }

    pub fn with_http(
        root: PathBuf,
        tenant: TenantContext,
        config: ReferenceConfig,
        http: Client,
    ) -> Result<Self> {
        if !gitacl_core::valid_tenant_id(&tenant.id) {
            bail!("invalid tenant identifier")
        }
        if tenant.repo.is_empty()
            || tenant
                .repo
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == "..")
        {
            bail!("invalid repository identifier")
        }
        // Every tenant owns a private namespace and every repository segment is validated before
        // it becomes a path component. This prevents collisions between repositories in one
        // workspace and prevents alternates from crossing tenant boundaries.
        let mut path = root.join(&tenant.id);
        for segment in tenant
            .repo
            .split('/')
            .take(tenant.repo.split('/').count().saturating_sub(1))
        {
            if !valid_repo_segment(segment) {
                bail!("invalid repository identifier")
            }
            path.push(segment);
        }
        let last = tenant.repo.rsplit('/').next().unwrap();
        if !valid_repo_segment(last) {
            bail!("invalid repository identifier")
        }
        path.push(format!("{last}.git"));
        Ok(Self {
            root,
            tenant,
            path,
            config,
            push_lock: Arc::new(Mutex::new(())),
            fetch_lock: Arc::new(Mutex::new(())),
            head: Mutex::new(None),
            branches: Mutex::new(None),
            http,
            paths: Mutex::new(Bounded::new(PATH_CACHE_ENTRIES)),
            permission_digests: Mutex::new(Bounded::new(512)),
            permission_files: Mutex::new(Bounded::new(PERMISSION_FILE_CACHE_ENTRIES)),
            last_maintenance: Mutex::new(Instant::now()),
            maintenance_running: AtomicBool::new(false),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn tenant(&self) -> &TenantContext {
        &self.tenant
    }
    pub fn config(&self) -> ReferenceConfig {
        self.config
    }

    /// Explicit tenant default branch. `TenantContext::branch` remains the wire-compatible
    /// storage field for the single-tenant and client-credentials migrations.
    pub fn default_branch(&self) -> &str {
        self.tenant.default_branch()
    }

    pub async fn cached_branches(&self) -> Option<BranchSnapshot> {
        self.branches.lock().await.clone()
    }

    /// Handle for the repository-wide FIFO write lock (rank 1). Serializes pushes and background
    /// maintenance without blocking concurrent reader fetches.
    pub fn write_lock(&self) -> Arc<Mutex<()>> {
        self.push_lock.clone()
    }

    pub fn head_check_timeout(&self) -> Duration {
        self.config.head_check
    }

    /// Create or strictly synchronize the local branch from the upstream repository.
    pub async fn synchronize(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        cause: &'static str,
    ) -> Result<SyncReport> {
        let snapshot = self.check_branches(remote_url, authorization).await?;
        self.fetch_snapshot_if_needed(remote_url, authorization, &snapshot, cause)
            .await
    }

    /// Check only the upstream branch head. No local lock or Git subprocess is used.
    pub async fn check_head(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
    ) -> Result<String> {
        let auth = authorization.map(Secret::new);
        self.remote_head(remote_url, auth.as_ref()).await
    }

    /// Check every upstream head and validate the default branch before returning any state.
    pub async fn check_branches(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
    ) -> Result<BranchSnapshot> {
        let auth = authorization.map(Secret::new);
        self.remote_snapshot(remote_url, auth.as_ref()).await
    }

    /// Synchronize all validated heads and atomically publish the resulting snapshot.
    pub async fn fetch_snapshot_if_needed(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        snapshot: &BranchSnapshot,
        cause: &'static str,
    ) -> Result<SyncReport> {
        let default_head = snapshot
            .default_head(self.default_branch())
            .context("upstream default branch is missing")?
            .to_string();
        if let Some(report) = self
            .cached_snapshot_sync_report(snapshot, &default_head, cause)
            .await?
        {
            return Ok(report);
        }
        let fetch = self.fetch_lock.lock().await;
        self.fetch_snapshot_locked(
            fetch,
            remote_url,
            authorization,
            snapshot,
            &default_head,
            cause,
        )
        .await
    }

    async fn cached_snapshot_sync_report(
        &self,
        snapshot: &BranchSnapshot,
        default_head: &str,
        cause: &'static str,
    ) -> Result<Option<SyncReport>> {
        validate_oid(default_head)?;
        let start = Instant::now();
        let remote_oid = parse_oid(default_head).context("invalid upstream head")?;
        if self.path.join("HEAD").exists() && self.branches.lock().await.as_ref() == Some(snapshot)
        {
            let report = SyncReport {
                before: Some(remote_oid),
                after: remote_oid,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            report.log(cause);
            return Ok(Some(report));
        }
        Ok(None)
    }

    async fn cached_sync_report(
        &self,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<Option<SyncReport>> {
        validate_oid(remote_head)?;
        let start = Instant::now();
        let remote_oid = parse_oid(remote_head).context("invalid upstream head")?;
        if self.path.join("HEAD").exists()
            && self.cached_head().await.as_deref() == Some(remote_head)
        {
            let report = SyncReport {
                before: Some(remote_oid),
                after: remote_oid,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            report.log(cause);
            return Ok(Some(report));
        }
        Ok(None)
    }

    /// Fetch missing objects and publish the checked head. The lock is taken only when the
    /// cached local head differs from the checked upstream head.
    pub async fn fetch_if_needed(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<SyncReport> {
        if let Some(report) = self.cached_sync_report(remote_head, cause).await? {
            return Ok(report);
        }
        let guard = self.fetch_lock.lock().await;
        self.fetch_if_needed_with_guard(guard, remote_url, authorization, remote_head, cause)
            .await
    }

    /// Try to fetch missing objects without blocking on a held [`Self::fetch_lock`]. Returns
    /// `Ok(None)` immediately when another reader or maintenance holds `fetch_lock`.
    pub async fn try_fetch_if_needed(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<Option<SyncReport>> {
        if let Some(report) = self.cached_sync_report(remote_head, cause).await? {
            return Ok(Some(report));
        }
        let Ok(guard) = self.fetch_lock.try_lock() else {
            return Ok(None);
        };
        self.fetch_if_needed_with_guard(guard, remote_url, authorization, remote_head, cause)
            .await
            .map(Some)
    }

    /// Synchronize while the caller already holds [`Self::write_lock`]. Acquires only
    /// [`Self::fetch_lock`] (lock rank 2).
    pub async fn fetch_if_needed_locked(
        &self,
        remote_url: &str,
        authorization: Option<&str>,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<SyncReport> {
        self.fetch_if_needed(remote_url, authorization, remote_head, cause)
            .await
    }

    async fn fetch_snapshot_locked(
        &self,
        _fetch: tokio::sync::MutexGuard<'_, ()>,
        remote_url: &str,
        authorization: Option<&str>,
        snapshot: &BranchSnapshot,
        default_head: &str,
        cause: &'static str,
    ) -> Result<SyncReport> {
        if let Some(report) = self
            .cached_snapshot_sync_report(snapshot, default_head, cause)
            .await?
        {
            return Ok(report);
        }
        let start = Instant::now();
        self.prepare_repository().await?;
        let before_heads = self.read_heads().await.unwrap_or_default();
        if before_heads == snapshot.heads {
            let after = parse_oid(default_head).context("invalid synchronized head")?;
            let report = SyncReport {
                before: Some(after),
                after,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            *self.head.lock().await = Some(default_head.to_string());
            *self.branches.lock().await = Some(snapshot.clone());
            report.log(cause);
            return Ok(report);
        }
        let bytes_before = self.object_bytes().await.unwrap_or(0);
        let auth = authorization.map(Secret::new);
        run(self.git(auth.as_ref()).args([
            "fetch",
            "--prune",
            "--no-tags",
            "--quiet",
            remote_url,
            "+refs/heads/*:refs/heads/*",
        ]))
        .await
        .map_err(|_| anyhow::anyhow!("reference synchronization failed"))?;
        let refs = run(self
            .git(None)
            .args(["for-each-ref", "--format=%(refname)", "refs/heads"]))
        .await?;
        for reference in String::from_utf8_lossy(&refs).lines() {
            let Some(branch) = reference.strip_prefix("refs/heads/") else {
                continue;
            };
            if !snapshot.heads.contains_key(branch) {
                run(self.git(None).args(["update-ref", "-d", reference])).await?;
            }
        }
        let after_heads = self.read_heads().await?;
        for (branch, expected) in &snapshot.heads {
            let matches_ref = after_heads.get(branch) == Some(expected);
            if !matches_ref && !self.contains_commit(expected).await? {
                bail!("reference synchronization did not reach checked branch snapshot")
            }
        }
        for (branch, before) in &before_heads {
            let Some(after) = after_heads.get(branch) else {
                continue;
            };
            if before != after
                && run(self
                    .git(None)
                    .args(["merge-base", "--is-ancestor", before, after]))
                .await
                .is_err()
            {
                tracing::warn!("ALERT upstream rewind detected for reference repository");
            }
        }
        let after = parse_oid(default_head).context("invalid synchronized head")?;
        let changed = before_heads != snapshot.heads;
        let synced_default = after_heads
            .get(self.default_branch())
            .cloned()
            .unwrap_or_else(|| default_head.to_string());
        let report = SyncReport {
            before: before_heads
                .get(self.default_branch())
                .and_then(|oid| parse_oid(oid)),
            after,
            bytes: self
                .object_bytes()
                .await
                .unwrap_or(bytes_before)
                .saturating_sub(bytes_before),
            duration: start.elapsed(),
            changed,
        };
        *self.head.lock().await = Some(synced_default);
        *self.branches.lock().await = Some(BranchSnapshot { heads: after_heads });
        report.log(cause);
        Ok(report)
    }

    async fn fetch_if_needed_with_guard(
        &self,
        _fetch: tokio::sync::MutexGuard<'_, ()>,
        remote_url: &str,
        authorization: Option<&str>,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<SyncReport> {
        validate_oid(remote_head)?;
        let start = Instant::now();
        let remote_oid = parse_oid(remote_head).context("invalid upstream head")?;
        self.prepare_repository().await?;
        let before = self.read_head().await.ok().and_then(|s| parse_oid(&s));
        if before == Some(remote_oid) {
            let report = SyncReport {
                before,
                after: remote_oid,
                bytes: 0,
                duration: start.elapsed(),
                changed: false,
            };
            *self.head.lock().await = Some(remote_head.to_string());
            let heads = self.read_heads().await.unwrap_or_default();
            *self.branches.lock().await = Some(BranchSnapshot { heads });
            report.log(cause);
            return Ok(report);
        }
        let bytes_before = self.object_bytes().await.unwrap_or(0);
        let auth = authorization.map(Secret::new);
        let mut cmd = self.git(auth.as_ref());
        cmd.args([
            "fetch",
            "--prune",
            "--no-tags",
            "--quiet",
            remote_url,
            "+refs/heads/*:refs/heads/*",
        ]);
        run(&mut cmd)
            .await
            .map_err(|_| anyhow::anyhow!("reference synchronization failed"))?;
        let bytes_after = self.object_bytes().await.unwrap_or(bytes_before);
        let after_s = self.read_head().await?;
        let after = parse_oid(&after_s).context("invalid synchronized head")?;
        if let Some(before_oid) = before {
            let before_text = hex_oid(before_oid);
            let after_text = hex_oid(after);
            let ancestor = run(self.git(None).args([
                "merge-base",
                "--is-ancestor",
                &before_text,
                &after_text,
            ]))
            .await
            .is_ok();
            if before_oid != after && !ancestor {
                tracing::warn!("ALERT upstream rewind detected for reference repository");
            }
        }
        let changed = before != Some(after);
        let report = SyncReport {
            before,
            after,
            bytes: bytes_after.saturating_sub(bytes_before),
            duration: start.elapsed(),
            changed,
        };
        *self.head.lock().await = Some(after_s);
        let heads = self.read_heads().await.unwrap_or_default();
        *self.branches.lock().await = Some(BranchSnapshot { heads });
        report.log(cause);
        Ok(report)
    }

    async fn prepare_repository(&self) -> Result<()> {
        private_dir(&self.root)?;
        let mut parent = self.path.parent().context("reference path has no parent")?;
        let mut ancestors = Vec::new();
        while parent != self.root.as_path() {
            ancestors.push(parent);
            parent = parent.parent().context("reference path escaped root")?;
        }
        for directory in ancestors.into_iter().rev() {
            private_dir(directory)?;
        }
        let valid = if self.path.join("HEAD").exists() {
            let output = run(self.git(None).args(["rev-parse", "--is-bare-repository"]))
                .await
                .unwrap_or_default();
            String::from_utf8_lossy(&output).trim() == "true"
        } else {
            false
        };
        if !valid && self.path.exists() {
            let metadata = tokio::fs::symlink_metadata(&self.path).await?;
            if metadata.is_dir() {
                tokio::fs::remove_dir_all(&self.path).await?;
            } else {
                tokio::fs::remove_file(&self.path).await?;
            }
        }
        if !self.path.join("HEAD").exists() {
            private_dir(&self.path)?;
            run(self.git(None).args(["init", "--bare", "-q"])).await?;
        }
        private_dir(&self.path)?;
        Ok(())
    }

    async fn object_bytes(&self) -> Result<u64> {
        let out = run(self.git(None).args(["count-objects", "-v"])).await?;
        Ok(String::from_utf8(out)?
            .lines()
            .filter_map(|line| line.strip_prefix("size-pack: "))
            .filter_map(|value| value.trim().parse::<u64>().ok())
            .next()
            .unwrap_or(0)
            .saturating_mul(1024))
    }

    async fn remote_head(&self, remote_url: &str, auth: Option<&Secret>) -> Result<String> {
        let snapshot = self.remote_snapshot(remote_url, auth).await?;
        Ok(snapshot
            .default_head(self.default_branch())
            .context("upstream default branch is missing")?
            .to_string())
    }

    async fn remote_snapshot(
        &self,
        remote_url: &str,
        auth: Option<&Secret>,
    ) -> Result<BranchSnapshot> {
        if remote_url.starts_with("http://") || remote_url.starts_with("https://") {
            match self.http_ls_refs(remote_url, auth).await {
                Ok(snapshot) => return Ok(snapshot),
                Err(error) if error.downcast_ref::<UpstreamDenied>().is_some() => {
                    return Err(error)
                }
                Err(error) if error.downcast_ref::<SnapshotValidationError>().is_some() => {
                    return Err(error)
                }
                Err(error) if error.to_string().contains("timed out") => return Err(error),
                Err(_) => {
                    // GitHub and older Git servers may reject a v2 POST. Retry the standard
                    // upload-pack advertisement over GET before falling back to Git's transport.
                    match self.http_info_refs(remote_url, auth).await {
                        Ok(snapshot) => return Ok(snapshot),
                        Err(error) if error.downcast_ref::<UpstreamDenied>().is_some() => {
                            return Err(error)
                        }
                        Err(error) if error.downcast_ref::<SnapshotValidationError>().is_some() => {
                            return Err(error)
                        }
                        Err(error) if error.to_string().contains("timed out") => return Err(error),
                        Err(_) => {}
                    }
                }
            }
        }
        let mut cmd = self.git(auth);
        cmd.env("GIT_PROTOCOL", "version=2");
        let out = run(cmd.args(["ls-remote", "--refs", remote_url, "refs/heads/*"]))
            .await
            .context("checking upstream head")?;
        parse_ls_remote_branch_snapshot(&out, self.default_branch(), self.config.max_branches)
    }

    async fn http_ls_refs(
        &self,
        remote_url: &str,
        auth: Option<&Secret>,
    ) -> Result<BranchSnapshot> {
        let body = ls_refs_request_body(self.default_branch());
        let endpoint = format!("{}/git-upload-pack", remote_url.trim_end_matches('/'));
        let mut request = self
            .http
            .post(endpoint)
            .header("Git-Protocol", "version=2")
            .header("Content-Type", "application/x-git-upload-pack-request")
            .header("Accept", "application/x-git-upload-pack-result")
            .body(body);
        if let Some(auth) = auth {
            request = request.header("Authorization", auth.expose().to_string());
        }
        let (status, body) = tokio::time::timeout(self.config.head_check, async {
            let response = request
                .send()
                .await
                .context("upstream ls-refs unavailable")?;
            let status = response.status();
            let body =
                response_body_limited(response, self.config.max_branch_response_bytes).await?;
            Ok::<_, anyhow::Error>((status, body))
        })
        .await
        .map_err(|_| anyhow::anyhow!("upstream ls-refs timed out"))??;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(anyhow::Error::new(UpstreamDenied(status.as_u16())));
        }
        if !status.is_success() {
            bail!("upstream ls-refs returned an unsuccessful status")
        }
        parse_pktline_branch_snapshot(
            &body,
            self.default_branch(),
            self.config.max_branches,
            self.config.max_branch_response_bytes,
        )
        .map_err(|error| anyhow::Error::new(SnapshotValidationError(error.to_string())))
    }

    async fn http_info_refs(
        &self,
        remote_url: &str,
        auth: Option<&Secret>,
    ) -> Result<BranchSnapshot> {
        let mut request = self
            .http
            .get(format!("{remote_url}/info/refs?service=git-upload-pack"))
            .header("Accept", "application/x-git-upload-pack-advertisement");
        if let Some(auth) = auth {
            request = request.header("Authorization", auth.expose().to_string());
        }
        let (status, body) = tokio::time::timeout(self.config.head_check, async {
            let response = request
                .send()
                .await
                .context("upstream advertisement unavailable")?;
            let status = response.status();
            let body =
                response_body_limited(response, self.config.max_branch_response_bytes).await?;
            Ok::<_, anyhow::Error>((status, body))
        })
        .await
        .map_err(|_| anyhow::anyhow!("upstream advertisement timed out"))??;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(anyhow::Error::new(UpstreamDenied(status.as_u16())));
        }
        if !status.is_success() {
            bail!("upstream advertisement returned an unsuccessful status")
        }
        parse_pktline_branch_snapshot(
            &body,
            self.default_branch(),
            self.config.max_branches,
            self.config.max_branch_response_bytes,
        )
        .map_err(|error| anyhow::Error::new(SnapshotValidationError(error.to_string())))
    }

    pub async fn read_head(&self) -> Result<String> {
        let out = run(self.git(None).args([
            "rev-parse",
            &format!("refs/heads/{}", self.tenant.default_branch()),
        ]))
        .await?;
        let value = String::from_utf8(out)?.trim().to_string();
        if parse_oid(&value).is_none() {
            bail!("reference head is invalid")
        }
        Ok(value)
    }

    /// Read all local branch refs with a hard bound against an unexpectedly large repository.
    pub async fn read_heads(&self) -> Result<BTreeMap<String, String>> {
        let out = run(self.git(None).args([
            "for-each-ref",
            "--format=%(refname:strip=2) %(objectname)",
            "refs/heads",
        ]))
        .await?;
        let mut heads = BTreeMap::new();
        for line in String::from_utf8(out)?.lines() {
            let (branch, oid) = line.split_once(' ').context("invalid local branch ref")?;
            if !valid_branch(branch) {
                continue;
            }
            validate_oid(oid)?;
            if heads.len() >= self.config.max_branches {
                tracing::error!("ALERT branches ceiling");
                bail!("ALERT branches ceiling")
            }
            heads.insert(branch.to_string(), oid.to_ascii_lowercase());
        }
        Ok(heads)
    }

    pub async fn branch_head(&self, branch: &str) -> Result<String> {
        if !valid_branch(branch) {
            bail!("invalid branch")
        }
        let out = run(self
            .git(None)
            .args(["rev-parse", &format!("refs/heads/{branch}")]))
        .await?;
        let oid = String::from_utf8(out)?.trim().to_ascii_lowercase();
        validate_oid(&oid)?;
        Ok(oid)
    }

    pub async fn contains_commit(&self, oid: &str) -> Result<bool> {
        validate_oid(oid)?;
        Ok(run(self
            .git(None)
            .args(["cat-file", "-e", &format!("{oid}^{{commit}}")]))
        .await
        .is_ok())
    }

    pub async fn cached_head(&self) -> Option<String> {
        self.head.lock().await.clone()
    }

    /// Compact the private object database and discard unreachable objects older than one hour.
    /// Acquires `push_lock` then `fetch_lock` in canonical FIFO order so maintenance cannot
    /// starve under continuous traffic or overlap a push replay or fetch.
    pub async fn maintain(&self) -> Result<()> {
        let _push = self.push_lock.lock().await;
        let _fetch = self.fetch_lock.lock().await;
        self.maintain_locked().await
    }

    /// Wait for local Git operations, clear in-memory repository state, and remove the bare
    /// repository. The registry entry is removed by [`ReferenceGitService`] first.
    pub async fn purge(&self) -> Result<()> {
        let _push = self.push_lock.lock().await;
        let _fetch = self.fetch_lock.lock().await;
        *self.head.lock().await = None;
        *self.branches.lock().await = None;
        *self.paths.lock().await = Bounded::new(PATH_CACHE_ENTRIES);
        *self.permission_digests.lock().await = Bounded::new(512);
        *self.permission_files.lock().await = Bounded::new(PERMISSION_FILE_CACHE_ENTRIES);
        remove_any(&self.path).context("removing reference repository")
    }

    async fn maintain_locked(&self) -> Result<()> {
        if !self.path.join("HEAD").exists() {
            return Ok(());
        }
        run(self
            .git(None)
            .args(["reflog", "expire", "--expire=1.hour.ago", "--all"]))
        .await?;
        run(self.git(None).args(["repack", "-Ad"])).await?;
        run(self.git(None).args(["prune", "--expire=1.hour.ago"])).await?;
        *self.last_maintenance.lock().await = Instant::now();
        Ok(())
    }

    async fn maintenance_due(&self) -> bool {
        self.last_maintenance.lock().await.elapsed() >= MAINTENANCE_INTERVAL
    }

    /// Schedule maintenance outside the request's synchronization budget. The task runs
    /// [`Self::maintain`], which queues on the FIFO write lock before waiting for `fetch_lock`.
    pub fn schedule_maintenance(self: &Arc<Self>) {
        if self.maintenance_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let repository = Arc::clone(self);
        tokio::spawn(async move {
            struct ResetRunning(Arc<ReferenceRepository>);
            impl Drop for ResetRunning {
                fn drop(&mut self) {
                    self.0.maintenance_running.store(false, Ordering::Release);
                }
            }
            let _reset = ResetRunning(Arc::clone(&repository));
            if repository.maintenance_due().await {
                if let Err(error) = repository.maintain().await {
                    tracing::warn!("reference repository maintenance failed: {error}");
                }
            }
        });
    }

    pub async fn all_paths_at(&self, head: &str) -> Result<Vec<String>> {
        validate_oid(head)?;
        let cached = self.paths.lock().await.get(&head.to_string());
        if let Some(paths) = cached {
            return Ok((*paths).clone());
        }
        let out = run(self
            .git(None)
            .args(["ls-tree", "-r", "-z", "--name-only", head]))
        .await?;
        let raw_bytes = out.len();
        let paths: Vec<String> = String::from_utf8(out)?
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        if raw_bytes <= MAX_CACHED_PATHS_BYTES {
            self.paths
                .lock()
                .await
                .insert(head.to_string(), Arc::new(paths.clone()));
        }
        Ok(paths)
    }

    /// Read every `.permissions` file and every path under `.org/` at a commit.
    pub async fn permission_files_at(&self, head: &str) -> Result<Vec<(String, String)>> {
        validate_oid(head)?;
        let tree = self.permission_tree_digest(head).await?;
        if let Some(files) = self.permission_files.lock().await.get(&tree) {
            return Ok(files);
        }
        let entries = self.permission_entries_at(head).await?;
        let mut files = Vec::new();
        for (path, oid, _) in entries {
            let body = run(self.git(None).args(["cat-file", "blob", oid.as_str()])).await?;
            files.push((path.to_string(), String::from_utf8(body)?));
        }
        self.permission_files
            .lock()
            .await
            .insert(tree, files.clone());
        Ok(files)
    }

    pub async fn permission_tree_digest(&self, head: &str) -> Result<String> {
        validate_oid(head)?;
        if let Some(digest) = self.permission_digests.lock().await.get(&head.to_string()) {
            return Ok(digest);
        }
        let entries = self.permission_entries_at(head).await?;
        let mut canonical = Vec::new();
        for (path, oid, _) in entries {
            canonical.extend_from_slice(path.as_bytes());
            canonical.push(0);
            canonical.extend_from_slice(oid.as_bytes());
            canonical.push(0);
        }
        let value = digest(&SHA256, &canonical)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        self.permission_digests
            .lock()
            .await
            .insert(head.to_string(), value.clone());
        Ok(value)
    }

    async fn permission_entries_at(&self, head: &str) -> Result<Vec<(String, String, u64)>> {
        let out = run(self
            .git(None)
            .args(["ls-tree", "-r", "-z", "-l", "--full-tree", head]))
        .await?;
        let mut entries = Vec::new();
        for entry in String::from_utf8(out)?
            .split('\0')
            .filter(|e| !e.is_empty())
        {
            let (meta, path) = entry.split_once('\t').context("invalid tree entry")?;
            let mut fields = meta.split_whitespace();
            let _mode = fields.next();
            let kind = fields.next();
            let oid = fields.next().context("missing object id")?;
            let size = fields
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(u64::MAX);
            if kind != Some("blob")
                || !(acl::permissions_dir(path).is_some() || path.starts_with(".org/"))
            {
                continue;
            }
            if size > acl::push_policy::MAX_RIGHTS_FILE_BYTES {
                bail!("permission file exceeds the configured size limit")
            }
            entries.push((path.to_string(), oid.to_string(), size));
        }
        Ok(entries)
    }

    pub async fn first_parent_history(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<String>)>> {
        validate_oid(head)?;
        let out = run(self.git(None).args([
            "rev-list",
            "--first-parent",
            "--parents",
            &format!("--max-count={limit}"),
            head,
        ]))
        .await?;
        let mut result = Vec::new();
        for commit in String::from_utf8(out)?.lines() {
            let mut fields = commit.split_whitespace();
            let commit_id = fields.next().context("missing commit id")?;
            result.push((commit_id.to_string(), fields.map(str::to_string).collect()));
        }
        Ok(result)
    }

    /// Read first-parent main history and exact renames from the local bare repository.
    pub async fn exact_renames_at(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<gitacl_core::CommitRenames>> {
        validate_oid(head)?;
        let max_count = limit.to_string();
        let out = run(self.git(None).args([
            "log",
            "--first-parent",
            "--max-count",
            &max_count,
            "--raw",
            "--no-renames",
            "-z",
            "--format=commit %H %P",
            head,
        ]))
        .await?;
        let text = String::from_utf8(out)?;
        type Entry = (
            String,
            Vec<String>,
            Vec<(String, String)>,
            Vec<(String, String)>,
        );
        let mut result = Vec::new();
        let mut current: Option<Entry> = None;
        let finish = |entry: Option<Entry>, output: &mut Vec<gitacl_core::CommitRenames>| {
            if let Some((commit, parents, deleted, added)) = entry {
                output.push(gitacl_core::CommitRenames {
                    commit,
                    parents,
                    renames: gitacl_core::pair_renames(&deleted, &added),
                });
            }
        };
        let records: Vec<&str> = text.split('\0').collect();
        let mut index = 0;
        while index < records.len() {
            let record = records[index].trim_start_matches(['\n', '\r']);
            if let Some(rest) = record.strip_prefix("commit ") {
                finish(current.take(), &mut result);
                let mut fields = rest.split_whitespace();
                let commit = fields.next().context("missing commit id")?.to_string();
                let parents = fields.map(str::to_string).collect();
                current = Some((commit, parents, Vec::new(), Vec::new()));
                index += 1;
                continue;
            }
            let Some((_, _, deleted, added)) = current.as_mut() else {
                index += 1;
                continue;
            };
            if !record.starts_with(':') || index + 1 >= records.len() {
                index += 1;
                continue;
            }
            let fields: Vec<&str> = record[1..].split_whitespace().collect();
            if fields.len() < 5 {
                index += 1;
                continue;
            }
            let old_oid = fields[2];
            let new_oid = fields[3];
            let status = fields[4].as_bytes().first().copied();
            let path = records[index + 1].trim_start_matches(['\n', '\r']);
            match status {
                Some(b'R') => {
                    deleted.push((path.to_string(), old_oid.to_string()));
                    added.push((path.to_string(), new_oid.to_string()));
                }
                Some(b'D') => {
                    deleted.push((path.to_string(), old_oid.to_string()));
                }
                Some(b'A') => {
                    added.push((path.to_string(), new_oid.to_string()));
                }
                _ => {}
            }
            index += 2;
        }
        finish(current, &mut result);
        Ok(result)
    }

    pub async fn rights_history(
        &self,
        head: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<String>)>> {
        validate_oid(head)?;
        let out = run(self.git(None).args([
            "log",
            "--first-parent",
            "--format=%H %P",
            &format!("--max-count={limit}"),
            head,
            "--",
            ".permissions",
            ":(glob)**/.permissions",
            ".org",
        ]))
        .await?;
        let mut result = Vec::new();
        for commit in String::from_utf8(out)?.lines() {
            let mut fields = commit.split_whitespace();
            let id = fields.next().context("missing commit id")?;
            result.push((id.to_string(), fields.map(str::to_string).collect()));
        }
        Ok(result)
    }

    fn git(&self, auth: Option<&Secret>) -> Command {
        gitcmd::git_command(&self.path, auth)
    }
}

fn pkt_line(value: &[u8]) -> Vec<u8> {
    let length = value.len() + 4;
    let mut line = format!("{length:04x}").into_bytes();
    line.extend_from_slice(value);
    line
}

pub fn ls_refs_request_body(_default_branch: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(pkt_line(b"command=ls-refs\n"));
    body.extend_from_slice(b"0001");
    body.extend(pkt_line(b"peel\n"));
    body.extend(pkt_line(b"symrefs\n"));
    body.extend(pkt_line(b"ref-prefix refs/heads/\n"));
    body.extend_from_slice(b"0000");
    body
}

/// Parse the pkt-line form used by HTTP v2 `ls-refs` and v0 `info/refs`.
/// HEAD and symref metadata are accepted for diagnostics, while only validated heads become
/// visible. The response is rejected before the returned map is constructed on any error.
pub fn parse_pktline_branch_snapshot(
    body: &[u8],
    default_branch: &str,
    max_branches: usize,
    max_response_bytes: usize,
) -> Result<BranchSnapshot> {
    if body.len() > max_response_bytes {
        bail!("upstream branch response too large")
    }
    if !valid_branch(default_branch) {
        bail!("invalid default branch")
    }
    let mut heads = BTreeMap::new();
    let mut offset = 0;
    while offset + 4 <= body.len() {
        let length = usize::from_str_radix(
            std::str::from_utf8(&body[offset..offset + 4]).context("invalid pkt-line length")?,
            16,
        )
        .context("invalid pkt-line length")?;
        offset += 4;
        if length == 0 || length == 1 || length == 2 {
            continue;
        }
        if length < 4 || offset + length - 4 > body.len() {
            bail!("invalid pkt-line framing")
        }
        let payload = &body[offset..offset + length - 4];
        offset += length - 4;
        let payload_text =
            std::str::from_utf8(payload).context("invalid branch response encoding")?;
        let line = payload_text.split('\0').next().unwrap_or("").trim();
        if line.starts_with("# service=") {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(oid) = fields.next() else { continue };
        let Some(reference) = fields.next() else {
            continue;
        };
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if branch.is_empty() {
            bail!("invalid branch name in upstream response")
        }
        let Some(_) = parse_oid(oid) else {
            bail!("upstream returned an invalid branch head")
        };
        if !valid_branch(branch) {
            tracing::debug!("ignoring unsupported upstream branch name");
            continue;
        }
        let oid = oid.to_ascii_lowercase();
        if let Some(previous) = heads.get(branch) {
            if previous != &oid {
                bail!("upstream returned conflicting duplicate branch")
            }
        } else {
            if heads.len() >= max_branches {
                tracing::error!("ALERT branches ceiling");
                bail!("ALERT branches ceiling")
            }
            heads.insert(branch.to_string(), oid);
        }
    }
    if offset != body.len() {
        bail!("invalid pkt-line framing")
    }
    if !heads.contains_key(default_branch) {
        bail!("upstream default branch is missing")
    }
    Ok(BranchSnapshot { heads })
}

/// Parse the tab-separated output of `git ls-remote --refs`.
pub fn parse_ls_remote_branch_snapshot(
    body: &[u8],
    default_branch: &str,
    max_branches: usize,
) -> Result<BranchSnapshot> {
    let mut heads = BTreeMap::new();
    for line in std::str::from_utf8(body)?
        .lines()
        .filter(|line| !line.is_empty())
    {
        let (oid, reference) = line.split_once('\t').context("invalid ls-remote line")?;
        let Some(branch) = reference.strip_prefix("refs/heads/") else {
            continue;
        };
        if branch.is_empty() {
            bail!("invalid branch name in upstream response")
        }
        validate_oid(oid)?;
        if !valid_branch(branch) {
            tracing::debug!("ignoring unsupported upstream branch name");
            continue;
        }
        let oid = oid.to_ascii_lowercase();
        if let Some(previous) = heads.insert(branch.to_string(), oid.clone()) {
            if previous != oid {
                bail!("upstream returned conflicting duplicate branch")
            }
        }
        if heads.len() > max_branches {
            tracing::error!("ALERT branches ceiling");
            bail!("ALERT branches ceiling")
        }
    }
    if !heads.contains_key(default_branch) {
        bail!("upstream default branch is missing")
    }
    Ok(BranchSnapshot { heads })
}

#[cfg(test)]
fn parse_branch_snapshot(body: &[u8], default_branch: &str) -> Result<BranchSnapshot> {
    parse_pktline_branch_snapshot(
        body,
        default_branch,
        DEFAULT_MAX_BRANCHES,
        BRANCH_RESPONSE_MAX_BYTES,
    )
}

#[cfg(test)]
fn parse_advertised_head(body: &[u8], branch: &str) -> Result<String> {
    Ok(parse_branch_snapshot(body, branch)?
        .default_head(branch)
        .context("upstream default branch is missing")?
        .to_string())
}

fn validate_oid(value: &str) -> Result<()> {
    if parse_oid(value).is_none() {
        bail!("invalid commit id")
    }
    Ok(())
}
fn valid_repo_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn hex_oid(value: [u8; 20]) -> String {
    value.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_oid(value: &str) -> Option<[u8; 20]> {
    let value = value.trim();
    if value.len() != 40 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 20];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}
async fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    gitcmd::run(cmd, gitcmd::Input::None).await
}

async fn response_body_limited(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        tracing::error!("ALERT branches ceiling: upstream branch response too large");
        return Err(anyhow::Error::new(SnapshotValidationError(
            "upstream branch response too large".into(),
        )));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("upstream response unavailable")?;
        body.extend_from_slice(&chunk);
        if body.len() > limit {
            tracing::error!("ALERT branches ceiling: upstream branch response too large");
            return Err(anyhow::Error::new(SnapshotValidationError(
                "upstream branch response too large".into(),
            )));
        }
    }
    Ok(body)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadCheckError {
    Denied(u16),
    Unavailable(String),
}

impl std::fmt::Display for HeadCheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Denied(code) => write!(f, "upstream refused access (HTTP {code})"),
            Self::Unavailable(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for HeadCheckError {}

struct CheckState<T> {
    running: bool,
    generation: u64,
    last: Option<(u64, Result<T, HeadCheckError>)>,
}

impl<T> Default for CheckState<T> {
    fn default() -> Self {
        Self {
            running: false,
            generation: 0,
            last: None,
        }
    }
}

struct GenerationGuard<'a, T: Clone> {
    checker: &'a SharedChecker<T>,
    generation: u64,
    completed: bool,
}

impl<T: Clone> Drop for GenerationGuard<'_, T> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let mut state = self.checker.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation == self.generation && state.running {
            state.running = false;
            drop(state);
            self.checker.done.notify_waiters();
        }
    }
}

/// Shared generation checker used for heads and complete branch snapshots.
pub struct SharedChecker<T: Clone> {
    state: std::sync::Mutex<CheckState<T>>,
    done: Notify,
}

pub type SharedHeadChecker = SharedChecker<String>;
pub type SharedSnapshotChecker = SharedChecker<BranchSnapshot>;

impl<T: Clone> Default for SharedChecker<T> {
    fn default() -> Self {
        Self {
            state: std::sync::Mutex::new(CheckState::default()),
            done: Notify::new(),
        }
    }
}

impl<T: Clone + Send + 'static> SharedChecker<T> {
    pub async fn check<F, Fut>(&self, timeout: Duration, operation: F) -> Result<T>
    where
        F: Fn() -> Fut + Clone,
        Fut: std::future::Future<Output = Result<T>> + Send,
    {
        let (arrival_generation, leader_guard) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.running {
                (state.generation, None)
            } else {
                state.running = true;
                state.generation += 1;
                let generation = state.generation;
                (
                    generation,
                    Some(GenerationGuard {
                        checker: self,
                        generation,
                        completed: false,
                    }),
                )
            }
        };
        if let Some(guard) = leader_guard {
            return self.run_generation(guard, timeout, operation).await;
        }
        loop {
            let notified = self.done.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let successor_guard = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.running {
                    None
                } else if let Some((generation, result)) = &state.last {
                    if *generation > arrival_generation {
                        return result.clone().map_err(anyhow::Error::new);
                    }
                    if *generation == arrival_generation {
                        if let Err(error) = result {
                            return Err(anyhow::Error::new(error.clone()));
                        }
                    }
                    state.running = true;
                    state.generation += 1;
                    Some(GenerationGuard {
                        checker: self,
                        generation: state.generation,
                        completed: false,
                    })
                } else {
                    state.running = true;
                    state.generation += 1;
                    Some(GenerationGuard {
                        checker: self,
                        generation: state.generation,
                        completed: false,
                    })
                }
            };
            if let Some(guard) = successor_guard {
                return self.run_generation(guard, timeout, operation).await;
            }
            notified.await;
        }
    }

    async fn run_generation<F, Fut>(
        &self,
        mut guard: GenerationGuard<'_, T>,
        timeout: Duration,
        operation: F,
    ) -> Result<T>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T>> + Send,
    {
        let result = tokio::time::timeout(timeout, operation())
            .await
            .map_err(|_| anyhow::anyhow!("upstream check timed out"))
            .and_then(|result| result);
        let public = result
            .as_ref()
            .map(Clone::clone)
            .map_err(classify_head_error);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.last = Some((guard.generation, public));
            state.running = false;
            guard.completed = true;
        }
        self.done.notify_waiters();
        result
    }
}

fn classify_head_error(error: &anyhow::Error) -> HeadCheckError {
    if let Some(denied) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<UpstreamDenied>())
    {
        HeadCheckError::Denied(denied.0)
    } else {
        HeadCheckError::Unavailable(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_root() {
        assert_eq!(MAX_UPLOAD_BODY, 32 * 1024 * 1024);
        let state = Path::new("/tmp/state");
        assert_eq!(reference_root(|_| None, state), state.join("reference"));
        assert_eq!(
            reference_root(
                |n| (n == "GITACL_REFERENCE_DIR").then(|| "/cache/reference".into()),
                state
            ),
            PathBuf::from("/cache/reference")
        );
        assert_eq!(
            ReferenceConfig::default().head_check,
            Duration::from_secs(3)
        );
        assert_eq!(ReferenceConfig::default().git_port, DEFAULT_REFERENCE_PORT);
        assert_eq!(
            ReferenceConfig::from_lookup(|name| {
                (name == "GITACL_REFERENCE_PORT").then(|| "0".to_string())
            })
            .unwrap()
            .git_port,
            0
        );
        assert!(ReferenceConfig::from_lookup(|name| {
            (name == "GITACL_REFERENCE_PORT").then(|| "65536".to_string())
        })
        .is_err());
    }

    #[test]
    fn upstream_url_resolution_rejects_non_http_and_trims() {
        let tenant = TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        };
        assert_eq!(
            upstream_repo_url(
                |name| (name == "GITACL_UPSTREAM_URL").then(|| " https://git.example/ ".into()),
                &tenant
            )
            .unwrap(),
            "https://git.example/org/repo.git"
        );
        assert!(upstream_base(|_| Some("file:///tmp/repo".into())).is_err());
        assert!(upstream_base(|_| Some("ext::ssh host/repo".into())).is_err());
    }

    #[test]
    fn repository_path_isolated_by_tenant_and_repository() {
        let root = PathBuf::from("/cache/reference");
        let a = ReferenceRepository::new(
            root.clone(),
            TenantContext {
                id: "tenant-a".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let b = ReferenceRepository::new(
            root,
            TenantContext {
                id: "tenant-b".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        assert_eq!(
            a.path(),
            Path::new("/cache/reference/tenant-a/org/repo.git")
        );
        assert_ne!(a.path(), b.path());
    }

    #[tokio::test]
    async fn purge_removes_repository_and_tenant_directories_idempotently() {
        let root = test_repository_root("purge").join("reference");
        let service = ReferenceGitService::bind_with_upstream_and_root(0, None, root.clone())
            .await
            .unwrap();
        let tenant = TenantContext {
            id: "tenant-purge".into(),
            repo: "acme/docs".into(),
            branch: "main".into(),
        };
        let reference = Arc::new(ReferenceRepository::new(root.clone(), tenant.clone()).unwrap());
        std::fs::create_dir_all(reference.path()).unwrap();
        std::fs::write(reference.path().join("HEAD"), b"ref: refs/heads/main\n").unwrap();
        service.register(reference);
        service.purge_repo(&tenant.id, &tenant.repo).await.unwrap();
        assert!(!root.join("tenant-purge/acme/docs.git").exists());
        service.purge_repo(&tenant.id, &tenant.repo).await.unwrap();
        std::fs::create_dir_all(root.join("tenant-purge/acme/other.git")).unwrap();
        service.purge_tenant(&tenant.id).await.unwrap();
        assert!(!root.join("tenant-purge").exists());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[tokio::test]
    async fn purge_rejects_path_traversal_and_symlink_components() {
        let root = test_repository_root("purge-path").join("reference");
        let service = ReferenceGitService::bind_with_upstream_and_root(0, None, root.clone())
            .await
            .unwrap();
        assert!(service
            .purge_repo("tenant-purge", "../outside")
            .await
            .is_err());
        std::fs::create_dir_all(&root).unwrap();
        let outside = root.parent().unwrap().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("tenant-purge")).unwrap();
        assert!(service
            .purge_repo("tenant-purge", "acme/docs")
            .await
            .is_err());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[tokio::test]
    async fn loopback_service_authenticates_and_advertises_upload_pack_only() {
        let root = test_repository_root("git-service");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("README.md"), b"hello\n").unwrap();
        command(&source, &["add", "README.md"]);
        command(&source, &["commit", "-qm", "initial"]);
        let reachable_sha = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join("README.md"), b"hello\nsecond\n").unwrap();
        command(&source, &["commit", "-am", "second", "-q"]);
        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());

        let reference = Arc::new(
            ReferenceRepository::new(
                bare_root.clone(),
                TenantContext {
                    id: "tenant".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(reference);
        let reference_b = Arc::new(
            ReferenceRepository::new(
                bare_root.clone(),
                TenantContext {
                    id: "tenant-b".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        std::fs::create_dir_all(reference_b.path().parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                reference_b.path().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let auth_b = service.register(reference_b);
        let raw_a = base64::engine::general_purpose::STANDARD
            .decode(auth.strip_prefix("Basic ").unwrap())
            .unwrap();
        let secret_a = String::from_utf8(raw_a)
            .unwrap()
            .split_once(':')
            .unwrap()
            .1
            .to_owned();
        let auth_a_secret_as_b = authorization_value("tenant-b", secret_a.as_bytes());
        let client = reqwest::Client::new();
        let url = format!(
            "{}/org/repo.git/info/refs?service=git-upload-pack",
            service.base_url()
        );
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
        let response = client
            .get(&url)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/x-git-upload-pack-advertisement"
        );
        let body = response.bytes().await.unwrap();
        assert!(body.starts_with(b"001e# service=git-upload-pack\n0000"));
        assert!(body
            .windows(b"refs/heads/main".len())
            .any(|w| w == b"refs/heads/main"));
        let git_url = format!("{}/org/repo.git", service.base_url());
        for version in ["0", "2"] {
            let output = tokio::process::Command::new("git")
                .args([
                    "-c",
                    &format!("protocol.version={version}"),
                    "-c",
                    &format!("http.extraHeader=Authorization: {auth}"),
                    "ls-remote",
                    &git_url,
                ])
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "git v{version}: {:?}",
                output.stderr
            );
        }
        let client_repo = root.join("client");
        std::fs::create_dir_all(&client_repo).unwrap();
        let output = tokio::process::Command::new("git")
            .args(["-C", client_repo.to_str().unwrap(), "init", "-q", "--bare"])
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        let clone_dir = root.join("clone");
        let output = tokio::process::Command::new("git")
            .args([
                "-c",
                &format!("http.extraHeader=Authorization: {auth}"),
                "clone",
                "-q",
                &git_url,
                clone_dir.to_str().unwrap(),
            ])
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "clone: {:?}", output.stderr);
        let output = tokio::process::Command::new("git")
            .args([
                "-C",
                client_repo.to_str().unwrap(),
                "-c",
                &format!("http.extraHeader=Authorization: {auth}"),
                "fetch",
                &git_url,
                &reachable_sha,
            ])
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "reachable SHA fetch: {:?}",
            output.stderr
        );
        let response = client
            .get(&url)
            .header("authorization", "Basic dGVuYW50Ondyb25n")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
        let response = client
            .get(&url)
            .header("authorization", &auth_a_secret_as_b)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
        let response = client
            .get(&url)
            .header("authorization", &auth_b)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let receive = format!(
            "{}/org/repo.git/info/refs?service=git-receive-pack",
            service.base_url()
        );
        let response = client
            .get(receive)
            .header("authorization", &auth)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        let response = client
            .post(format!(
                "{}/org/repo.git/git-receive-pack",
                service.base_url()
            ))
            .header("authorization", &auth)
            .body(Vec::new())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        let response = client
            .get(format!(
                "{}/missing.git/info/refs?service=git-upload-pack",
                service.base_url()
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
        let response = client
            .get(format!(
                "{}/org/repo.git/info/refs?service=git-upload-pack",
                service.base_url()
            ))
            .header("authorization", &auth)
            .header("git-protocol", "version=99")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut encoder, b"0000").unwrap();
        let compressed = encoder.finish().unwrap();
        let upload = format!("{}/org/repo.git/git-upload-pack", service.base_url());
        let response = client
            .post(upload)
            .header("authorization", &auth)
            .header("content-encoding", "gzip")
            .body(compressed)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let oversized = vec![b'x'; MAX_UPLOAD_BODY + 1];
        let response = client
            .post(format!(
                "{}/org/repo.git/git-upload-pack",
                service.base_url()
            ))
            .header("authorization", &auth)
            .body(oversized)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);
        let mut bomb_encoder =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut bomb_encoder, &vec![b'x'; MAX_UPLOAD_BODY + 1]).unwrap();
        let bomb = bomb_encoder.finish().unwrap();
        let response = client
            .post(format!(
                "{}/org/repo.git/git-upload-pack",
                service.base_url()
            ))
            .header("authorization", &auth)
            .header("content-encoding", "gzip")
            .body(bomb)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ls_refs_request_uses_v2_delimiter_framing() {
        let body = ls_refs_request_body("main");
        assert!(body.starts_with(b"0014command=ls-refs\n0001"));
        assert!(!body.starts_with(b"000eversion=2\n"));
        assert!(body.ends_with(b"0000"));
    }

    #[test]
    fn advertised_head_parser_handles_v0_caps_and_v2_packets() {
        let oid = "0123456789012345678901234567890123456789";
        let v0 = [
            pkt_line(format!("{oid} refs/heads/main\0multi_ack\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        assert_eq!(parse_advertised_head(&v0, "main").unwrap(), oid);
        let v2 = [
            pkt_line(format!("{oid} refs/heads/main\n").as_bytes()),
            b"0002".to_vec(),
        ]
        .concat();
        assert_eq!(parse_advertised_head(&v2, "main").unwrap(), oid);
    }

    #[test]
    fn branch_snapshot_keeps_heads_and_excludes_other_namespaces() {
        let a = "0123456789012345678901234567890123456789";
        let b = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let body = [
            pkt_line(format!("{a} refs/heads/main\0symref=HEAD:refs/heads/main\n").as_bytes()),
            pkt_line(format!("{b} refs/heads/feature\n").as_bytes()),
            pkt_line(format!("{a} refs/tags/v1\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        let snapshot = parse_branch_snapshot(&body, "main").unwrap();
        assert_eq!(snapshot.heads.len(), 2);
        assert_eq!(snapshot.heads["feature"], b);
        assert_eq!(snapshot.heads["main"], a);
    }

    #[test]
    fn branch_snapshot_rejects_conflicts_invalid_and_missing_default() {
        let a = "0123456789012345678901234567890123456789";
        let b = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let duplicate = [
            pkt_line(format!("{a} refs/heads/main\n").as_bytes()),
            pkt_line(format!("{b} refs/heads/main\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        assert!(parse_branch_snapshot(&duplicate, "main").is_err());
        let malformed = [pkt_line(b"not-an-oid refs/heads/main\n"), b"0000".to_vec()].concat();
        assert!(parse_branch_snapshot(&malformed, "main").is_err());
        let missing = [
            pkt_line(format!("{a} refs/heads/feature\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        assert!(parse_branch_snapshot(&missing, "main").is_err());
        let plain = format!("{a}\trefs/heads/main\n{b}\trefs/heads/feature\n");
        assert_eq!(
            parse_ls_remote_branch_snapshot(plain.as_bytes(), "main", DEFAULT_MAX_BRANCHES)
                .unwrap()
                .heads
                .len(),
            2
        );
    }
    #[tokio::test]
    async fn shared_check_starts_one_successor_for_waiters() {
        let checker = Arc::new(SharedHeadChecker::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = checker.clone();
            let n = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.check(Duration::from_secs(1), || {
                    let n = n.clone();
                    async move {
                        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Ok(format!("g{}", n.load(std::sync::atomic::Ordering::SeqCst)))
                    }
                })
                .await
                .unwrap()
            }));
        }
        let mut results = Vec::new();
        for task in tasks {
            results.push(task.await);
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(results.len(), 8);
        assert_eq!(
            results
                .iter()
                .filter(|r| r.as_ref().unwrap() == "g1")
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| r.as_ref().unwrap() == "g2")
                .count(),
            7
        );
    }

    #[tokio::test]
    async fn failed_generation_is_shared_without_retry_stampede() {
        let checker = Arc::new(SharedHeadChecker::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let c = checker.clone();
            let n = calls.clone();
            tasks.push(tokio::spawn(async move {
                c.check(Duration::from_secs(1), || {
                    let n = n.clone();
                    async move {
                        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        Err(anyhow::anyhow!("upstream unavailable"))
                    }
                })
                .await
            }));
        }
        for task in tasks {
            assert!(task.await.unwrap().is_err());
        }
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn snapshot_checker_recovers_after_leader_cancellation() {
        let checker = Arc::new(SharedSnapshotChecker::default());
        let leader = checker.clone();
        let task = tokio::spawn(async move {
            leader
                .check(Duration::from_secs(1), || async {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    Ok(BranchSnapshot::default())
                })
                .await
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        task.abort();
        let snapshot = tokio::time::timeout(
            Duration::from_secs(1),
            checker.check(Duration::from_secs(1), || async {
                Ok(BranchSnapshot::default())
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(snapshot.heads.is_empty());
    }

    #[tokio::test]
    async fn snapshot_checker_preserves_upstream_denial_for_waiters() {
        let checker = Arc::new(SharedSnapshotChecker::default());
        let leader = checker.clone();
        let waiter = checker.clone();
        let first = tokio::spawn(async move {
            leader
                .check(Duration::from_secs(1), || async {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    Err(anyhow::Error::new(UpstreamDenied(403)))
                })
                .await
        });
        tokio::time::sleep(Duration::from_millis(1)).await;
        let second = tokio::spawn(async move {
            waiter
                .check(Duration::from_secs(1), || async {
                    Ok(BranchSnapshot::default())
                })
                .await
        });
        assert!(first.await.unwrap().is_err());
        let error = second.await.unwrap().unwrap_err();
        assert!(matches!(
            error.downcast_ref::<HeadCheckError>(),
            Some(HeadCheckError::Denied(403))
        ));
    }

    fn command(repo: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git failed: {:?}", args);
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn test_repository_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "git-acl-reference-{name}-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn exact_renames_pair_only_equal_blob_content() {
        let root = test_repository_root("renames");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("a"), "one").unwrap();
        command(&source, &["add", "a"]);
        command(&source, &["commit", "-qm", "one"]);
        std::fs::remove_file(source.join("a")).unwrap();
        std::fs::write(source.join("b"), "two").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "different"]);
        std::fs::remove_file(source.join("b")).unwrap();
        std::fs::write(source.join("c"), "two").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "same"]);
        let head = command(&source, &["rev-parse", "HEAD"]);
        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let history = reference.exact_renames_at(&head, 3).await.unwrap();
        assert!(history.iter().any(|commit| {
            commit
                .renames
                .iter()
                .any(|(from, to)| from == "b" && to == "c")
        }));
        assert!(!history.iter().any(|commit| {
            commit
                .renames
                .iter()
                .any(|(from, to)| from == "a" && to == "b")
        }));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn rights_history_preserves_original_parents_for_root_permissions() {
        let root = test_repository_root("rights");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("README"), "one").unwrap();
        command(&source, &["add", "README"]);
        command(&source, &["commit", "-qm", "one"]);
        let first = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join(".permissions"), "version: 2\n").unwrap();
        command(&source, &["add", ".permissions"]);
        command(&source, &["commit", "-qm", "rights"]);
        let second = command(&source, &["rev-parse", "HEAD"]);
        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let history = reference.rights_history(&second, 5).await.unwrap();
        assert_eq!(history, vec![(second, vec![first])]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn shared_head_checker_recovers_after_leader_cancelled() {
        let checker = Arc::new(SharedHeadChecker::default());
        let started = Arc::new(Notify::new());
        let leader = {
            let c = checker.clone();
            let s = started.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(10), || {
                    let s = s.clone();
                    async move {
                        s.notify_one();
                        std::future::pending::<Result<String>>().await
                    }
                })
                .await
            })
        };
        started.notified().await;
        leader.abort();
        let _ = leader.await;

        let recovered = tokio::time::timeout(
            Duration::from_secs(1),
            checker.check(Duration::from_secs(1), || async { Ok("head-ok".into()) }),
        )
        .await
        .expect("checker must not hang after leader cancellation")
        .unwrap();
        assert_eq!(recovered, "head-ok");
    }

    #[tokio::test]
    async fn shared_head_checker_waiter_takes_over_when_leader_cancelled() {
        let checker = Arc::new(SharedHeadChecker::default());
        let started = Arc::new(Notify::new());
        let leader = {
            let c = checker.clone();
            let s = started.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(10), || {
                    let s = s.clone();
                    async move {
                        s.notify_one();
                        std::future::pending::<Result<String>>().await
                    }
                })
                .await
            })
        };
        started.notified().await;

        let waiter = {
            let c = checker.clone();
            tokio::spawn(async move {
                c.check(Duration::from_secs(1), || async {
                    Ok("takeover-ok".into())
                })
                .await
            })
        };
        tokio::task::yield_now().await;
        leader.abort();
        let _ = leader.await;

        let result = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("waiter must not hang when leader is cancelled")
            .unwrap()
            .unwrap();
        assert_eq!(result, "takeover-ok");
    }

    #[tokio::test]
    async fn permission_files_ignore_suffixed_ordinary_files() {
        let root = test_repository_root("perm-suffix");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::create_dir_all(source.join(".org")).unwrap();
        std::fs::create_dir_all(source.join("docs")).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join(".permissions"), "version: 2\n").unwrap();
        std::fs::write(source.join("sub/.permissions"), "version: 2\n").unwrap();
        std::fs::write(source.join(".org/users.yaml"), "version: 2\nusers: {}\n").unwrap();
        std::fs::write(
            source.join("docs/report.permissions"),
            vec![b'x'; acl::push_policy::MAX_RIGHTS_FILE_BYTES as usize + 1024],
        )
        .unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "initial"]);
        let head1 = command(&source, &["rev-parse", "HEAD"]);

        std::fs::write(
            source.join("docs/report.permissions"),
            "changed small content\n",
        )
        .unwrap();
        command(&source, &["add", "docs/report.permissions"]);
        command(&source, &["commit", "-qm", "modify ordinary suffixed file"]);
        let head2 = command(&source, &["rev-parse", "HEAD"]);

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        let files1 = reference.permission_files_at(&head1).await.unwrap();
        let paths1: Vec<&str> = files1.iter().map(|(p, _)| p.as_str()).collect();
        assert!(paths1.contains(&".permissions"));
        assert!(paths1.contains(&"sub/.permissions"));
        assert!(paths1.contains(&".org/users.yaml"));
        assert!(!paths1.contains(&"docs/report.permissions"));

        let d1 = reference.permission_tree_digest(&head1).await.unwrap();
        let d2 = reference.permission_tree_digest(&head2).await.unwrap();
        assert_eq!(d1, d2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn all_paths_at_returns_unquoted_non_ascii_paths() {
        let root = test_repository_root("unquoted-paths");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(source.join("docs")).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("README.md"), "ascii\n").unwrap();
        std::fs::write(source.join("docs/café.txt"), "utf8\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "utf8 path"]);
        let head = command(&source, &["rev-parse", "HEAD"]);

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        let paths = reference.all_paths_at(&head).await.unwrap();
        assert!(paths.contains(&"README.md".to_string()));
        assert!(
            paths.contains(&"docs/café.txt".to_string()),
            "expected unquoted UTF-8 path in {paths:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn path_cache_retains_at_most_two_generations() {
        let root = test_repository_root("path-cache-cap");
        let source = root.join("source");
        let bare_root = root.join("reference");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);

        let mut heads = Vec::new();
        for n in 1..=3 {
            std::fs::write(source.join(format!("file-{n}.txt")), format!("{n}\n")).unwrap();
            command(&source, &["add", "-A"]);
            command(&source, &["commit", "-qm", &format!("c{n}")]);
            heads.push(command(&source, &["rev-parse", "HEAD"]));
        }

        let bare = bare_root.join("tenant/org/repo.git");
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let reference = ReferenceRepository::new(
            bare_root,
            TenantContext {
                id: "tenant".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();

        for head in &heads {
            reference.all_paths_at(head).await.unwrap();
        }
        let cache = reference.paths.lock().await;
        assert_eq!(cache.len(), heads.len());
        assert!(cache.get(&heads[0]).is_some());
        assert!(cache.get(&heads[1]).is_some());
        assert!(cache.get(&heads[2]).is_some());
        drop(cache);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn fetch_if_needed_locked_returns_fetched_head_when_remote_moves() {
        let root = test_repository_root("sync-fetched-head");
        let source = root.join("source");
        let upstream_root = root.join("upstream-ref");
        let local_root = root.join("gateway-ref");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("file.txt"), "base\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "c0"]);
        let c0 = command(&source, &["rev-parse", "HEAD"]);

        std::fs::write(source.join("file.txt"), "checked-head\n").unwrap();
        command(&source, &["commit", "-qam", "c1"]);
        let c1 = command(&source, &["rev-parse", "HEAD"]);

        command(&source, &["reset", "--hard", &c0]);
        std::fs::write(source.join("file.txt"), "rewound-concurrent-head\n").unwrap();
        command(&source, &["commit", "-qam", "c2"]);
        let c2 = command(&source, &["rev-parse", "HEAD"]);
        assert_ne!(c1, c2);

        let upstream_repo = upstream_root.join("upstream/org/repo.git");
        std::fs::create_dir_all(upstream_repo.parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                upstream_repo.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());

        let upstream = Arc::new(
            ReferenceRepository::new(
                upstream_root,
                TenantContext {
                    id: "upstream".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(upstream);
        let remote_url = format!("{}/org/repo.git", service.base_url());

        let gateway = ReferenceRepository::new(
            local_root,
            TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        // Simulate `check_head` seeing `c1` before upstream moved non-fast-forward to `c2`.
        let report = gateway
            .fetch_if_needed_locked(&remote_url, Some(&auth), &c1, "action")
            .await
            .unwrap();
        assert_eq!(report.after_hex(), c2);
        assert_eq!(gateway.read_head().await.unwrap(), c2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn reader_fetch_unblocked_and_maintenance_fifo_under_push_and_reader_load() {
        let root = test_repository_root("nonblocking-reader");
        let source = root.join("source");
        let upstream_root = root.join("upstream-ref");
        let local_root = root.join("gateway-ref");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("file.txt"), "v1\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "v1"]);
        let v1 = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join("file.txt"), "v2\n").unwrap();
        command(&source, &["commit", "-qam", "v2"]);
        let v2 = command(&source, &["rev-parse", "HEAD"]);

        let upstream_repo = upstream_root.join("upstream/org/repo.git");
        std::fs::create_dir_all(upstream_repo.parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                upstream_repo.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        command(&upstream_repo, &["update-ref", "refs/heads/main", &v1]);

        let upstream = Arc::new(
            ReferenceRepository::new(
                upstream_root,
                TenantContext {
                    id: "upstream".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(upstream);
        let remote_url = format!("{}/org/repo.git", service.base_url());

        let gateway = Arc::new(
            ReferenceRepository::new(
                local_root,
                TenantContext {
                    id: "gateway".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let push_lock = gateway.write_lock();
        let push_guard_1 = push_lock.clone().lock_owned().await;
        assert_eq!(
            gateway
                .fetch_if_needed_locked(&remote_url, Some(&auth), &v1, "action")
                .await
                .unwrap()
                .after_hex(),
            v1
        );

        let order = Arc::new(StdMutex::new(Vec::<&'static str>::new()));
        let maint_order = Arc::clone(&order);
        let maint_repo = Arc::clone(&gateway);
        let maint_task = tokio::spawn(async move {
            maint_repo.maintain().await.unwrap();
            maint_order.lock().unwrap().push("maintain");
        });
        // Give `maint_task` a tick to enqueue behind `push_guard_1` on FIFO `push_lock`.
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!maint_task.is_finished());

        let push2_order = Arc::clone(&order);
        let push2_lock = push_lock.clone();
        let push2_task = tokio::spawn(async move {
            let _push2_guard = push2_lock.lock_owned().await;
            push2_order.lock().unwrap().push("push2");
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!push2_task.is_finished());

        // Even while push1 holds `push_lock` AND `maintain()` is queued ahead of `push2`, a
        // concurrent reader's `fetch_if_needed` only takes `fetch_lock` and completes without
        // waiting on `push_lock` or queuing behind `maintain()`.
        command(&upstream_repo, &["update-ref", "refs/heads/main", &v2]);
        let reader_report = tokio::time::timeout(
            Duration::from_secs(2),
            gateway.fetch_if_needed(&remote_url, Some(&auth), &v2, "action"),
        )
        .await
        .expect("reader blocked behind push_lock or queued maintenance")
        .unwrap();
        assert_eq!(reader_report.after_hex(), v2);

        // Once push1 releases `push_lock`, `maintain()` runs strictly before `push2` (no
        // starvation under continuous pushes).
        drop(push_guard_1);
        tokio::time::timeout(Duration::from_secs(5), maint_task)
            .await
            .expect("maintenance timed out")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), push2_task)
            .await
            .expect("push2 timed out")
            .unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["maintain", "push2"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn try_fetch_if_needed_returns_none_when_fetch_lock_is_held() {
        let root = test_repository_root("try-fetch-contended");
        let source = root.join("source");
        let upstream_root = root.join("upstream-ref");
        let local_root = root.join("gateway-ref");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("file.txt"), "v1\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "v1"]);
        let v1 = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join("file.txt"), "v2\n").unwrap();
        command(&source, &["commit", "-qam", "v2"]);
        let v2 = command(&source, &["rev-parse", "HEAD"]);

        let upstream_repo = upstream_root.join("upstream/org/repo.git");
        std::fs::create_dir_all(upstream_repo.parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                upstream_repo.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        command(&upstream_repo, &["update-ref", "refs/heads/main", &v1]);

        let upstream = Arc::new(
            ReferenceRepository::new(
                upstream_root,
                TenantContext {
                    id: "upstream".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(upstream);
        let remote_url = format!("{}/org/repo.git", service.base_url());

        let gateway = ReferenceRepository::new(
            local_root,
            TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let first = gateway
            .try_fetch_if_needed(&remote_url, Some(&auth), &v1, "action")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.after_hex(), v1);

        // Simulated slow reader holding `fetch_lock`: `try_fetch_if_needed` for `v2` returns
        // `Ok(None)` immediately without waiting.
        command(&upstream_repo, &["update-ref", "refs/heads/main", &v2]);
        let fetch_guard = gateway.fetch_lock.lock().await;
        let contended = tokio::time::timeout(
            Duration::from_millis(200),
            gateway.try_fetch_if_needed(&remote_url, Some(&auth), &v2, "push"),
        )
        .await
        .expect("try_fetch_if_needed must not block")
        .unwrap();
        assert!(contended.is_none());
        drop(fetch_guard);

        let synced = gateway
            .try_fetch_if_needed(&remote_url, Some(&auth), &v2, "push")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(synced.after_hex(), v2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn fetch_snapshot_syncs_prunes_tolerates_fast_forward_and_enforces_ceiling() {
        let root = test_repository_root("snapshot-sync");
        let source = root.join("source");
        let upstream_root = root.join("upstream-ref");
        let local_root_1 = root.join("gateway-ref-1");
        let local_root_2 = root.join("gateway-ref-2");
        std::fs::create_dir_all(&source).unwrap();
        command(
            &root,
            &["init", "-q", "-b", "main", source.to_str().unwrap()],
        );
        command(&source, &["config", "user.email", "test@example.invalid"]);
        command(&source, &["config", "user.name", "test"]);
        std::fs::write(source.join("file.txt"), "v1\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "v1"]);
        let v1 = command(&source, &["rev-parse", "HEAD"]);

        command(&source, &["checkout", "-qb", "feat"]);
        std::fs::write(source.join("feat.txt"), "f1\n").unwrap();
        command(&source, &["add", "-A"]);
        command(&source, &["commit", "-qm", "f1"]);
        let f1 = command(&source, &["rev-parse", "HEAD"]);
        std::fs::write(source.join("feat.txt"), "f2\n").unwrap();
        command(&source, &["commit", "-qam", "f2"]);
        let f2 = command(&source, &["rev-parse", "HEAD"]);

        let upstream_repo = upstream_root.join("upstream/org/repo.git");
        std::fs::create_dir_all(upstream_repo.parent().unwrap()).unwrap();
        let output = std::process::Command::new("git")
            .args([
                "clone",
                "--bare",
                source.to_str().unwrap(),
                upstream_repo.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        command(&upstream_repo, &["update-ref", "refs/heads/main", &v1]);
        command(&upstream_repo, &["update-ref", "refs/heads/feat", &f1]);

        let upstream = Arc::new(
            ReferenceRepository::new(
                upstream_root,
                TenantContext {
                    id: "upstream".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
            )
            .unwrap(),
        );
        let service = ReferenceGitService::bind(0).await.unwrap();
        let auth = service.register(upstream);
        let remote_url = format!("{}/org/repo.git", service.base_url());

        let gateway = ReferenceRepository::new(
            local_root_1,
            TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        let snap1 = gateway
            .check_branches(&remote_url, Some(&auth))
            .await
            .unwrap();
        assert_eq!(
            snap1.heads,
            BTreeMap::from([("main".into(), v1.clone()), ("feat".into(), f1.clone())])
        );
        gateway
            .fetch_snapshot_if_needed(&remote_url, Some(&auth), &snap1, "action")
            .await
            .unwrap();
        assert_eq!(gateway.read_heads().await.unwrap(), snap1.heads);
        assert_eq!(gateway.branch_head("feat").await.unwrap(), f1);
        assert!(gateway.contains_commit(&f1).await.unwrap());

        // Subsequent unchanged snapshot syncs take the lock-free cached fast path even if
        // `fetch_lock` is contended.
        let held_fetch = gateway.fetch_lock.lock().await;
        let fast_report = tokio::time::timeout(
            Duration::from_millis(200),
            gateway.fetch_snapshot_if_needed(&remote_url, Some(&auth), &snap1, "action"),
        )
        .await
        .expect("unchanged snapshot sync must skip fetch_lock")
        .unwrap();
        assert!(!fast_report.changed);
        assert_eq!(fast_report.bytes, 0);
        drop(held_fetch);

        // Upstream fast-forwards `feat` to `f2` before a stale snapshot `{main: v1, feat: f1}` syncs.
        command(&upstream_repo, &["update-ref", "refs/heads/feat", &f2]);
        let gateway2 = ReferenceRepository::new(
            local_root_2,
            TenantContext {
                id: "gateway".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
        )
        .unwrap();
        gateway2
            .fetch_snapshot_if_needed(&remote_url, Some(&auth), &snap1, "action")
            .await
            .unwrap();
        assert!(gateway2.contains_commit(&f1).await.unwrap());
        assert_eq!(gateway2.branch_head("feat").await.unwrap(), f2);

        // Upstream deletes `feat`: mirror prunes `refs/heads/feat`.
        command(&upstream_repo, &["update-ref", "-d", "refs/heads/feat"]);
        let snap_after_delete = gateway
            .check_branches(&remote_url, Some(&auth))
            .await
            .unwrap();
        assert_eq!(
            snap_after_delete.heads,
            BTreeMap::from([("main".into(), v1.clone())])
        );
        gateway
            .fetch_snapshot_if_needed(&remote_url, Some(&auth), &snap_after_delete, "action")
            .await
            .unwrap();
        assert_eq!(gateway.read_heads().await.unwrap(), snap_after_delete.heads);
        assert!(gateway.branch_head("feat").await.is_err());

        // `max_branches` ceiling rejects snapshots exceeding the bound.
        let pkt = |line: &str| format!("{:04x}{line}", line.len() + 4);
        let pkt_body = format!(
            "{}{}0000",
            pkt(&format!("{v1} refs/heads/main\n")),
            pkt(&format!("{f1} refs/heads/feat\n"))
        );
        let pkt_err = parse_pktline_branch_snapshot(
            pkt_body.as_bytes(),
            "main",
            1,
            BRANCH_RESPONSE_MAX_BYTES,
        )
        .unwrap_err();
        assert!(
            pkt_err.to_string().contains("ALERT branches ceiling"),
            "{pkt_err:#}"
        );
        let ls_body = format!("{v1}\trefs/heads/main\n{f1}\trefs/heads/feat\n");
        let ls_err = parse_ls_remote_branch_snapshot(ls_body.as_bytes(), "main", 1).unwrap_err();
        assert!(
            ls_err.to_string().contains("ALERT branches ceiling"),
            "{ls_err:#}"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn branch_snapshot_ignores_unsupported_branch_names_without_breaking_tenant() {
        let a = "0123456789012345678901234567890123456789";
        let b = "abcdefabcdefabcdefabcdefabcdefabcdefabcd";
        let c = "fedcbafedcbafedcbafedcbafedcbafedcbafedc";
        let pkt_body = [
            pkt_line(format!("{a} refs/heads/main\n").as_bytes()),
            pkt_line(format!("{b} refs/heads/_deploy\n").as_bytes()),
            pkt_line(format!("{c} refs/heads/renovate/pkg@1\n").as_bytes()),
            pkt_line(format!("{b} refs/heads/feature\n").as_bytes()),
            b"0000".to_vec(),
        ]
        .concat();
        let pkt_snap = parse_branch_snapshot(&pkt_body, "main").unwrap();
        assert_eq!(
            pkt_snap.heads,
            BTreeMap::from([("main".into(), a.into()), ("feature".into(), b.into())])
        );

        let ls_body = format!(
            "{a}\trefs/heads/main\n{b}\trefs/heads/_deploy\n{c}\trefs/heads/renovate/pkg@1\n{b}\trefs/heads/feature\n"
        );
        let ls_snap =
            parse_ls_remote_branch_snapshot(ls_body.as_bytes(), "main", DEFAULT_MAX_BRANCHES)
                .unwrap();
        assert_eq!(ls_snap, pkt_snap);

        let bad_oid_pkt = [
            pkt_line(format!("{a} refs/heads/main\n").as_bytes()),
            pkt_line(b"not-an-oid refs/heads/_deploy\n".as_slice()),
            b"0000".to_vec(),
        ]
        .concat();
        assert!(parse_branch_snapshot(&bad_oid_pkt, "main").is_err());

        let bad_oid_ls = format!("{a}\trefs/heads/main\nnot-an-oid\trefs/heads/_deploy\n");
        assert!(parse_ls_remote_branch_snapshot(
            bad_oid_ls.as_bytes(),
            "main",
            DEFAULT_MAX_BRANCHES
        )
        .is_err());
    }
}
