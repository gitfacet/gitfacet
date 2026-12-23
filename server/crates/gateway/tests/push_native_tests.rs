//! Native gateway integration coverage with real in-process HTTP and local bare Git upstreams.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use gitacl_core::{
    AclStore, AuthenticatedIdentity, FacetKey, FacetStore, FreshnessDecision, FreshnessRequest,
    IdentityProvider, NeverServeReason, Oid, ProtectedResourceMetadata, RepoSession, RequestTarget,
    Resolution, TenantContext, TenantError, TenantResolver, UpstreamAccess, Verdict,
};
use gitacl_gateway::pktline::{self, Pkt};
use gitacl_gateway::{http_client, router, App, Gateway, GatewayConfig, Telemetry};
use gitfacet_engine::{periods_codec, sync::SyncOptions, EngineConfig, FacetEngine};
use ring::{digest, hmac};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "gitfacet-native-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy)]
struct TiplessTenants;

impl TenantResolver for TiplessTenants {
    fn name(&self) -> &'static str {
        "test-tipless"
    }

    async fn resolve(
        &self,
        _target: &RequestTarget<'_>,
        _identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        Err(TenantError::Unknown)
    }

    async fn upstream_denied(&self, _tenant: &TenantContext) {}

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        Ok(None)
    }
}

#[derive(Clone, Copy)]
struct SingleTestTenant {
    repo: &'static str,
    branch: &'static str,
}

const INTERNAL_SECRET: &str = "facet-test-secret";

fn internal_signature(path: &str, body: &str, timestamp: i64, nonce: &str) -> String {
    let hash = digest::digest(&digest::SHA256, body.as_bytes());
    let hex_hash = hash
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let canonical = format!("POST\n{path}\n{timestamp}\n{nonce}\n{hex_hash}");
    let key = hmac::Key::new(hmac::HMAC_SHA256, INTERNAL_SECRET.as_bytes());
    let tag = hmac::sign(&key, canonical.as_bytes());
    format!(
        "sha256={}",
        tag.as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

async fn signed_internal_post(
    address: SocketAddr,
    payload: Value,
    nonce: &str,
) -> (StatusCode, Value) {
    let path = "/internal/facet/pulls";
    let body = payload.to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let response = reqwest::Client::new()
        .post(format!("http://{address}{path}"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header(
            "x-gitfacet-signature",
            internal_signature(path, &body, timestamp, nonce),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text})),
    )
}

#[derive(Clone)]
struct BlockingTestTenant {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicUsize>,
    payloads: Arc<Mutex<Vec<Value>>>,
}

impl TenantResolver for BlockingTestTenant {
    fn name(&self) -> &'static str {
        "test-blocking"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        _identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        if target.repo_path.as_str() == "org/repo" {
            Ok(Resolution {
                tenant: TenantContext {
                    id: "default".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
                upstream: UpstreamAccess::default(),
            })
        } else {
            Err(TenantError::Unknown)
        }
    }

    async fn upstream_denied(&self, _tenant: &TenantContext) {}

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        Ok(None)
    }

    async fn notify_ci_push(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(), TenantError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.payloads
            .lock()
            .unwrap()
            .push(serde_json::from_slice(body).unwrap());
        if self.calls.load(Ordering::SeqCst) == 1 {
            self.started.notify_one();
            self.release.notified().await;
        }
        Ok(())
    }
}

impl TenantResolver for SingleTestTenant {
    fn name(&self) -> &'static str {
        "test-single"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        _identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        if target.repo_path.as_str() == self.repo {
            Ok(Resolution {
                tenant: TenantContext {
                    id: "default".into(),
                    repo: self.repo.into(),
                    branch: self.branch.into(),
                },
                upstream: UpstreamAccess::default(),
            })
        } else {
            Err(TenantError::Unknown)
        }
    }

    async fn upstream_denied(&self, _tenant: &TenantContext) {}

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        Ok(Some(Resolution {
            tenant: TenantContext {
                id: "default".into(),
                repo: self.repo.into(),
                branch: self.branch.into(),
            },
            upstream: UpstreamAccess::default(),
        }))
    }
}

#[derive(Default)]
struct ProvenanceCalls {
    recorded: Mutex<Vec<Vec<String>>>,
    rolled_back: Mutex<Vec<Vec<String>>>,
    stored: Mutex<BTreeSet<String>>,
    upstream: PathBuf,
    fail_next_branches_only: bool,
    race_main_to: Mutex<Option<String>>,
}

#[derive(Clone)]
struct ProvenanceTenant {
    calls: Arc<ProvenanceCalls>,
}

impl TenantResolver for ProvenanceTenant {
    fn name(&self) -> &'static str {
        "test-provenance"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        _identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        if target.repo_path.as_str() == "org/repo" {
            Ok(Resolution {
                tenant: TenantContext {
                    id: "default".into(),
                    repo: "org/repo".into(),
                    branch: "main".into(),
                },
                upstream: UpstreamAccess::default(),
            })
        } else {
            Err(TenantError::Unknown)
        }
    }

    async fn upstream_denied(&self, _tenant: &TenantContext) {}

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        Ok(None)
    }

    async fn record_branch_pushers(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        commits: &[String],
        _person: &str,
    ) -> Result<Vec<String>, TenantError> {
        self.calls.recorded.lock().unwrap().push(commits.to_vec());
        self.calls
            .stored
            .lock()
            .unwrap()
            .extend(commits.iter().cloned());
        if self.calls.fail_next_branches_only {
            std::fs::write(self.calls.upstream.join("fail-next-info"), b"1").unwrap();
        }
        if let Some(oid) = self.calls.race_main_to.lock().unwrap().clone() {
            std::fs::write(
                self.calls.upstream.join("next-read-race"),
                format!("refs/heads/main {oid}"),
            )
            .unwrap();
        }
        Ok(commits.to_vec())
    }

    async fn rollback_branch_pushers(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        commits: &[String],
        _person: &str,
    ) -> Result<(), TenantError> {
        self.calls
            .rolled_back
            .lock()
            .unwrap()
            .push(commits.to_vec());
        let mut stored = self.calls.stored.lock().unwrap();
        for commit in commits {
            stored.remove(commit);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct TestIdentity;

impl IdentityProvider for TestIdentity {
    fn name(&self) -> &'static str {
        "test"
    }

    async fn identify(&self, person: &str, secret: &str) -> Verdict {
        if secret == "revoked-token" {
            return Verdict::Refused("revoked-token".into());
        }
        Verdict::Person(AuthenticatedIdentity {
            person: person.to_owned(),
            external_subject: person.to_owned(),
            issuer: (secret == "bound").then(|| "https://issuer.test".to_owned()),
            email: (secret == "mail").then(|| format!("{person}@example.test")),
            machine: false,
            secret_id: None,
            ci_scope: None,
        })
    }

    async fn is_ready(&self) -> bool {
        true
    }

    fn discovery(&self, _origin: &str) -> Option<ProtectedResourceMetadata> {
        None
    }
}

fn git_cmd(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("HOME", dir)
        .args(args)
        .output()
        .unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `-c` arguments naming the author. In a clone from the gateway, the identity it records for that
/// user, so that a push keeps the commit ids; elsewhere, someone GitFacet does not know.
fn author_config(dir: &Path) -> [String; 4] {
    let remote = git_cmd(dir, &["config", "remote.origin.url"]);
    let url = String::from_utf8_lossy(&remote.stdout).into_owned();
    let user = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once(":pw@"))
        .map(|(user, _)| user);
    let (name, email) = match user {
        Some(user) => (user, format!("{user}@users.noreply.gitfacet.com")),
        None => ("Test User", "test@example.invalid".to_owned()),
    };
    [
        "-c".to_owned(),
        format!("user.name={name}"),
        "-c".to_owned(),
        format!("user.email={email}"),
    ]
}

fn commit(dir: &Path, message: &str) -> String {
    let author = author_config(dir);
    let mut args: Vec<&str> = author.iter().map(String::as_str).collect();
    args.extend(["commit", "-qm", message]);
    git(dir, &args);
    git(dir, &["rev-parse", "HEAD"])
}

fn commit_files(dir: &Path, files: &[(&str, Option<&str>)], message: &str) -> String {
    for (rel, content) in files {
        let full = dir.join(rel);
        match content {
            Some(text) => {
                if let Some(parent) = full.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&full, text).unwrap();
                git(dir, &["add", "--", rel]);
            }
            None => {
                git(dir, &["rm", "-q", "-f", "--", rel]);
            }
        }
    }
    commit(dir, message)
}

fn write_incompressible(path: &Path, size: usize, seed: u64) {
    let mut state = seed;
    let mut bytes = vec![0_u8; size];
    for byte in &mut bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *byte = state as u8;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn commit_staged(dir: &Path, message: &str) -> String {
    git(dir, &["add", "--all"]);
    commit(dir, message)
}

fn gateway_config(root: &Path, upstream_url: &str) -> GatewayConfig {
    let state = root.join("state");
    let cache = root.join("cache");
    let mut vars = BTreeMap::new();
    vars.insert("GITACL_STATE_DIR", state.to_string_lossy().into_owned());
    vars.insert("GITACL_CACHE_DIR", cache.to_string_lossy().into_owned());
    vars.insert("GITACL_UPSTREAM_URL", upstream_url.to_string());
    vars.insert("GITACL_LISTEN", "127.0.0.1:0".to_string());
    vars.insert("GITACL_PUSHES_PER_MINUTE", "1000".to_string());
    GatewayConfig::from_lookup(|name| vars.get(name).cloned()).unwrap()
}

async fn start_upstream_http(bare_repo: PathBuf) -> SocketAddr {
    async fn info_refs(State(repo): State<PathBuf>, req: Request<Body>) -> Response<Body> {
        let service = req
            .uri()
            .query()
            .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("service=")))
            .unwrap_or("");
        let subcmd = match service {
            "git-upload-pack" => "upload-pack",
            "git-receive-pack" => "receive-pack",
            _ => return Response::builder().status(404).body(Body::empty()).unwrap(),
        };
        // The provenance tests schedule a competing update before the conditional read.
        if subcmd == "upload-pack" {
            let race = repo.join("next-read-race");
            if let Ok(value) = std::fs::read_to_string(&race) {
                let (name, oid) = value.split_once(' ').unwrap();
                git(&repo, &["update-ref", name, oid]);
                std::fs::remove_file(race).unwrap();
            }
        }
        if repo.join("fail-next-info").exists() {
            std::fs::remove_file(repo.join("fail-next-info")).unwrap();
            return Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .body(Body::empty())
                .unwrap();
        }
        // A test may schedule a competing update just before the gateway's conditional
        // write. Record every write advertisement so a retry cannot pass unnoticed.
        if subcmd == "receive-pack" {
            let race = repo.join("next-race");
            if let Ok(value) = std::fs::read_to_string(&race) {
                let (name, oid) = value.split_once(' ').unwrap();
                git(&repo, &["update-ref", name, oid]);
                std::fs::remove_file(race).unwrap();
            }
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(repo.join("write-attempts"))
                .unwrap()
                .write_all(b"1")
                .unwrap();
        }
        let out = tokio::process::Command::new("git")
            .args([
                "-c",
                "http.receivepack=true",
                "-c",
                "uploadpack.allowFilter=true",
                subcmd,
                "--stateless-rpc",
                "--advertise-refs",
            ])
            .arg(&repo)
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "upstream advertise-refs {subcmd} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut body = Vec::new();
        pktline::push_data(&mut body, format!("# service={service}\n").as_bytes());
        pktline::push_flush(&mut body);
        body.extend_from_slice(&out.stdout);
        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                format!("application/x-{service}-advertisement"),
            )
            .body(Body::from(body))
            .unwrap()
    }

    async fn rpc_post(
        State(repo): State<PathBuf>,
        service: &'static str,
        subcmd: &'static str,
        req: Request<Body>,
    ) -> Response<Body> {
        let (parts, body) = req.into_parts();
        let encoding = parts
            .headers
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let raw = axum::body::to_bytes(body, 64 << 20).await.unwrap();
        let plain = pktline::decode_body(&raw, encoding.as_deref(), 64 << 20).unwrap();
        let mut child = tokio::process::Command::new("git")
            .args([
                "-c",
                "http.receivepack=true",
                "-c",
                "uploadpack.allowFilter=true",
                subcmd,
                "--stateless-rpc",
            ])
            .arg(&repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        tokio::spawn(async move {
            let _ = stdin.write_all(&plain).await;
        });
        let out = child.wait_with_output().await.unwrap();
        assert!(
            out.status.success(),
            "upstream {subcmd} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                format!("application/x-{service}-result"),
            )
            .body(Body::from(out.stdout))
            .unwrap()
    }

    let app = Router::new()
        .route("/org/repo.git/info/refs", get(info_refs))
        .route(
            "/org/repo.git/git-upload-pack",
            post(|s, req| rpc_post(s, "git-upload-pack", "upload-pack", req)),
        )
        .route(
            "/org/repo.git/git-receive-pack",
            post(|s, req| rpc_post(s, "git-receive-pack", "receive-pack", req)),
        )
        .with_state(bare_repo);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

type TestGateway = (
    SocketAddr,
    Arc<
        App<
            SingleTestTenant,
            TestIdentity,
            gitfacet_engine::policy_store::NativePolicyStore,
            FacetEngine,
        >,
    >,
    FacetEngine,
);

async fn start_gateway(root: &Path, upstream_url: &str) -> TestGateway {
    let cfg = gateway_config(root, upstream_url);
    start_gateway_with_config(cfg).await
}

async fn start_gateway_with_config(cfg: GatewayConfig) -> TestGateway {
    start_gateway_with_engine(cfg, EngineConfig::default()).await
}

async fn start_gateway_with_engine(cfg: GatewayConfig, engine_config: EngineConfig) -> TestGateway {
    cfg.prepare_state_dir().unwrap();
    let upstream_url = cfg.upstream_url.clone();
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..engine_config
    });
    let policy = facets
        .policy_store(Some(upstream_url), SyncOptions::default())
        .with_max_branches(cfg.max_branches);
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: SingleTestTenant {
            repo: "org/repo",
            branch: "main",
        },
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets: facets.clone(),
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new("facet-test-secret")),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app_serving = app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app_serving)).await.unwrap() });
    (addr, app, facets)
}

async fn start_provenance_gateway(
    cfg: GatewayConfig,
    tenants: ProvenanceTenant,
) -> (
    SocketAddr,
    Arc<
        App<
            ProvenanceTenant,
            TestIdentity,
            gitfacet_engine::policy_store::NativePolicyStore,
            FacetEngine,
        >,
    >,
) {
    cfg.prepare_state_dir().unwrap();
    let upstream_url = cfg.upstream_url.clone();
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy = facets
        .policy_store(Some(upstream_url), SyncOptions::default())
        .with_max_branches(cfg.max_branches);
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants,
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets,
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new("facet-test-secret")),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app_serving = app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app_serving)).await.unwrap() });
    (addr, app)
}

async fn start_blocking_gateway(
    cfg: GatewayConfig,
    tenants: BlockingTestTenant,
) -> (
    SocketAddr,
    Arc<
        App<
            BlockingTestTenant,
            TestIdentity,
            gitfacet_engine::policy_store::NativePolicyStore,
            FacetEngine,
        >,
    >,
    FacetEngine,
) {
    cfg.prepare_state_dir().unwrap();
    let upstream_url = cfg.upstream_url.clone();
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy = facets
        .policy_store(Some(upstream_url), SyncOptions::default())
        .with_max_branches(cfg.max_branches);
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants,
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets: facets.clone(),
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new("facet-test-secret")),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app_serving = app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app_serving)).await.unwrap() });
    (addr, app, facets)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_facet_damaged_before_a_restart_is_rebuilt_before_it_is_served() {
    let root = TempDir::new("restart-damaged-facet");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream = format!("http://{}", start_upstream_http(bare).await);
    let read = |addr: SocketAddr| {
        let url = format!("http://alice:pw@{addr}/org/repo.git");
        git(root.path(), &["ls-remote", &url, "refs/heads/main"])
    };
    let (addr, _app, _facets) = start_gateway(root.path(), &upstream).await;
    let served = read(addr);

    let facets = root.path().join("cache/default/org/repo/facets.git");
    let mapping = git(
        &facets,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/facets-meta/*/m2f",
        ],
    );
    let intact = git(&facets, &["rev-parse", &mapping]);
    let head = git(
        &facets,
        &["for-each-ref", "--format=%(objectname)", "refs/namespaces"],
    );
    git(&facets, &["update-ref", &mapping, &head]);

    let (addr, _app, _facets) = start_gateway(root.path(), &upstream).await;
    assert_eq!(read(addr), served);
    assert_eq!(git(&facets, &["rev-parse", &mapping]), intact);
}

/// A restarted gateway knows no facet until someone reads it, so the push below cannot fence bob's.
/// His next read and his next push must still follow the rules it brought.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revocation_pushed_after_a_restart_applies_to_a_facet_not_read_since() {
    let root = TempDir::new("restart-revocation");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream = format!("http://{}", start_upstream_http(bare.clone()).await);
    let clone = |addr: SocketAddr, user: &str| {
        let work = root.path().join(format!("{user}-work"));
        let url = format!("http://{user}:pw@{addr}/org/repo.git");
        git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]);
        work
    };
    let (addr, _app, _facets) = start_gateway(root.path(), &upstream).await;
    let alice_work = clone(addr, "alice");
    let bob_work = clone(addr, "bob");
    let bob_tip = git(&bob_work, &["rev-parse", "HEAD"]);
    assert!(bob_work.join("secret/flag.txt").exists());
    let bob_request = |addr: SocketAddr, path: &str, body: Option<String>| {
        let http = reqwest::Client::new();
        let url = format!("http://{addr}/org/repo.git/{path}");
        let request = match body {
            None => http.get(url),
            Some(body) => http
                .post(url)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-upload-pack-request",
                )
                .body(body),
        };
        request
            .header(header::AUTHORIZATION, basic_auth("bob", "pw"))
            .send()
    };
    let fetch_old_tip = format!("0032want {bob_tip}\n00000009done\n");
    let served = bob_request(addr, "git-upload-pack", Some(fetch_old_tip.clone()))
        .await
        .unwrap();
    assert_eq!(served.status(), StatusCode::OK);

    let (addr, _app, _facets) = start_gateway(root.path(), &upstream).await;
    let admin_work = clone(addr, "admin");
    commit_files(
        &admin_work,
        &[
            (
                "secret/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n"),
            ),
            ("secret/flag.txt", Some("top secret v2\n")),
        ],
        "revoke bob",
    );
    commit_files(
        &admin_work,
        &[("public/readme.txt", Some("public v3\n"))],
        "public v3",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    let head = git(&bare, &["rev-parse", "refs/heads/main"]);
    assert_eq!(head, git(&admin_work, &["rev-parse", "HEAD"]));

    let advertised = bob_request(addr, "info/refs?service=git-upload-pack", None)
        .await
        .unwrap();
    assert_eq!(advertised.status(), StatusCode::FORBIDDEN);
    let fetched = bob_request(addr, "git-upload-pack", Some(fetch_old_tip))
        .await
        .unwrap();
    let status = fetched.status();
    let body = fetched.bytes().await.unwrap();
    assert!(
        !body.windows(4).any(|bytes| bytes == b"PACK"),
        "{status}: bob still got a pack"
    );
    commit_files(
        &bob_work,
        &[("secret/flag.txt", Some("written by bob\n"))],
        "bob after the revocation",
    );
    let url = format!("http://bob:pw@{addr}/org/repo.git");
    let pushed = git_cmd(&bob_work, &["push", "-q", &url, "HEAD:refs/heads/main"]);
    assert!(!pushed.status.success());
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), head);

    let url = format!("http://alice:pw@{addr}/org/repo.git");
    git(&alice_work, &["pull", "-q", &url, "main"]);
    let readme = std::fs::read_to_string(alice_work.join("public/readme.txt")).unwrap();
    assert_eq!(readme, "public v3\n");
}

/// The real gateway push path must release its repository lock before CI dispatch blocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_push_releases_real_repository_lock_before_blocked_ci_dispatch() {
    let root = TempDir::new("push-ci-lock");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let payloads = Arc::new(Mutex::new(Vec::new()));
    let tenants = BlockingTestTenant {
        started: started.clone(),
        release: release.clone(),
        calls: calls.clone(),
        payloads: payloads.clone(),
    };
    let (gw_addr, _app, _facets) =
        start_blocking_gateway(gateway_config(root.path(), &upstream_url), tenants).await;
    let first_work = root.path().join("first-work");
    let second_work = root.path().join("second-work");
    let gateway_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    git(
        root.path(),
        &["clone", "-q", &gateway_url, first_work.to_str().unwrap()],
    );
    git(
        root.path(),
        &["clone", "-q", &gateway_url, second_work.to_str().unwrap()],
    );
    commit_files(
        &first_work,
        &[(
            "public/first.txt",
            Some(
                "first
",
            ),
        )],
        "first push",
    );
    commit_files(
        &second_work,
        &[(
            "public/second.txt",
            Some(
                "second
",
            ),
        )],
        "second push",
    );

    let first_url = gateway_url.clone();
    let first = tokio::task::spawn_blocking(move || {
        git_cmd(
            &first_work,
            &["push", "-q", &first_url, "HEAD:refs/heads/main"],
        )
    });
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("first push must reach the blocking CI notification");

    // Rebase the second commit onto the first upstream write while its CI dispatch is blocked.
    git(&second_work, &["fetch", "-q", &gateway_url, "main"]);
    git(
        &second_work,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "rebase",
            "-q",
            "FETCH_HEAD",
        ],
    );
    let second_url = gateway_url.clone();
    let second = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::task::spawn_blocking(move || {
            git_cmd(
                &second_work,
                &["push", "-q", &second_url, "HEAD:refs/heads/main"],
            )
        }),
    )
    .await
    .expect("second push must not queue behind CI")
    .unwrap();
    assert!(second.status.success(), "second push failed: {second:?}");

    release.notify_one();
    let first = first.await.unwrap();
    assert!(first.status.success(), "first push failed: {first:?}");
    assert!(calls.load(Ordering::SeqCst) >= 2);
    let payloads = payloads.lock().unwrap();
    assert!(payloads.iter().any(|payload| {
        payload["trigger_event"] == "push:main"
            && payload["ref"] == "main"
            && payload["head_sha"]
                .as_str()
                .is_some_and(|sha| sha.len() == 40)
            && payload["changed_paths"]
                .as_array()
                .is_some_and(|paths| paths.iter().any(|path| path == "public/first.txt"))
            && payload["unmerged_commits"].as_array().is_some()
            && payload["permissions_changed"] == false
    }));
}

/// The merged-pull path releases the real repository lock before CI dispatch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_merge_pull_releases_real_repository_lock_before_blocked_ci_dispatch() {
    let root = TempDir::new("merge-ci-lock");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let seed = root.path().join("seed");
    let source_tip = commit_files(&seed, &[("public/pull.txt", Some("pull\n"))], "pull source");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let payloads = Arc::new(Mutex::new(Vec::new()));
    let tenants = BlockingTestTenant {
        started: started.clone(),
        release: release.clone(),
        calls: calls.clone(),
        payloads: payloads.clone(),
    };
    let (address, app, _) =
        start_blocking_gateway(gateway_config(root.path(), &upstream_url), tenants).await;
    let caller = json!({"sub":"user_admin","emails":["admin@example.test"]});
    let current = json!({"repo_path":"org/repo","caller":caller,"items":[{"source":"topic","target":"main"}]});
    let (status, current_value) =
        signed_internal_post(address, current, "merge-lock-current-001").await;
    assert_eq!(status, StatusCode::OK, "{current_value}");
    let evidence = current_value[0]["evidence"].clone();
    let prepared = json!({"repo_path":"org/repo","caller":{"sub":"user_admin","emails":["admin@example.test"]},"items":[{"source":"topic","target":"main","expected":evidence,"strategy":"squash"}]});
    let (status, prepared_value) =
        signed_internal_post(address, prepared.clone(), "merge-lock-prep-001").await;
    assert_eq!(status, StatusCode::OK, "{prepared_value}");
    let publish = json!({"repo_path":"org/repo","caller":{"sub":"user_admin","emails":["admin@example.test"]},"items":[{"source":"topic","target":"main","expected":prepared["items"][0]["expected"],"strategy":"squash","publish":prepared_value[0]["intended"]}]});
    let request = tokio::spawn(signed_internal_post(address, publish, "merge-lock-pub-001"));
    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("merged pull must reach blocked CI notification");
    let session = RepoSession::native(
        TenantContext {
            id: "default".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        UpstreamAccess::default(),
        upstream_url,
    );
    let guard = tokio::time::timeout(
        Duration::from_secs(1),
        app.gw.policy.push_lock(&session).lock_owned(),
    )
    .await
    .expect("repository lock must be free while merged-pull CI is blocked");
    drop(guard);
    release.notify_one();
    let (status, result) = request.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result[0]["outcome"], "merged");
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/topic"]), source_tip);
    let payloads = payloads.lock().unwrap();
    assert!(payloads
        .iter()
        .any(|payload| payload["trigger_event"] == "push:main"
            && payload["ref"] == "main"
            && payload["head_sha"]
                .as_str()
                .is_some_and(|sha| sha.len() == 40)
            && payload["changed_paths"]
                .as_array()
                .is_some_and(|paths| paths.iter().any(|path| path == "public/pull.txt"))
            && payload["permissions_changed"] == false));
}

/// Shared real-upstream fixture for the facet read integration tests.
pub struct FacetFixture {
    pub address: SocketAddr,
    _root: TempDir,
}

/// Starts the same local bare-Git upstream and native gateway used by the push integration tests.
pub async fn facet_fixture() -> FacetFixture {
    let root = TempDir::new("facet-read");
    let (_seed, bare, _tip, _head) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare).await;
    let (address, _app, _facets) =
        start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    FacetFixture {
        address,
        _root: root,
    }
}

fn seed_fixture_upstream(root: &Path) -> (PathBuf, PathBuf, String, String) {
    let seed = root.join("seed");
    let bare = root.join("upstream.git");
    std::fs::create_dir_all(&seed).unwrap();
    git(root, &["init", "-q", "-b", "main", seed.to_str().unwrap()]);
    let c1 = commit_files(
        &seed,
        &[
            (
                ".org/users.yaml",
                Some("version: 2\nusers:\n  admin:\n    admin: true\n    email: admin@example.test\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n"),
            ),
            (
                ".permissions",
                Some("version: 2\ngrants:\n  \"admin\": admin\n"),
            ),
            (
                "public/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"alice\": write\n"),
            ),
            (
                "public/subsecret/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n"),
            ),
            (
                "secret/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"bob\": write\n"),
            ),
            ("public/readme.txt", Some("public v1\n")),
            ("public/subsecret/inner.txt", Some("nested secret v1\n")),
            ("secret/flag.txt", Some("top secret v1\n")),
        ],
        "initial commit",
    );
    let c2 = commit_files(
        &seed,
        &[("public/readme.txt", Some("public v2\n"))],
        "public v2",
    );
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let bare_head = git(&bare, &["rev-parse", "refs/heads/main"]);
    let _ = c1;
    (seed, bare, c2, bare_head)
}

fn seed_narrowing_fixture_upstream(root: &Path) -> (PathBuf, PathBuf) {
    let seed = root.join("narrowing-seed");
    let bare = root.join("narrowing-upstream.git");
    std::fs::create_dir_all(&seed).unwrap();
    git(root, &["init", "-q", "-b", "main", seed.to_str().unwrap()]);
    commit_files(
        &seed,
        &[
            (
                ".org/users.yaml",
                Some(
                    "version: 2\nusers:\n  admin:\n    admin: true\n    email: admin@example.test\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n",
                ),
            ),
            (".permissions", Some("version: 2\ngrants:\n  \"admin\": admin\n")),
            (
                "public/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"alice\": write\n  \"bob\": write\n"),
            ),
            (
                "secret/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"bob\": write\n"),
            ),
            ("public/shared.txt", Some("shared original\n")),
            ("public/note.txt", Some("note original\n")),
            ("secret/flag.txt", Some("secret original\n")),
        ],
        "narrowing fixture",
    );
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    (seed, bare)
}

fn basic_auth(user: &str, password: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
    format!("Basic {encoded}")
}

// Keep callsites enabled across parallel tests. Each current-thread runtime
// captures only its own events, including those from its spawned HTTP server.
mod log_capture {
    use std::cell::RefCell;
    use std::io::{self, Write};
    use std::sync::Once;

    thread_local! {
        static OUTPUT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    }

    struct ThreadWriter;

    impl Write for ThreadWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            OUTPUT.with_borrow_mut(|out| {
                if let Some(buf) = out {
                    buf.extend_from_slice(data);
                }
            });
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub(super) struct CaptureGuard;

    impl CaptureGuard {
        pub(super) fn start() -> Self {
            static GLOBAL: Once = Once::new();
            GLOBAL.call_once(|| {
                let subscriber = tracing_subscriber::fmt()
                    .with_env_filter("gitacl_gateway=trace,gitfacet::audit=info")
                    .without_time()
                    .with_ansi(false)
                    .with_writer(|| ThreadWriter)
                    .finish();
                tracing::subscriber::set_global_default(subscriber).unwrap();
            });
            assert!(OUTPUT.replace(Some(Vec::new())).is_none());
            Self
        }

        pub(super) fn take(&self) -> String {
            String::from_utf8(OUTPUT.replace(Some(Vec::new())).unwrap()).unwrap()
        }
    }

    impl Drop for CaptureGuard {
        fn drop(&mut self) {
            OUTPUT.take();
        }
    }
}

fn facet_branch_refs(root: &Path, output: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            facet_branch_refs(&path, output);
        } else if path.file_name().is_some_and(|name| name == "main")
            && path
                .components()
                .any(|component| component.as_os_str() == "refs")
            && path
                .to_string_lossy()
                .contains("refs/namespaces/facets/refs/namespaces")
        {
            output.push(path);
        }
    }
}

async fn direct_receive_advertise(
    app: Arc<
        App<
            SingleTestTenant,
            TestIdentity,
            gitfacet_engine::policy_store::NativePolicyStore,
            FacetEngine,
        >,
    >,
    user: &str,
) -> (StatusCode, Vec<u8>) {
    let request = Request::builder()
        .method("GET")
        .uri("/org/repo.git/info/refs?service=git-receive-pack")
        .header(header::AUTHORIZATION, basic_auth(user, "pw"))
        .body(Body::empty())
        .unwrap();
    let response = router(app).oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, body)
}

#[tokio::test(flavor = "current_thread")]
async fn receive_advertise_logs_freshness_failure_after_corrupt_facet_ref() {
    let root = TempDir::new("advertise-corrupt-ref");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare).await;
    let (_, app, _) = start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    let logs = log_capture::CaptureGuard::start();

    let (status, _) = direct_receive_advertise(app.clone(), "alice").await;
    assert_eq!(status, StatusCode::OK);

    let session = RepoSession::native(
        TenantContext {
            id: "default".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        UpstreamAccess::default(),
        format!("http://{upstream_addr}"),
    );
    let facets = app
        .gw
        .facets
        .facets_repo_path(&session.cache_key())
        .await
        .unwrap();
    let mut refs = Vec::new();
    facet_branch_refs(&facets, &mut refs);
    assert!(
        !refs.is_empty(),
        "the successful advertisement must materialize a facet ref"
    );
    for reference in refs {
        std::fs::write(reference, b"not-an-object-id\n").unwrap();
    }

    logs.take();
    let (status, body) = direct_receive_advertise(app, "alice").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, b"git-acl: access rules unavailable\n");
    let output = logs.take();
    let errors: Vec<_> = output
        .lines()
        .filter(|line| line.contains("step=\"freshness\""))
        .collect();
    assert_eq!(errors.len(), 1, "{output}");
    assert!(
        errors[0].contains("ERROR")
            && errors[0].contains("error_kind=\"facet_engine_failure\"")
            && errors[0].contains("engine_error=facet metadata is corrupt"),
        "{output}"
    );
    for marker in [
        "alice",
        "org/repo",
        "main",
        "secret/flag.txt",
        "facets.git",
        "/tmp/",
    ] {
        assert!(
            !output.contains(marker),
            "sensitive marker {marker:?} leaked: {output}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn receive_advertise_logs_hashed_user_for_empty_view() {
    let root = TempDir::new("advertise-empty-view");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    commit_files(
        &seed,
        &[(
            ".org/users.yaml",
            Some("version: 2\nusers:\n  admin:\n    admin: true\n    email: admin@example.test\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n  member:\n    email: member@example.test\n"),
        )],
        "list member",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
    let upstream_addr = start_upstream_http(bare).await;
    let (_gw_addr, app, _) = start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    let logs = log_capture::CaptureGuard::start();

    let (status, body) = direct_receive_advertise(app, "member").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, b"git-acl: no access to this repository\n");
    let output = logs.take();
    let user_id = format!("user_id={}", gitacl_gateway::log_id("member"));
    assert!(
        output.lines().any(|line| line.contains("INFO")
            && line.contains("error_kind=\"empty_view\"")
            && line.contains("step=\"empty_view\"")
            && line.contains(&user_id)),
        "{output}"
    );
    for marker in [
        "member",
        "org/repo",
        "main",
        "secret/flag.txt",
        "facets.git",
        "/tmp/",
    ] {
        assert!(
            !output.contains(marker),
            "sensitive marker {marker:?} leaked: {output}"
        );
    }
}

fn assert_exact_fast_forward_line(text: &str, branch: &str) {
    let expected = format!(
        "git-acl: denied: refs/heads/{branch}: fast-forward: run gfct sync and push again (shallow clone: git pull --rebase)"
    );
    assert!(
        text.lines()
            .map(|line| { line.strip_prefix("remote: ").unwrap_or(line).trim_end() })
            .any(|line| line == expected),
        "expected exact fast-forward refusal for {branch}, got: {text}"
    );
}

fn upload_want_body(oid: &str) -> Vec<u8> {
    let mut body = Vec::new();
    pktline::push_data(&mut body, format!("want {oid} no-progress\n").as_bytes());
    pktline::push_flush(&mut body);
    pktline::push_data(&mut body, b"done\n");
    body
}

#[test]
fn upload_advertisement_is_v0_and_lists_only_materialized_tips() {
    let body = pktline::build_upload_advertisement(
        "main",
        "multi_ack_detailed side-band-64k filter",
        &[("main", Some("1111111111111111111111111111111111111111"))],
        &[],
    );
    let packets = pktline::parse(&body).expect("valid advertisement");
    assert!(packets.iter().any(|packet| matches!(packet, Pkt::Flush)));
    assert!(std::str::from_utf8(&body)
        .unwrap()
        .contains("refs/heads/main"));
    assert!(!std::str::from_utf8(&body)
        .unwrap()
        .contains("allow-any-sha1-in-want"));
}

#[test]
fn upload_request_parser_keeps_multiple_wants_for_staged_validation() {
    let first = "1111111111111111111111111111111111111111";
    let second = "2222222222222222222222222222222222222222";
    let body = format!("0032want {first}\n0032want {second}\n0000");
    match pktline::parse_upload_request(body.as_bytes()).expect("valid v0 request") {
        pktline::UploadRequest::V0 { wants } => assert_eq!(wants, vec![first, second]),
        pktline::UploadRequest::V2 => panic!("protocol v2 is refused"),
    }
}

#[tokio::test]
async fn multi_tenant_probe_is_ready_over_in_process_http() {
    let root = TempDir::new("ready");
    let facets = FacetEngine::new(EngineConfig {
        cache_root: root.path().join("cache"),
        ..Default::default()
    });
    let policy = facets
        .policy_store(None, SyncOptions::default())
        .local_only();
    let cfg = gateway_config(root.path(), "http://127.0.0.1:9");
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: TiplessTenants,
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets,
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: None,
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let response = reqwest::Client::new()
        .get(format!("http://{address}/ready"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_clone_depth_partial_multi_want_and_triple_barrier() {
    let root = TempDir::new("read-barrier");
    let (_seed, bare, hidden_upstream_oid, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let bob_url = format!("http://bob:pw@{gw_addr}/org/repo.git");

    // 1. Full clone as alice: visible files present, hidden secrets and nested .permissions absent.
    let alice_full = root.path().join("alice-full");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            alice_full.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(alice_full.join("public/readme.txt")).unwrap(),
        "public v2\n"
    );
    assert!(!alice_full.join("secret").exists());
    assert!(!alice_full.join("public/subsecret").exists());
    let log_stat = git(&alice_full, &["log", "--all", "--name-only", "--format="]);
    assert!(!log_stat.contains("secret/flag.txt"));
    assert!(!log_stat.contains("subsecret/inner.txt"));

    // 2. Shallow (--depth=1) and partial (--filter=blob:none) clones both succeed.
    let alice_depth = root.path().join("alice-depth");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice_depth.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(alice_depth.join("public/readme.txt")).unwrap(),
        "public v2\n"
    );
    let alice_partial = root.path().join("alice-partial");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "-b",
            "main",
            &alice_url,
            alice_partial.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(alice_partial.join("public/readme.txt")).unwrap(),
        "public v2\n"
    );

    // 3. Clone as bob so bob's facet tip exists in facets.git.
    let bob_clone = root.path().join("bob-clone");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &bob_url,
            bob_clone.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(bob_clone.join("secret/flag.txt")).unwrap(),
        "top secret v1\n"
    );
    assert!(!bob_clone.join("public/readme.txt").exists());
    let bob_tip = git(&bob_clone, &["rev-parse", "HEAD"]);
    let alice_ancestor = git(&alice_full, &["rev-parse", "HEAD~1"]);

    // 4. Triple barrier rejects hidden upstream OID, alice's ancestor OID, and bob's facet tip.
    let http = reqwest::Client::new();
    for forbidden_oid in [&hidden_upstream_oid, &alice_ancestor, &bob_tip] {
        let resp = http
            .post(format!("http://{gw_addr}/org/repo.git/git-upload-pack"))
            .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
            .body(upload_want_body(forbidden_oid))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for unadvertised oid {forbidden_oid}"
        );
    }

    // 5. The gateway advertises and serves only the configured default branch.
    let advertised = git(root.path(), &["ls-remote", &alice_url]);
    assert!(advertised.contains("refs/heads/main"));
    assert!(!advertised.contains("refs/heads/dev"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_push_ff_invisible_advance_hidden_subtree_and_revocation_fence() {
    let root = TempDir::new("push-e2e");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, app, facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let admin_url = format!("http://admin:pw@{gw_addr}/org/repo.git");

    let alice_work = root.path().join("alice-work");
    let alice_stale = root.path().join("alice-stale");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            alice_work.to_str().unwrap(),
        ],
    );
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            alice_stale.to_str().unwrap(),
        ],
    );

    // Resolve alice's current FacetKey before any revocation happens.
    let session = RepoSession::native(
        TenantContext {
            id: "default".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        UpstreamAccess::default(),
        upstream_url.clone(),
    );
    let init_head = app.gw.policy.head(&session).await.unwrap();
    let alice_native = app
        .gw
        .policy
        .view_native_at(&session, &init_head, "alice")
        .await
        .unwrap()
        .unwrap();
    let alice_periods = periods_codec::from_native_view(&alice_native, |c| Oid::from_hex(c).ok());
    let alice_key = FacetKey {
        repo: session.cache_key(),
        filter_hash: alice_periods.filter_hash,
    };

    // 1. Normal fast-forward push by alice advances upstream and preserves hidden paths.
    commit_files(
        &alice_work,
        &[("public/readme.txt", Some("public v3\n"))],
        "alice ff push",
    );
    git(
        &alice_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/readme.txt"]),
        "public v3"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:secret/flag.txt"]),
        "top secret v1"
    );
    assert_eq!(
        git(
            &bare,
            &["show", "refs/heads/main:public/subsecret/inner.txt"]
        ),
        "nested secret v1"
    );

    // 2. Stale cmd.old push is rejected cleanly.
    commit_files(
        &alice_stale,
        &[("public/readme.txt", Some("stale overwrite\n"))],
        "stale push",
    );
    // Force only bypasses Git's client-side stale-advertisement preflight so this test reaches
    // the gateway's fixed Code::FastForward refusal.
    let stale_out = git_cmd(
        &alice_stale,
        &["push", "--force", "origin", "HEAD:refs/heads/main"],
    );
    let stale_text = String::from_utf8_lossy(&stale_out.stderr);
    assert!(
        !stale_out.status.success(),
        "stale cmd.old push must be rejected"
    );
    assert_exact_fast_forward_line(&stale_text, "main");

    // 3. Invisible advance directly on upstream touching only secret/flag.txt: alice pushes
    // without pulling, and upstream keeps the invisible commit's change.
    git(
        &seed,
        &["pull", "--ff-only", "-q", bare.to_str().unwrap(), "main"],
    );
    commit_files(
        &seed,
        &[("secret/flag.txt", Some("top secret v2\n"))],
        "invisible advance",
    );
    git(
        &seed,
        &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
    );

    commit_files(
        &alice_work,
        &[("public/readme.txt", Some("public v4\n"))],
        "push after invisible advance",
    );
    git(
        &alice_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/readme.txt"]),
        "public v4"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:secret/flag.txt"]),
        "top secret v2"
    );

    // 4. Hidden subfolder preservation: alice deletes every visible file under public/,
    // and upstream MUST still preserve public/subsecret/inner.txt.
    commit_files(
        &alice_work,
        &[("public/readme.txt", None)],
        "remove visible public file",
    );
    git(
        &alice_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(
            &bare,
            &["show", "refs/heads/main:public/subsecret/inner.txt"]
        ),
        "nested secret v1"
    );

    // 5. Unauthorized path modification is refused without moving upstream.
    let before_refused = git(&bare, &["rev-parse", "refs/heads/main"]);
    commit_files(
        &alice_work,
        &[("secret/hack.txt", Some("intrusion\n"))],
        "unauthorized write",
    );
    let unauth_out = git_cmd(&alice_work, &["push", "origin", "HEAD:refs/heads/main"]);
    assert!(!unauth_out.status.success());
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/main"]),
        before_refused
    );

    // 6. Admin revokes alice's permissions via push: revocation fence is armed on alice's old
    // FacetKey and alice gets 403 on subsequent info/refs.
    let admin_work = root.path().join("admin-work");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &admin_url,
            admin_work.to_str().unwrap(),
        ],
    );
    commit_files(
        &admin_work,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n"),
        )],
        "revoke alice",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );

    let head_after_revoke = app.gw.policy.head(&session).await.unwrap();
    let stale_check = facets
        .freshness(FreshnessRequest {
            key: alice_key,
            branch: "main".into(),
            remote_head: Oid::from_hex(&head_after_revoke).unwrap(),
            periods: alice_periods,
            allow_content_lag: false,
        })
        .await
        .unwrap();
    assert_eq!(
        stale_check,
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::FenceArmed,
            requires_rebuild: false,
        },
        "stale alice FacetKey must stay fenced after revocation push"
    );

    let partial_adv = reqwest::Client::new()
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-upload-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(partial_adv.status(), StatusCode::FORBIDDEN);

    // Re-granting alice on main advances main past the revoked head and clears the fence.
    commit_files(
        &admin_work,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"alice\": write\n"),
        )],
        "re-grant alice on main",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    let regranted_adv = reqwest::Client::new()
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-upload-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(regranted_adv.status(), StatusCode::OK);
    let regranted_body = regranted_adv.text().await.unwrap();
    assert!(
        regranted_body.contains("refs/heads/main"),
        "alice must regain main immediately after re-grant"
    );
    assert!(!regranted_body.contains("refs/heads/dev"));

    // A rewritten push from the pre-revocation checkout receives the same opaque refusal after
    // access is restored. The caller must sync before attempting another push.
    git(
        &alice_stale,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--amend",
            "-q",
            "-m",
            "post-revocation rewrite",
        ],
    );
    let post_revocation = git_cmd(
        &alice_stale,
        &["push", "--force", "origin", "HEAD:refs/heads/main"],
    );
    let post_revocation_text = String::from_utf8_lossy(&post_revocation.stderr);
    assert!(!post_revocation.status.success());
    assert_exact_fast_forward_line(&post_revocation_text, "main");

    // Revoke alice again on main so alice has no remaining access.
    commit_files(
        &admin_work,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n"),
        )],
        "re-revoke alice on main",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );

    let denied_resp = reqwest::Client::new()
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-upload-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_linear_client_push_above_a_projected_merge_succeeds() {
    let root = TempDir::new("push-above-merge");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());

    git(&seed, &["checkout", "-b", "side"]);
    commit_files(&seed, &[("public/side.txt", Some("side\n"))], "side");
    git(&seed, &["checkout", "main"]);
    commit_files(&seed, &[("public/main.txt", Some("main\n"))], "main");
    git(
        &seed,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "merge",
            "--no-ff",
            "-m",
            "merge side",
            "side",
        ],
    );
    git(
        &seed,
        &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
    );

    let upstream_addr = start_upstream_http(bare.clone()).await;
    let (gw_addr, _app, _facets) =
        start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let client = root.path().join("client");
    git(
        root.path(),
        &["clone", "-q", &alice_url, client.to_str().unwrap()],
    );
    commit_files(
        &client,
        &[("public/client.txt", Some("client\n"))],
        "client",
    );
    let pushed = git_cmd(&client, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    assert!(
        pushed.status.success(),
        "linear push above merge failed: {}",
        String::from_utf8_lossy(&pushed.stderr)
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/client.txt"]),
        "client"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_push_rejects_hidden_blob_graft_without_blob_in_pack() {
    let root = TempDir::new("hidden-graft");
    let (_seed, bare, hidden_blob, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let alice_work = root.path().join("alice-graft");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            alice_work.to_str().unwrap(),
        ],
    );
    let old_tip = git(&alice_work, &["rev-parse", "HEAD"]);
    let bare_before = git(&bare, &["rev-parse", "refs/heads/main"]);

    git(
        &alice_work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{hidden_blob},public/stolen.txt"),
        ],
    );
    let tree = git(&alice_work, &["write-tree", "--missing-ok"]);
    let bad_commit = git(
        &alice_work,
        &[
            "-c",
            "user.name=Alice",
            "-c",
            "user.email=alice@example.test",
            "commit-tree",
            &tree,
            "-p",
            &old_tip,
            "-m",
            "graft hidden",
        ],
    );
    let public_tree = git(&alice_work, &["rev-parse", &format!("{tree}:public")]);

    let mut pack_child = std::process::Command::new("git")
        .current_dir(&alice_work)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["pack-objects", "--stdout", "-q"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let stdin = pack_child.stdin.as_mut().unwrap();
        writeln!(stdin, "{bad_commit}\n{tree}\n{public_tree}").unwrap();
    }
    let pack_out = pack_child.wait_with_output().unwrap();
    assert!(
        pack_out.status.success(),
        "pack-objects failed: {}",
        String::from_utf8_lossy(&pack_out.stderr)
    );

    let mut req_body = Vec::new();
    let cmd = format!("{old_tip} {bad_commit} refs/heads/main\0 report-status\n");
    pktline::push_data(&mut req_body, cmd.as_bytes());
    pktline::push_flush(&mut req_body);
    req_body.extend_from_slice(&pack_out.stdout);

    let client = reqwest::Client::new();
    let adv = client
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-receive-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(adv.status(), StatusCode::OK);

    let resp = client
        .post(format!("http://{gw_addr}/org/repo.git/git-receive-pack"))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .header(
            header::CONTENT_TYPE,
            "application/x-git-receive-pack-request",
        )
        .body(req_body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        !status.is_success()
            || (!text.contains("ok refs/heads/main") && text.contains("ng refs/heads/main")),
        "hidden blob graft must be refused, got HTTP {status}: {text:?}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), bare_before);
    assert!(!git_cmd(
        &bare,
        &["cat-file", "-e", "refs/heads/main:public/stolen.txt"]
    )
    .status
    .success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn receive_advertise_enforces_push_rate_limit_with_429() {
    let root = TempDir::new("push-rate-limit");
    let (_, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, app, _) = start_gateway(root.path(), &upstream_url).await;

    let limit = app.gw.cfg.limits.pushes_per_minute;
    assert!(limit > 0);
    for _ in 0..limit {
        app.limits.allow_push("default\0\0alice").unwrap();
    }

    let http = reqwest::Client::new();
    let denied = http
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-receive-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("alice", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(denied.headers().contains_key(header::RETRY_AFTER));
    let body = denied.text().await.unwrap();
    assert!(
        body.contains("rate-limit"),
        "expected rate-limit body on 429 advertisement, got: {body:?}"
    );

    let bob_ok = http
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-receive-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth("bob", "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_ok.status(), StatusCode::OK);
}

fn pack_revs(dir: &Path, revs_input: &str) -> Vec<u8> {
    let mut pack_child = std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["pack-objects", "--revs", "--stdout", "-q"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        pack_child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(revs_input.as_bytes())
            .unwrap();
    }
    let pack_out = pack_child.wait_with_output().unwrap();
    assert!(
        pack_out.status.success(),
        "pack-objects failed: {}",
        String::from_utf8_lossy(&pack_out.stderr)
    );
    pack_out.stdout
}

async fn send_raw_receive_pack(
    gw_addr: SocketAddr,
    user: &str,
    shallow_oids: &[&str],
    old_oid: &str,
    new_oid: &str,
    pack: &[u8],
) -> (StatusCode, String) {
    send_raw_branch(gw_addr, user, "main", shallow_oids, old_oid, new_oid, pack).await
}

async fn send_raw_branch(
    gw_addr: SocketAddr,
    user: &str,
    branch: &str,
    shallow_oids: &[&str],
    old_oid: &str,
    new_oid: &str,
    pack: &[u8],
) -> (StatusCode, String) {
    let reference = format!("refs/heads/{branch}");
    send_raw_ref(
        gw_addr,
        user,
        &reference,
        shallow_oids,
        old_oid,
        new_oid,
        pack,
    )
    .await
}

async fn send_raw_ref(
    gw_addr: SocketAddr,
    user: &str,
    reference: &str,
    shallow_oids: &[&str],
    old_oid: &str,
    new_oid: &str,
    pack: &[u8],
) -> (StatusCode, String) {
    let mut req_body = Vec::new();
    for oid in shallow_oids {
        pktline::push_data(&mut req_body, format!("shallow {oid}\n").as_bytes());
    }
    let cmd = format!("{old_oid} {new_oid} {reference}\0report-status side-band-64k\n");
    pktline::push_data(&mut req_body, cmd.as_bytes());
    pktline::push_flush(&mut req_body);
    req_body.extend_from_slice(pack);

    let client = reqwest::Client::new();
    let adv = client
        .get(format!(
            "http://{gw_addr}/org/repo.git/info/refs?service=git-receive-pack"
        ))
        .header(header::AUTHORIZATION, basic_auth(user, "pw"))
        .send()
        .await
        .unwrap();
    assert_eq!(adv.status(), StatusCode::OK);

    let resp = client
        .post(format!("http://{gw_addr}/org/repo.git/git-receive-pack"))
        .header(header::AUTHORIZATION, basic_auth(user, "pw"))
        .header(
            header::CONTENT_TYPE,
            "application/x-git-receive-pack-request",
        )
        .body(req_body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_clone_single_and_two_commit_fast_forward_pushes_succeed() {
    let root = TempDir::new("shallow-ff");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");

    // 1. Real `git clone --depth=1` -> single-commit `git push` succeeds.
    let shallow_one = root.path().join("alice-shallow-1");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            shallow_one.to_str().unwrap(),
        ],
    );
    assert!(
        shallow_one.join(".git/shallow").exists(),
        "expected a real shallow clone"
    );
    commit_files(
        &shallow_one,
        &[("public/readme.txt", Some("shallow single v1\n"))],
        "shallow single commit",
    );
    git(
        &shallow_one,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/readme.txt"]),
        "shallow single v1"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:secret/flag.txt"]),
        "top secret v1"
    );
    assert_eq!(
        git(
            &bare,
            &["show", "refs/heads/main:public/subsecret/inner.txt"]
        ),
        "nested secret v1"
    );

    let fresh_after_one = root.path().join("alice-fresh-1");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            fresh_after_one.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(fresh_after_one.join("public/readme.txt")).unwrap(),
        "shallow single v1\n"
    );

    // 2. Real `git clone --depth=1` -> 2-commit `git push` succeeds.
    let before_two = git(&bare, &["rev-parse", "refs/heads/main"]);
    let shallow_two = root.path().join("alice-shallow-2");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            shallow_two.to_str().unwrap(),
        ],
    );
    assert!(shallow_two.join(".git/shallow").exists());
    commit_files(
        &shallow_two,
        &[("public/step1.txt", Some("step 1\n"))],
        "shallow commit 1",
    );
    commit_files(
        &shallow_two,
        &[("public/step2.txt", Some("step 2\n"))],
        "shallow commit 2",
    );
    git(
        &shallow_two,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(
            &bare,
            &[
                "rev-list",
                "--count",
                &format!("{before_two}..refs/heads/main")
            ]
        ),
        "2"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/step1.txt"]),
        "step 1"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/step2.txt"]),
        "step 2"
    );

    let fresh_after_two = root.path().join("alice-fresh-2");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            fresh_after_two.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(fresh_after_two.join("public/step1.txt")).unwrap(),
        "step 1\n"
    );
    assert_eq!(
        std::fs::read_to_string(fresh_after_two.join("public/step2.txt")).unwrap(),
        "step 2\n"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_push_size_limits_refuse_oversized_files_and_pushes() {
    let root = TempDir::new("shallow-size-limits");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let mut cfg = gateway_config(root.path(), &upstream_url);
    cfg.max_file_bytes = 64 * 1024;
    cfg.max_push_bytes = 256 * 1024;
    let (gw_addr, _app, _facets) = start_gateway_with_config(cfg).await;
    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let alice = root.path().join("alice-shallow");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice.to_str().unwrap(),
        ],
    );
    assert!(alice.join(".git/shallow").exists());

    let before_file = git(&bare, &["rev-parse", "refs/heads/main"]);
    write_incompressible(&alice.join("public/big.bin"), 96 * 1024, 1);
    commit_staged(&alice, "file too large");
    let file_push = git_cmd(&alice, &["push", "origin", "HEAD:refs/heads/main"]);
    let file_stderr = String::from_utf8_lossy(&file_push.stderr);
    assert!(
        !file_push.status.success(),
        "file-too-large push must fail: {file_stderr}"
    );
    assert!(
        file_stderr.contains("public/big.bin") && file_stderr.contains("file-too-large"),
        "expected public/big.bin: file-too-large, got: {file_stderr}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), before_file);

    git(&alice, &["reset", "--hard", "origin/main"]);
    write_incompressible(&alice.join("secret/big.bin"), 96 * 1024, 2);
    commit_staged(&alice, "hidden oversized file");
    let hidden_push = git_cmd(&alice, &["push", "origin", "HEAD:refs/heads/main"]);
    let hidden_stderr = String::from_utf8_lossy(&hidden_push.stderr);
    assert!(
        !hidden_push.status.success(),
        "hidden push must fail: {hidden_stderr}"
    );
    assert!(
        hidden_stderr.contains("secret/big.bin") && hidden_stderr.contains("unauthorized"),
        "expected secret/big.bin: unauthorized, got: {hidden_stderr}"
    );
    assert!(
        !hidden_stderr.contains("file-too-large"),
        "hidden path must not leak its size classification: {hidden_stderr}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), before_file);

    git(&alice, &["reset", "--hard", "origin/main"]);
    for (index, size) in (0..6).map(|index| (index, 50 * 1024)) {
        write_incompressible(
            &alice.join(format!("public/chunk-{index}.bin")),
            size,
            100 + index as u64,
        );
    }
    commit_staged(&alice, "push too large");
    let push = git_cmd(&alice, &["push", "origin", "HEAD:refs/heads/main"]);
    let push_stderr = String::from_utf8_lossy(&push.stderr);
    assert!(
        !push.status.success(),
        "push-too-large must fail: {push_stderr}"
    );
    assert!(
        push_stderr.contains("push-too-large"),
        "expected push-too-large refusal, got: {push_stderr}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), before_file);

    git(&alice, &["reset", "--hard", "origin/main"]);
    commit_files(
        &alice,
        &[("public/ok.txt", Some("small valid file\n"))],
        "valid shallow push",
    );
    git(&alice, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/ok.txt"]),
        "small valid file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_narrowing_move_rewrites_history_and_allows_rebased_push() {
    let root = TempDir::new("shallow-narrowing-move");
    let (_seed, bare) = seed_narrowing_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;
    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let admin_url = format!("http://admin:pw@{gw_addr}/org/repo.git");

    let alice = root.path().join("alice-shallow");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice.to_str().unwrap(),
        ],
    );
    assert!(alice.join(".git/shallow").exists());
    assert!(alice.join("public/shared.txt").exists());
    assert!(alice.join("public/note.txt").exists());
    assert!(!alice.join("secret").exists());

    commit_files(
        &alice,
        &[("public/note.txt", Some("alice's rebased note\n"))],
        "alice local note edit",
    );

    let admin = root.path().join("admin-full");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &admin_url,
            admin.to_str().unwrap(),
        ],
    );
    assert!(admin.join("secret/flag.txt").exists());
    git(&admin, &["mv", "public/shared.txt", "secret/shared.txt"]);
    commit_staged(&admin, "narrow shared file");
    git(&admin, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    let stale_push = git_cmd(&alice, &["push", "origin", "HEAD:refs/heads/main"]);
    let stale_stderr = String::from_utf8_lossy(&stale_push.stderr);
    assert!(
        !stale_push.status.success(),
        "stale push must fail: {stale_stderr}"
    );
    assert!(
        stale_stderr.contains("fast-forward") || stale_stderr.contains("fetch first"),
        "expected fast-forward refusal, got: {stale_stderr}"
    );

    let pull = git_cmd(
        &alice,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "pull",
            "--rebase",
            "--depth=1",
        ],
    );
    let pull_stderr = String::from_utf8_lossy(&pull.stderr);
    assert!(
        pull.status.success(),
        "shallow pull --rebase must succeed: {pull_stderr}"
    );
    assert!(!alice.join("public/shared.txt").exists());
    assert_eq!(
        std::fs::read_to_string(alice.join("public/note.txt")).unwrap(),
        "alice's rebased note\n"
    );
    let alice_stat = git(&alice, &["log", "--all", "--stat", "--oneline"]);
    assert!(
        !alice_stat.contains("public/shared.txt"),
        "rewritten history must omit public/shared.txt: {alice_stat}"
    );
    let alice_names = git(&alice, &["log", "--all", "--name-only", "--format="]);
    assert!(
        !alice_names.lines().any(|line| line == "public/shared.txt"),
        "rewritten history must omit public/shared.txt: {alice_names}"
    );

    git(&alice, &["push", "-q", "origin", "HEAD:refs/heads/main"]);

    let admin_fresh = root.path().join("admin-fresh");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &admin_url,
            admin_fresh.to_str().unwrap(),
        ],
    );
    assert_eq!(
        std::fs::read_to_string(admin_fresh.join("secret/shared.txt")).unwrap(),
        "shared original\n"
    );
    assert!(!admin_fresh.join("public/shared.txt").exists());
    assert_eq!(
        std::fs::read_to_string(admin_fresh.join("public/note.txt")).unwrap(),
        "alice's rebased note\n"
    );

    let alice_fresh = root.path().join("alice-fresh");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &alice_url,
            alice_fresh.to_str().unwrap(),
        ],
    );
    assert!(!alice_fresh.join("secret").exists());
    assert!(!alice_fresh.join("public/shared.txt").exists());
    assert_eq!(
        std::fs::read_to_string(alice_fresh.join("public/note.txt")).unwrap(),
        "alice's rebased note\n"
    );
    let alice_fresh_names = git(&alice_fresh, &["log", "--all", "--name-only", "--format="]);
    assert!(
        !alice_fresh_names
            .lines()
            .any(|line| line.starts_with("secret/")),
        "alice history must omit secret paths: {alice_fresh_names}"
    );
    assert!(
        !alice_fresh_names
            .lines()
            .any(|line| line == "public/shared.txt"),
        "alice history must omit public/shared.txt: {alice_fresh_names}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_clone_two_commit_self_revocation_refused_unauthorized() {
    let root = TempDir::new("shallow-self-revoke");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    // Give alice folder-admin rights on public/ so she can modify public/.permissions in C1.
    commit_files(
        &seed,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n  \"alice\": admin\n"),
        )],
        "grant alice folder admin on public",
    );
    git(
        &seed,
        &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
    );

    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let alice_shallow = root.path().join("alice-shallow");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice_shallow.to_str().unwrap(),
        ],
    );
    assert!(alice_shallow.join(".git/shallow").exists());

    let before = git(&bare, &["rev-parse", "refs/heads/main"]);
    // C1: alice revokes her own admin/write permission on public/.
    commit_files(
        &alice_shallow,
        &[(
            "public/.permissions",
            Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n"),
        )],
        "C1 self revoke",
    );
    // C2: alice attempts to write in public/ after revoking herself.
    commit_files(
        &alice_shallow,
        &[("public/readme.txt", Some("unauthorized after revoke\n"))],
        "C2 write after revoke",
    );

    let out = git_cmd(&alice_shallow, &["push", "origin", "HEAD:refs/heads/main"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "self-revocation followed by write must be refused; stderr: {stderr}"
    );
    assert!(
        stderr.contains("unauthorized") && stderr.contains("public/readme.txt"),
        "expected unauthorized refusal for public/readme.txt, got: {stderr}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_clone_stale_and_non_ff_refused_then_rebase_with_stale_shallow_oid_succeeds() {
    let root = TempDir::new("shallow-stale-rebase");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let admin_url = format!("http://admin:pw@{gw_addr}/org/repo.git");

    // 1. Alice takes a shallow clone at V1.
    let alice_shallow = root.path().join("alice-shallow");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice_shallow.to_str().unwrap(),
        ],
    );
    assert!(alice_shallow.join(".git/shallow").exists());
    let v1 = git(&alice_shallow, &["rev-parse", "HEAD"]);

    // 2. Admin advances upstream visibly so alice's view moves to V2.
    let admin_work = root.path().join("admin-work");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "-b",
            "main",
            &admin_url,
            admin_work.to_str().unwrap(),
        ],
    );
    commit_files(
        &admin_work,
        &[("public/readme.txt", Some("upstream v3\n"))],
        "admin advance",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    let bare_after_admin = git(&bare, &["rev-parse", "refs/heads/main"]);

    // 3. Alice commits on stale V1.
    let stale_commit = commit_files(
        &alice_shallow,
        &[("public/alice-note.txt", Some("alice note\n"))],
        "alice stale commit",
    );

    // 3a. Plain stale shallow push is rejected (fetch first).
    let stale_push = git_cmd(&alice_shallow, &["push", "origin", "HEAD:refs/heads/main"]);
    let stale_err = String::from_utf8_lossy(&stale_push.stderr);
    assert!(
        !stale_push.status.success(),
        "stale shallow push must fail; stderr: {stale_err}"
    );
    assert!(
        stale_err.contains("fetch first") || stale_err.contains("fast-forward"),
        "expected fetch first / fast-forward refusal, got: {stale_err}"
    );
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/main"]),
        bare_after_admin
    );

    // 3b. Stale raw pkt-line push with cmd.old == V1 and shallow V1 is refused fast-forward by gateway.
    let stale_pack = pack_revs(&alice_shallow, &format!("{stale_commit}\n^{v1}\n"));
    let (_status, raw_body) =
        send_raw_receive_pack(gw_addr, "alice", &[&v1], &v1, &stale_commit, &stale_pack).await;
    assert!(
        raw_body.contains("fast-forward") && raw_body.contains("ng refs/heads/main fetch first"),
        "expected fast-forward refusal on stale shallow pkt-line push, got: {raw_body:?}"
    );
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/main"]),
        bare_after_admin
    );

    // 3c. Shallow non-FF / force push (`git push --force`) is refused fast-forward by gateway.
    let force_push = git_cmd(
        &alice_shallow,
        &["push", "--force", "origin", "HEAD:refs/heads/main"],
    );
    let force_err = String::from_utf8_lossy(&force_push.stderr);
    assert!(
        !force_push.status.success(),
        "shallow force push must be refused; stderr: {force_err}"
    );
    assert!(
        force_err.contains("fast-forward") && force_err.contains("fetch first"),
        "expected fast-forward refusal on shallow force push, got: {force_err}"
    );
    assert_eq!(
        git(&bare, &["rev-parse", "refs/heads/main"]),
        bare_after_admin
    );

    // 4. `git pull --rebase` fetches incrementally while keeping the clone shallow, then push
    // succeeds even when `.git/shallow` also contains an unreachable historical OID (as left after
    // an upstream history rewrite).
    git(
        &alice_shallow,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "pull",
            "--rebase",
        ],
    );

    // Simulate a stale unreachable historical OID left in `.git/shallow` from before a history
    // rewrite, alongside the active shallow boundary: git sends both `shallow` lines on push, and
    // the gateway MUST still accept the valid fast-forward push.
    let head_tree = git(&alice_shallow, &["rev-parse", "HEAD^{tree}"]);
    let stale_hist_oid = git(
        &alice_shallow,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &head_tree,
            "-m",
            "stale pre-rewrite historical shallow root",
        ],
    );
    let shallow_file = alice_shallow.join(".git/shallow");
    let existing_shallow = std::fs::read_to_string(&shallow_file).unwrap();
    let updated_shallow = format!("{existing_shallow}{stale_hist_oid}\n");
    std::fs::write(&shallow_file, &updated_shallow).unwrap();
    assert!(
        updated_shallow.lines().count() >= 2,
        "expected at least 2 shallow OIDs including stale historical OID: {updated_shallow:?}"
    );

    git(
        &alice_shallow,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/readme.txt"]),
        "upstream v3"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/alice-note.txt"]),
        "alice note"
    );

    // 5. Re-deepening to `--depth=1` after another upstream advance (via `git fetch --depth=1` +
    // `git rebase --onto origin/main <prev_tip>`) leaves multiple entries in `.git/shallow`
    // organically, and the subsequent push still succeeds.
    let prev_tip = git(&alice_shallow, &["rev-parse", "HEAD"]);
    git(&admin_work, &["pull", "--rebase", "-q"]);
    commit_files(
        &admin_work,
        &[("public/readme.txt", Some("upstream v4\n"))],
        "admin advance 2",
    );
    git(
        &admin_work,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    commit_files(
        &alice_shallow,
        &[("public/alice-note-2.txt", Some("alice note 2\n"))],
        "alice second note",
    );
    git(
        &alice_shallow,
        &["fetch", "-q", "--depth=1", "origin", "main"],
    );
    git(
        &alice_shallow,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "rebase",
            "--onto",
            "origin/main",
            &prev_tip,
        ],
    );
    git(
        &alice_shallow,
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/readme.txt"]),
        "upstream v4"
    );
    assert_eq!(
        git(&bare, &["show", "refs/heads/main:public/alice-note-2.txt"]),
        "alice note 2"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shallow_push_forged_pushed_commit_shallow_and_non_ff_orphan_refused_fast_forward() {
    let root = TempDir::new("shallow-forged");
    let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let upstream_url = format!("http://{upstream_addr}");
    let (gw_addr, _app, _facets) = start_gateway(root.path(), &upstream_url).await;

    let alice_url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let alice_work = root.path().join("alice-work");
    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--depth=1",
            "-b",
            "main",
            &alice_url,
            alice_work.to_str().unwrap(),
        ],
    );
    let old_tip = git(&alice_work, &["rev-parse", "HEAD"]);
    let bare_before = git(&bare, &["rev-parse", "refs/heads/main"]);

    // 1. Forged pkt-line `shallow <pushed_commit_oid>` -> refused fast-forward.
    let c1 = commit_files(
        &alice_work,
        &[("public/readme.txt", Some("forged shallow commit\n"))],
        "valid commit marked shallow",
    );
    let pack = pack_revs(&alice_work, &format!("{c1}\n^{old_tip}\n"));
    let (_status, text) =
        send_raw_receive_pack(gw_addr, "alice", &[&c1], &old_tip, &c1, &pack).await;
    assert!(
        !text.contains("ok refs/heads/main")
            && text.contains("ng refs/heads/main fetch first")
            && text.contains("fast-forward"),
        "forged shallow <pushed_commit_oid> must be refused fast-forward, got: {text:?}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), bare_before);

    // 2. Forged shallow non-FF / rewrite push (orphan root commit not descending from base) ->
    // refused fast-forward.
    let tree = git(&alice_work, &["rev-parse", &format!("{c1}^{{tree}}")]);
    let orphan = git(
        &alice_work,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &tree,
            "-m",
            "forged orphan rewrite",
        ],
    );
    let orphan_pack = pack_revs(&alice_work, &format!("{orphan}\n"));
    let (_status, text) = send_raw_receive_pack(
        gw_addr,
        "alice",
        &[&old_tip],
        &old_tip,
        &orphan,
        &orphan_pack,
    )
    .await;
    assert!(
        !text.contains("ok refs/heads/main")
            && text.contains("ng refs/heads/main fetch first")
            && text.contains("fast-forward"),
        "shallow orphan non-FF push must be refused fast-forward, got: {text:?}"
    );
    assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), bare_before);
}

mod replay_check {
    use super::*;
    use serde_json::json;

    struct Fixture {
        root: TempDir,
        seed: PathBuf,
        bare: PathBuf,
        url: String,
        client: reqwest::Client,
    }

    impl Fixture {
        async fn new() -> Self {
            let root = TempDir::new("replay-check");
            let (seed, bare, _, _) = seed_fixture_upstream(root.path());
            commit_files(&seed, &[
                (".org/users.yaml", Some("version: 2\nusers:\n  admin:\n    admin: true\n    email: admin@example.test\n  alice:\n    email: alice@example.test\n  bob:\n    email: bob@example.test\n  member:\n    email: member@example.test\n")),
                ("shared/.permissions", Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n  alice: write\n  bob: read\n")),
                ("shared/note.txt", Some("shared\n")),
            ], "add shared file and member without rights");
            git(&seed, &["push", bare.to_str().unwrap(), "main"]);
            let upstream = start_upstream_http(bare.clone()).await;
            let (addr, _, _) = start_gateway(root.path(), &format!("http://{upstream}")).await;
            Self {
                root,
                seed,
                bare,
                url: format!("http://{addr}/org/repo.git"),
                client: reqwest::Client::new(),
            }
        }

        // Only ordinary Git reads may materialize a view.
        async fn tip(&self, user: &str) -> String {
            let body = self
                .client
                .get(format!("{}/info/refs?service=git-upload-pack", self.url))
                .basic_auth(user, Some("pw"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            let offset = body.find(" refs/heads/main").unwrap();
            body[offset - 40..offset].to_owned()
        }

        fn refs(&self) -> (String, String) {
            let pairs = gitfacet_engine::maintenance::scan_repository_pairs(
                &self.root.path().join("cache"),
            );
            assert_eq!(pairs.len(), 1);
            let facet_refs = git(&pairs[0].1, &["show-ref"]);
            assert!(!facet_refs.is_empty());
            (git(&self.bare, &["show-ref"]), facet_refs)
        }

        // Snapshots catch native ref changes. A transaction hook also
        // records transient Git writes, even if a later command undoes them.
        #[cfg(unix)]
        fn watch_ref_writes(&self) -> Vec<PathBuf> {
            use std::os::unix::fs::PermissionsExt;
            let pairs = gitfacet_engine::maintenance::scan_repository_pairs(
                &self.root.path().join("cache"),
            );
            let mut hooks = vec![];
            for repo in [&self.bare, &pairs[0].1] {
                let hook = repo.join("hooks/reference-transaction");
                std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
                std::fs::write(
                    &hook,
                    "#!/bin/sh\necho transaction >> hooks/observed-transaction\n",
                )
                .unwrap();
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
                hooks.push(hook);
            }
            hooks
        }

        async fn post(&self, user: &str, password: &str, body: String, status: u16) -> String {
            let before = self.refs();
            #[cfg(unix)]
            let hooks = self.watch_ref_writes();
            let response = self
                .client
                .post(format!("{}/gitfacet/replay-check", self.url))
                .basic_auth(user, Some(password))
                .header(header::CONTENT_TYPE, "application/json")
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "no-store, private"
            );
            assert_eq!(response.headers()[header::VARY], "Authorization");
            let actual = response.status();
            if status == 200 {
                assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            }
            let text = response.text().await.unwrap();
            #[cfg(unix)]
            for hook in hooks {
                std::fs::remove_file(&hook).unwrap();
                assert!(!hook.with_file_name("observed-transaction").exists());
            }
            assert_eq!(actual.as_u16(), status, "{user}: {text}");
            assert_eq!(
                before,
                self.refs(),
                "replay check modified upstream or facet refs"
            );
            text
        }

        async fn check(&self, user: &str, tip: &str, paths: &[&str], status: u16) -> String {
            self.post(
                user,
                "private-password",
                json!({"version":1,"tip":tip,"paths":paths}).to_string(),
                status,
            )
            .await
        }
    }

    #[tokio::test]
    async fn opaque_read_only_and_redacted() {
        let logs = log_capture::CaptureGuard::start();
        let fixture = Fixture::new().await;
        let tip = fixture.tip("alice").await;
        let bob = fixture.tip("bob").await;
        let hidden = git(&fixture.bare, &["rev-parse", "HEAD"]);
        let pairs =
            gitfacet_engine::maintenance::scan_repository_pairs(&fixture.root.path().join("cache"));
        let previous = git(&pairs[0].1, &["rev-parse", &format!("{tip}^")]);
        let invented = "abcdef0123456789abcdef0123456789abcdef01";
        logs.take();
        for other in [&previous, &hidden, &bob, invented] {
            assert_ne!(other, tip);
            assert_eq!(
                fixture
                    .check("alice", other, &["secret/flag.txt"], 409)
                    .await,
                "git-acl: stale facet tip\n"
            );
        }
        for paths in [&[][..], &["public/readme.txt"], &["shared/note.txt"]] {
            assert_eq!(
                fixture.check("alice", &tip, paths, 200).await,
                r#"{"eligible":true}"#
            );
        }
        for paths in [
            &["secret/flag.txt"][..],
            &["secret/missing-marker"],
            &["public/.permissions"],
            &["public/readme.txt", "shared/note.txt"],
        ] {
            assert_eq!(
                fixture.check("alice", &tip, paths, 200).await,
                r#"{"eligible":false}"#
            );
        }
        assert_eq!(
            fixture.check("bob", &bob, &["shared/note.txt"], 200).await,
            r#"{"eligible":false}"#
        );
        for user in ["member", "unlisted"] {
            assert_eq!(
                fixture.check(user, &tip, &[], 403).await,
                "git-acl: no access to this repository\n"
            );
        }
        let denied = fixture
            .post("alice", "revoked-token", "{}".into(), 401)
            .await;
        assert!(!denied.contains("eligible"));
        let text = logs.take();
        assert!(text.contains("authenticated request"));
        for marker in [
            &tip[..],
            &bob,
            &hidden,
            &previous,
            invented,
            "secret/flag.txt",
            "secret/missing-marker",
            "public/readme.txt",
            "shared/note.txt",
            "revoked-token",
            "private-password",
        ] {
            assert!(!text.contains(marker), "logged private input {marker}");
        }
    }

    #[tokio::test]
    async fn creations_and_renames_only_consult_visible_ancestors() {
        let fixture = Fixture::new().await;
        let tip = fixture.tip("alice").await;
        // The first destination is a real file in a closed subtree. Neither
        // its existence nor the ACL boundary may affect the v1 response.
        for dest in [
            "public/subsecret/inner.txt",
            "public/missing/inner.txt",
            "public/new.txt",
        ] {
            assert_eq!(
                fixture
                    .check("alice", &tip, &["public/readme.txt", dest], 200)
                    .await,
                r#"{"eligible":true}"#
            );
        }
        for paths in [
            &["public/readme.txt", "shared/new.txt"][..],
            &["public/readme.txt/child"],
            &["public"],
            &["public/.GitFacet/CI.yaml"],
        ] {
            assert_eq!(
                fixture.check("alice", &tip, paths, 200).await,
                r#"{"eligible":false}"#
            );
        }
        let bob = fixture.tip("bob").await;
        assert_eq!(
            fixture.check("bob", &bob, &["shared/new.txt"], 200).await,
            r#"{"eligible":false}"#
        );
    }

    #[tokio::test]
    async fn rejects_invalid_and_oversized_bodies() {
        let fixture = Fixture::new().await;
        let tip = fixture.tip("alice").await;
        let mut body = json!({"version":1,"tip":tip,"paths":[]}).to_string();
        body.push_str(&" ".repeat(65536 - body.len()));
        assert_eq!(
            fixture.post("alice", "pw", body.clone(), 200).await,
            r#"{"eligible":true}"#
        );
        body.push(' ');
        fixture.post("alice", "pw", body, 413).await;
        let mut paths = (0..256).map(|i| format!("name{i}")).collect::<Vec<_>>();
        assert_eq!(
            fixture
                .post(
                    "alice",
                    "pw",
                    json!({"version":1,"tip":tip,"paths":paths}).to_string(),
                    200
                )
                .await,
            r#"{"eligible":false}"#
        );
        paths.push("excess".into());
        fixture
            .post(
                "alice",
                "pw",
                json!({"version":1,"tip":tip,"paths":paths}).to_string(),
                400,
            )
            .await;
        fixture.check("alice", &tip, &["a", "a"], 400).await;
        fixture.check("alice", &tip, &["../private"], 400).await;
        fixture.check("alice", "not-an-oid", &[], 400).await;
    }

    #[tokio::test]
    async fn write_revocation_and_access_loss() {
        let fixture = Fixture::new().await;
        let tip = fixture.tip("alice").await;
        let paths = ["public/readme.txt"];
        assert_eq!(
            fixture.check("alice", &tip, &paths, 200).await,
            r#"{"eligible":true}"#
        );
        commit_files(
            &fixture.seed,
            &[(
                "public/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n  alice: read\n"),
            )],
            "remove write access",
        );
        git(
            &fixture.seed,
            &["push", fixture.bare.to_str().unwrap(), "main"],
        );
        let tip = fixture.tip("alice").await;
        assert_eq!(
            fixture.check("alice", &tip, &paths, 200).await,
            r#"{"eligible":false}"#
        );
        commit_files(
            &fixture.seed,
            &[
                (
                    "public/.permissions",
                    Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n"),
                ),
                (
                    "shared/.permissions",
                    Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n  bob: read\n"),
                ),
            ],
            "remove remaining access",
        );
        git(
            &fixture.seed,
            &["push", fixture.bare.to_str().unwrap(), "main"],
        );
        assert_eq!(
            fixture.check("alice", &tip, &paths, 403).await,
            "git-acl: no access to this repository\n"
        );
    }
}

#[path = "push_native/tags.rs"]
mod tags;

mod branch_writes {
    use super::*;

    const ZERO: &str = "0000000000000000000000000000000000000000";
    const CREATE: &str = "branch: cannot create branch from the supplied source";
    const FF: &str =
        "fast-forward: run gfct sync and push again (shallow clone: git pull --rebase)";

    pub(super) struct Fixture {
        pub(super) root: TempDir,
        pub(super) seed: PathBuf,
        pub(super) bare: PathBuf,
        pub(super) addr: SocketAddr,
        pub(super) main: String,
    }

    impl Fixture {
        async fn new(max: usize) -> Self {
            Self::with(|cfg| cfg.max_branches = max).await
        }

        pub(super) async fn with(set: impl FnOnce(&mut GatewayConfig)) -> Self {
            let root = TempDir::new("branches");
            let (seed, bare, _, main) = seed_fixture_upstream(root.path());
            let upstream = start_upstream_http(bare.clone()).await;
            let mut cfg = gateway_config(root.path(), &format!("http://{upstream}"));
            set(&mut cfg);
            let (addr, _, _) = start_gateway_with_config(cfg).await;
            Self {
                root,
                seed,
                bare,
                addr,
                main,
            }
        }

        pub(super) fn clone_as(&self, user: &str) -> PathBuf {
            let dir = self.root.path().join(user);
            let url = format!("http://{user}:pw@{}/org/repo.git", self.addr);
            git(
                self.root.path(),
                &["clone", "-q", &url, dir.to_str().unwrap()],
            );
            dir
        }

        fn upstream(&self, branch: &str) -> String {
            git(&self.bare, &["rev-parse", branch])
        }

        pub(super) fn publish(&self, branch: &str) {
            git(
                &self.seed,
                &[
                    "push",
                    "-q",
                    self.bare.to_str().unwrap(),
                    &format!("HEAD:refs/heads/{branch}"),
                ],
            );
        }

        fn absent(&self, branch: &str) {
            assert!(!git_cmd(
                &self.bare,
                &["show-ref", "--verify", &format!("refs/heads/{branch}")]
            )
            .status
            .success());
        }
    }

    pub(super) fn denied(dir: &Path, args: &[&str], expected: &str) -> String {
        let out = git_cmd(dir, args);
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && text.contains(expected),
            "{args:?}: {text}"
        );
        text.into_owned()
    }

    fn change(dir: &Path, value: &str) -> String {
        commit_files(dir, &[("public/readme.txt", Some(value))], value)
    }

    async fn provenance_fixture(
        fail_next_branches_only: bool,
        race_main_to: Option<String>,
    ) -> (TempDir, PathBuf, PathBuf, SocketAddr, Arc<ProvenanceCalls>) {
        let root = TempDir::new("branch-provenance");
        let (seed, bare, _, _) = seed_fixture_upstream(root.path());
        let upstream = start_upstream_http(bare.clone()).await;
        let calls = Arc::new(ProvenanceCalls {
            recorded: Mutex::new(Vec::new()),
            rolled_back: Mutex::new(Vec::new()),
            stored: Mutex::new(BTreeSet::from(["prior-commit".into()])),
            upstream: bare.clone(),
            fail_next_branches_only,
            race_main_to: Mutex::new(race_main_to),
        });
        let tenants = ProvenanceTenant {
            calls: calls.clone(),
        };
        let (addr, _) = start_provenance_gateway(
            gateway_config(root.path(), &format!("http://{upstream}")),
            tenants,
        )
        .await;
        (root, seed, bare, addr, calls)
    }

    async fn assert_provenance_rollback(
        root: &TempDir,
        bare: &Path,
        addr: SocketAddr,
        calls: &Arc<ProvenanceCalls>,
    ) {
        let old_topic = git(bare, &["rev-parse", "refs/heads/topic"]);
        let work = root.path().join("alice");
        let url = format!("http://alice:pw@{addr}/org/repo.git");
        git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]);
        git(&work, &["checkout", "-q", "topic"]);
        change(&work, "branch provenance rollback");
        let result = git_cmd(&work, &["push", "origin", "HEAD:refs/heads/topic"]);
        assert!(!result.status.success(), "the branch push must be refused");
        assert_eq!(git(bare, &["rev-parse", "refs/heads/topic"]), old_topic);
        let recorded = calls.recorded.lock().unwrap().clone();
        let rolled_back = calls.rolled_back.lock().unwrap().clone();
        assert!(!recorded.is_empty(), "record_branch_pushers was not called");
        assert_eq!(rolled_back, recorded);
        assert_eq!(
            &*calls.stored.lock().unwrap(),
            &BTreeSet::from(["prior-commit".into()])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn branch_push_rolls_back_provenance_when_branches_only_fails() {
        let (root, seed, bare, addr, calls) = provenance_fixture(true, None).await;
        let main = git(&bare, &["rev-parse", "refs/heads/main"]);
        git(&bare, &["branch", "topic", &main]);
        let _ = seed;
        assert_provenance_rollback(&root, &bare, addr, &calls).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn branch_push_rolls_back_provenance_when_main_changes_before_write() {
        let root = TempDir::new("branch-provenance-race");
        let (seed, bare, _, _) = seed_fixture_upstream(root.path());
        let old_main = git(&bare, &["rev-parse", "refs/heads/main"]);
        git(&bare, &["branch", "topic", &old_main]);
        commit_files(
            &seed,
            &[("public/main-race.txt", Some("race\n"))],
            "main race",
        );
        let new_main = git(&seed, &["rev-parse", "HEAD"]);
        git(
            &seed,
            &["push", "-q", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
        );
        let upstream = start_upstream_http(bare.clone()).await;
        let calls = Arc::new(ProvenanceCalls {
            recorded: Mutex::new(Vec::new()),
            rolled_back: Mutex::new(Vec::new()),
            stored: Mutex::new(BTreeSet::from(["prior-commit".into()])),
            upstream: bare.clone(),
            fail_next_branches_only: false,
            race_main_to: Mutex::new(Some(old_main.clone())),
        });
        let (addr, _) = start_provenance_gateway(
            gateway_config(root.path(), &format!("http://{upstream}")),
            ProvenanceTenant {
                calls: calls.clone(),
            },
        )
        .await;
        let work = root.path().join("alice");
        let url = format!("http://alice:pw@{addr}/org/repo.git");
        git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]);
        git(&work, &["checkout", "-q", "topic"]);
        change(&work, "main moved rollback");
        let result = git_cmd(&work, &["push", "origin", "HEAD:refs/heads/topic"]);
        assert!(!result.status.success(), "the branch push must be refused");
        assert_eq!(git(&bare, &["rev-parse", "refs/heads/topic"]), old_main);
        assert_eq!(git(&bare, &["rev-parse", "refs/heads/main"]), old_main);
        assert_ne!(new_main, old_main);
        let recorded = calls.recorded.lock().unwrap().clone();
        assert!(!recorded.is_empty(), "record_branch_pushers was not called");
        assert_eq!(*calls.rolled_back.lock().unwrap(), recorded);
        assert_eq!(
            &*calls.stored.lock().unwrap(),
            &BTreeSet::from(["prior-commit".into()])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn readable_but_unwritable_old_paths_prevent_rewrite_and_delete() {
        let f = Fixture::new(10).await;
        commit_files(
            &f.seed,
            &[
                (
                    "review/.permissions",
                    Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n  alice: read\n"),
                ),
                ("review/file", Some("v1")),
            ],
            "readable",
        );
        f.publish("main");
        commit_files(
            &f.seed,
            &[("review/file", Some("v2"))],
            "outside writer scope",
        );
        let before = change(&f.seed, "in scope");
        f.publish("topic");
        let a = f.clone_as("alice");
        assert_eq!(git(&a, &["show", "origin/topic:review/file"]), "v2");
        change(&a, "rewrite");
        denied(
            &a,
            &["push", "--force-with-lease", "origin", "HEAD:topic"],
            FF,
        );
        denied(&a, &["push", "origin", ":topic"], "unauthorized");
        assert_eq!(f.upstream("topic"), before);
        assert!(!f.bare.join("write-attempts").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_one_branch_or_tag_command_and_no_empty_commit_can_reach_upstream() {
        let f = Fixture::new(10).await;
        git(&f.bare, &["branch", "topic", "main"]);
        let a = f.clone_as("alice");
        git(
            &a,
            &[
                "-c",
                "user.name=Alice",
                "-c",
                "user.email=alice@example.test",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "empty",
            ],
        );
        denied(&a, &["push", "origin", "HEAD:topic"], "empty-commit");
        let hint = "branch: only a single valid refs/heads/<branch> or refs/tags/<tag> command is accepted";
        denied(&a, &["push", "origin", "HEAD:refs/notes/a"], hint);
        denied(
            &a,
            &["push", "origin", "HEAD:refs/tags/a", "HEAD:refs/tags/b"],
            hint,
        );
        denied(
            &a,
            &["push", "origin", "HEAD:topic", "HEAD:refs/heads/another"],
            hint,
        );
        assert!(!f.bare.join("write-attempts").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reassigned_main_identity_cannot_use_an_old_branch_binding() {
        let f = Fixture::new(10).await;
        let directory = |subject: &str| {
            format!(
            "version: 2\nusers:\n  admin:\n    sub: admin\n  alice:\n    sub: {subject}\n  bob:\n    sub: bob\n"
        )
        };
        commit_files(
            &f.seed,
            &[(".org/users.yaml", Some(&directory("alice")))],
            "bind",
        );
        f.publish("main");
        change(&f.seed, "topic");
        f.publish("topic");
        let before = f.upstream("topic");
        let url = format!("http://alice:bound@{}/org/repo.git", f.addr);
        git(
            f.root.path(),
            &["clone", "-q", "-b", "topic", &url, "bound"],
        );
        let work = f.root.path().join("bound");
        change(&work, "local");
        git(&f.seed, &["reset", "--hard", "HEAD^"]);
        commit_files(
            &f.seed,
            &[(".org/users.yaml", Some(&directory("replacement")))],
            "reassign",
        );
        f.publish("main");
        denied(&work, &["push", "origin", "HEAD:topic"], "403");
        assert_eq!(f.upstream("topic"), before);
        assert!(!f.bare.join("write-attempts").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn common_upstream_root_without_a_visible_anchor_suspends_only_that_caller() {
        let f = Fixture::new(10).await;
        git(&f.seed, &["checkout", "-q", "--orphan", "new-root"]);
        git(&f.seed, &["rm", "-qrf", "public"]);
        let root = commit_files(&f.seed, &[("secret/base", Some("private"))], "private root");
        let public = "version: 2\ninherit: false\ngrants:\n  admin: admin\n  alice: write\n";
        commit_files(
            &f.seed,
            &[
                ("public/.permissions", Some(public)),
                ("public/main", Some("main")),
            ],
            "main",
        );
        git(
            &f.seed,
            &[
                "push",
                "-q",
                f.bare.to_str().unwrap(),
                "+HEAD:refs/heads/main",
            ],
        );
        git(&f.seed, &["reset", "--hard", &root]);
        commit_files(
            &f.seed,
            &[
                ("public/.permissions", Some(public)),
                ("public/topic", Some("topic")),
            ],
            "feature",
        );
        f.publish("topic");
        let a = f.clone_as("alice");
        assert!(git(&a, &["ls-remote", "origin", "refs/heads/topic"]).is_empty());
        let old = git(&a, &["rev-parse", "HEAD"]);
        let (_, text) = send_raw_branch(f.addr, "alice", "topic", &[], &old, ZERO, &[]).await;
        assert!(text.contains("unauthorized"), "{text}");
        let admin = f.clone_as("admin");
        git(&admin, &["push", "origin", ":topic"]);
        f.absent("topic");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_feature_advance_and_creation_collision_never_retry_or_disclose_the_winner()
    {
        let f = Fixture::new(10).await;
        git(&f.bare, &["branch", "topic", "main"]);
        let a = f.clone_as("alice");
        let winner = change(&f.seed, "racing advance");
        f.publish("staging");
        git(&f.bare, &["branch", "-D", "staging"]);
        change(&a, "client change");
        for (index, name, reason) in [(1, "topic", FF), (2, "collision", CREATE)] {
            std::fs::write(
                f.bare.join("next-race"),
                format!("refs/heads/{name} {winner}"),
            )
            .unwrap();
            let text = denied(
                &a,
                &["push", "origin", &format!("HEAD:refs/heads/{name}")],
                reason,
            );
            assert!(!text.contains(&winner) && !text.contains("racing advance"));
            assert_eq!(f.upstream(name), winner);
            assert_eq!(
                std::fs::read(f.bare.join("write-attempts")).unwrap().len(),
                index
            );
        }
        assert_eq!(f.upstream("main"), f.main);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn branch_merges_mixed_readers_and_late_unauthorized_edits_are_atomic() {
        let f = Fixture::new(10).await;
        git(&f.bare, &["branch", "topic", "main"]);
        let admin = f.clone_as("admin");
        commit_files(
            &admin,
            &[("public/a", Some("visible")), ("secret/b", Some("hidden"))],
            "mixed",
        );
        denied(
            &admin,
            &["push", "origin", "HEAD:topic"],
            "different-readers",
        );
        let a = f.clone_as("alice");
        change(&a, "first");
        commit_files(&a, &[("secret/new", Some("no"))], "second");
        change(&a, "third");
        denied(&a, &["push", "origin", "HEAD:topic"], "unauthorized");
        git(&a, &["reset", "--hard", "origin/main"]);
        git(&a, &["checkout", "-qb", "side"]);
        change(&a, "side");
        git(&a, &["checkout", "-q", "main"]);
        commit_files(&a, &[("public/other", Some("new"))], "parallel");
        git(
            &a,
            &[
                "-c",
                "user.name=Alice",
                "-c",
                "user.email=alice@example.test",
                "merge",
                "--no-ff",
                "-m",
                "merge",
                "side",
            ],
        );
        denied(
            &a,
            &["push", "origin", "HEAD:topic"],
            "merge: redo your work",
        );
        denied(&a, &["push", "origin", "HEAD:refs/heads/merged"], CREATE);
        f.absent("merged");
        assert_eq!(f.upstream("topic"), f.main);
        assert!(!f.bare.join("write-attempts").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fresh_main_revocation_overrides_an_existing_branch_and_its_directory() {
        let f = Fixture::new(10).await;
        change(&f.seed, "feature");
        f.publish("topic");
        let a = f.clone_as("alice");
        git(&a, &["checkout", "-q", "topic"]);
        change(&a, "local");
        let before = f.upstream("topic");
        git(&f.seed, &["reset", "--hard", &f.main]);
        commit_files(
            &f.seed,
            &[(
                "public/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n  alice: read\n"),
            )],
            "read only",
        );
        f.publish("main");
        denied(
            &a,
            &["push", "--force", "origin", "HEAD:topic"],
            "unauthorized",
        );
        denied(&a, &["push", "origin", ":topic"], "unauthorized");
        commit_files(&f.seed, &[
            ("public/.permissions", Some("version: 2\ninherit: false\ngrants:\n  admin: admin\n")),
            (".org/users.yaml", Some("version: 2\nusers:\n  admin:\n    admin: true\n    email: admin@example.test\n  bob:\n    email: bob@example.test\n")),
        ], "directory removal");
        f.publish("main");
        denied(&a, &["push", "origin", "HEAD:topic"], "403");
        assert_eq!(f.upstream("topic"), before);
        assert!(!f.bare.join("write-attempts").exists());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shallow_feature_update_and_remote_deletion_do_not_recreate_a_ref() {
        let f = Fixture::new(10).await;
        let name = "feat/élan+2";
        git(&f.bare, &["branch", name, "main"]);
        let url = format!("http://alice:pw@{}/org/repo.git", f.addr);
        git(
            f.root.path(),
            &["clone", "-q", "--depth=1", "-b", name, &url, "shallow"],
        );
        let a = f.root.path().join("shallow");
        let old = change(&a, "shallow update");
        git(&a, &["push", "origin", &format!("HEAD:refs/heads/{name}")]);
        assert_eq!(f.upstream(&format!("{name}^")), f.main);
        git(&f.bare, &["branch", "-D", name]);
        let new = change(&a, "stale");
        let pack = pack_revs(&a, &format!("{new}\n^{old}\n"));
        let (_, text) = send_raw_branch(f.addr, "alice", name, &[], &old, &new, &pack).await;
        assert!(text.contains("unauthorized"), "{text}");
        f.absent(name);
        let facets = f.root.path().join("cache/default/org/repo/facets.git");
        let registered = git(&facets, &["for-each-ref", "--format=%(refname)"]);
        assert!(!registered.contains(name), "{registered}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn create_from_main_and_feature_then_update_rewrite_and_delete_at_ceiling() {
        let f = Fixture::new(3).await;
        let a = f.clone_as("alice");
        let base = git(&a, &["rev-parse", "HEAD"]);
        change(&a, "branch");
        git(&a, &["push", "origin", "HEAD:refs/heads/feat/x"]);
        assert_eq!(f.upstream("feat/x^"), f.main);
        let first = f.upstream("feat/x");
        change(&a, "nested");
        git(&a, &["push", "origin", "HEAD:refs/heads/nested"]);
        assert_eq!(f.upstream("nested^"), first);
        change(&a, "update");
        denied(
            &a,
            &["push", "origin", "HEAD:refs/heads/overflow"],
            "branch: branch limit reached",
        );
        f.absent("overflow");
        git(&a, &["push", "origin", "HEAD:refs/heads/nested"]);
        assert_eq!(
            git(&f.bare, &["show", "nested:public/readme.txt"]),
            "update"
        );
        assert_eq!(
            git(&f.bare, &["show", "nested:secret/flag.txt"]),
            "top secret v1"
        );
        // Even at the ceiling a bad source or forbidden edit reveals no head count.
        let error = denied(&a, &["push", "origin", "HEAD:refs/heads/empty"], CREATE);
        assert!(!error.contains("limit reached"));
        commit_files(&a, &[("secret/new", Some("no"))], "denied");
        let error = denied(
            &a,
            &["push", "origin", "HEAD:refs/heads/forbidden"],
            "unauthorized",
        );
        assert!(!error.contains("limit reached"));
        git(&a, &["reset", "--hard", &base]);
        change(&a, "replacement");
        git(
            &a,
            &[
                "push",
                "--force-with-lease",
                "origin",
                "HEAD:refs/heads/nested",
            ],
        );
        assert_eq!(f.upstream("nested^"), f.main);
        assert_eq!(f.upstream("nested:secret"), f.upstream("main:secret"));
        git(&a, &["push", "origin", ":refs/heads/nested"]);
        f.absent("nested");
        assert!(git(&a, &["ls-remote", "origin", "refs/heads/nested"]).is_empty());
        assert_eq!(f.upstream("feat/x"), first);
        assert_eq!(f.upstream("main"), f.main);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deletion_requires_nonempty_net_diff_and_every_touched_path_even_after_revert() {
        let f = Fixture::new(10).await;
        git(&f.bare, &["branch", "empty", "main"]);
        change(&f.seed, "transient");
        change(&f.seed, "public v2\n");
        f.publish("reverted");
        assert_eq!(f.upstream("reverted^{tree}"), f.upstream("main^{tree}"));
        commit_files(
            &f.seed,
            &[("secret/flag.txt", Some("other"))],
            "other scope",
        );
        commit_files(
            &f.seed,
            &[("secret/flag.txt", Some("top secret v1\n"))],
            "restore",
        );
        change(&f.seed, "only visible net change");
        f.publish("mixed");
        let a = f.clone_as("alice");
        for name in ["empty", "reverted", "mixed"] {
            let before = f.upstream(name);
            let message = denied(
                &a,
                &["push", "origin", &format!(":refs/heads/{name}")],
                "unauthorized",
            );
            assert!(!message.contains("secret/") && !message.contains(&before));
            assert_eq!(f.upstream(name), before);
        }
        let admin = f.clone_as("admin");
        for name in ["empty", "reverted", "mixed"] {
            git(&admin, &["push", "origin", &format!(":refs/heads/{name}")]);
            f.absent(name);
        }
        denied(
            &admin,
            &["push", "origin", ":refs/heads/main"],
            "default branch only accepts fast-forward",
        );
        assert_eq!(f.upstream("main"), f.main);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn side_policy_cannot_grant_rights_and_admin_policy_changes_never_replay() {
        let f = Fixture::new(10).await;
        commit_files(
            &f.seed,
            &[(
                "secret/.permissions",
                Some("version: 2\ninherit: false\ngrants:\n  alice: admin\n"),
            )],
            "untrusted grant",
        );
        change(&f.seed, "topic");
        f.publish("topic");
        let initial = f.upstream("topic");
        let a = f.clone_as("alice");
        git(&a, &["checkout", "-q", "topic"]);
        assert!(!a.join("secret/flag.txt").exists());
        commit_files(&a, &[("secret/flag.txt", Some("forbidden"))], "side grant");
        denied(&a, &["push", "origin", "HEAD:topic"], "unauthorized");
        git(&a, &["reset", "--hard", "origin/topic"]);
        change(&a, "authorized by main");
        git(&a, &["push", "origin", "HEAD:topic"]);
        assert_eq!(f.upstream("topic^"), initial);
        assert_eq!(f.upstream("topic:secret"), f.upstream("topic^:secret"));
        let admin = f.clone_as("admin");
        let before = f.upstream("topic");
        for path in ["public/.permissions", ".org/users.yaml"] {
            git(&admin, &["reset", "--hard", "origin/topic"]);
            commit_files(&admin, &[(path, None)], "side revoke");
            change(&admin, "second commit");
            let message = denied(
                &admin,
                &["push", "origin", "HEAD:topic"],
                "branch: policy files can only be changed on the default branch",
            );
            assert!(!message.contains(path));
            assert_eq!(f.upstream("topic"), before);
        }
        assert_eq!(f.upstream("main"), f.main);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn creation_rejects_stale_orphan_ambiguous_and_hidden_sources_and_hidden_collision() {
        let f = Fixture::new(12).await;
        let a = f.clone_as("alice");
        git(&a, &["checkout", "-q", "--detach", "HEAD^"]);
        change(&a, "stale");
        denied(&a, &["push", "origin", "HEAD:refs/heads/stale"], CREATE);
        git(&a, &["checkout", "-q", "--orphan", "orphan"]);
        change(&a, "orphan");
        denied(&a, &["push", "origin", "HEAD:refs/heads/root"], CREATE);
        git(&a, &["reset", "--hard", "origin/main"]);
        git(&f.seed, &["rm", "-qr", "public"]);
        let hidden = commit_files(
            &f.seed,
            &[("secret/flag.txt", Some("private"))],
            "private identity",
        );
        f.publish("hidden");
        let child = change(&f.seed, "untrusted base");
        let pack = pack_revs(&f.seed, &format!("{child}\n"));
        let (_, text) =
            send_raw_branch(f.addr, "alice", "hidden-base", &[], ZERO, &child, &pack).await;
        assert!(text.contains(CREATE), "{text}");
        change(&a, "valid");
        let error = denied(&a, &["push", "origin", "HEAD:refs/heads/hidden"], CREATE);
        assert!(
            !error.contains(&hidden)
                && !error.contains("secret/")
                && !error.contains("private identity")
        );
        assert_eq!(f.upstream("hidden"), hidden);
        // Two branches share one visible tip, and it is not the tip of main.
        git(&f.seed, &["reset", "--hard", &f.main]);
        change(&f.seed, "shared");
        f.publish("first");
        commit_files(
            &f.seed,
            &[("secret/flag.txt", Some("distinct"))],
            "same projected tip",
        );
        f.publish("second");
        git(&a, &["fetch", "-q", "origin"]);
        assert_eq!(
            git(&a, &["rev-parse", "origin/first"]),
            git(&a, &["rev-parse", "origin/second"])
        );
        git(&a, &["reset", "--hard", "origin/first"]);
        change(&a, "from shared");
        denied(&a, &["push", "origin", "HEAD:refs/heads/ambiguous"], CREATE);
        for name in ["root", "stale", "hidden-base", "ambiguous"] {
            f.absent(name);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn creation_from_main_ignores_branches_that_differ_only_in_hidden_paths() {
        let f = Fixture::new(10).await;
        let secret = |value: &str| {
            commit_files(&f.seed, &[("secret/flag.txt", Some(value))], value);
        };
        // One colleague's branch is ahead of main, in a folder that alice cannot read.
        secret("colleague only");
        f.publish("ahead");
        let a = f.clone_as("alice");
        let tip = git(&a, &["rev-parse", "origin/main"]);
        assert_eq!(git(&a, &["rev-parse", "origin/ahead"]), tip);
        change(&a, "from main");
        git(&a, &["push", "origin", "HEAD:refs/heads/mine"]);
        assert_eq!(f.upstream("mine^"), f.main);
        assert_eq!(
            git(&f.bare, &["show", "mine:secret/flag.txt"]),
            "top secret v1"
        );

        // Main moves on in that folder, which leaves another branch behind it.
        git(&f.bare, &["branch", "behind", "main"]);
        git(&f.seed, &["reset", "--hard", &f.main]);
        secret("main moved");
        f.publish("main");
        git(&a, &["fetch", "-q", "origin"]);
        assert_eq!(git(&a, &["rev-parse", "origin/main"]), tip);
        assert_eq!(git(&a, &["rev-parse", "origin/behind"]), tip);
        git(&a, &["reset", "--hard", "origin/main"]);
        change(&a, "from latest main");
        git(&a, &["push", "origin", "HEAD:refs/heads/latest"]);
        assert_eq!(f.upstream("latest^"), f.upstream("main"));
        assert_eq!(
            git(&f.bare, &["show", "latest:secret/flag.txt"]),
            "main moved"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opaque_direct_requests_for_absent_hidden_and_suspended_refs() {
        let f = Fixture::new(10).await;
        git(&f.seed, &["rm", "-qr", "public"]);
        commit_files(&f.seed, &[("secret/flag.txt", Some("private"))], "private");
        f.publish("hidden");
        git(&f.seed, &["checkout", "-q", "--orphan", "unrelated"]);
        change(&f.seed, "visible but no anchor");
        f.publish("suspended");
        let a = f.clone_as("alice");
        let old = git(&a, &["rev-parse", "HEAD"]);
        for name in ["absent", "hidden", "suspended"] {
            for new in [ZERO, old.as_str()] {
                let (_, text) = send_raw_branch(f.addr, "alice", name, &[], &old, new, &[]).await;
                assert!(
                    text.contains(&format!(
                        "refs/heads/{name}: unauthorized: write not allowed on this path"
                    )),
                    "{text}"
                );
                assert!(!text.contains("private"));
            }
        }
        let admin = f.clone_as("admin");
        let (_, text) = send_raw_branch(
            f.addr,
            "admin",
            "suspended",
            &[],
            &git(&admin, &["rev-parse", "HEAD"]),
            ZERO,
            &[],
        )
        .await;
        assert!(text.contains("unauthorized"));
        f.absent("absent");
        assert_eq!(
            f.upstream("suspended"),
            git(&f.seed, &["rev-parse", "HEAD"])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn rewrite_requires_visible_main_base_clean_old_range_and_exact_old_tip() {
        let f = Fixture::new(10).await;
        let a = f.clone_as("alice");
        let base = git(&a, &["rev-parse", "HEAD"]);
        let old = change(&a, "topic");
        git(&a, &["push", "origin", "HEAD:refs/heads/topic"]);
        git(&a, &["reset", "--hard", &base]);
        change(&a, "other");
        git(&a, &["push", "origin", "HEAD:refs/heads/other"]);
        change(&a, "not based on main");
        denied(
            &a,
            &["push", "--force-with-lease", "origin", "HEAD:topic"],
            FF,
        );
        git(&a, &["reset", "--hard", "origin/main^"]);
        change(&a, "visible ancestor");
        denied(&a, &["push", "--force", "origin", "HEAD:main"], FF);
        git(&a, &["push", "--force-with-lease", "origin", "HEAD:topic"]);
        assert_eq!(f.upstream("topic^"), f.upstream("main^"));
        let (_, msg) = send_raw_branch(f.addr, "alice", "topic", &[], &old, ZERO, &[]).await;
        assert!(msg.contains("fetch first") && msg.contains(FF), "{msg}");
        git(&f.seed, &["fetch", "-q", f.bare.to_str().unwrap(), "topic"]);
        git(&f.seed, &["reset", "--hard", "FETCH_HEAD"]);
        let mixed = commit_files(
            &f.seed,
            &[("secret/flag.txt", Some("hidden advance"))],
            "invisible",
        );
        f.publish("topic");
        git(&a, &["reset", "--hard", "origin/main"]);
        change(&a, "unsafe");
        let text = denied(
            &a,
            &["push", "--force-with-lease", "origin", "HEAD:topic"],
            FF,
        );
        assert_exact_fast_forward_line(&text, "topic");
        assert!(!text.contains(&mixed) && !text.contains("secret/"));
        assert_eq!(f.upstream("topic"), mixed);
        assert_eq!(f.upstream("main"), f.main);
    }
}

mod push_maintenance {
    use super::*;
    use gitfacet_engine::maintenance::measure_repository;
    use std::time::Instant;

    struct Fixture {
        root: TempDir,
        bare: PathBuf,
        address: SocketAddr,
        engine: FacetEngine,
        key: gitacl_core::RepoKey,
        main: PathBuf,
        facets: PathBuf,
    }

    async fn until(condition: impl Fn() -> bool) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("maintenance did not reach expected state");
    }

    impl Fixture {
        async fn new(enabled: bool, branches: &[&str]) -> Self {
            let root = TempDir::new("push-maintenance");
            let (_, bare, _, _) = seed_fixture_upstream(root.path());
            for branch in branches {
                git(&bare, &["branch", branch, "main"]);
            }
            let upstream = start_upstream_http(bare.clone()).await;
            let cfg = gateway_config(root.path(), &format!("http://{upstream}"));
            let (address, _, engine) = start_gateway_with_engine(
                cfg,
                EngineConfig {
                    maintenance_loose_threshold: if enabled { 1 } else { usize::MAX },
                    maintenance_pack_threshold: if enabled { 2 } else { usize::MAX },
                    maintenance_debounce: Duration::from_millis(20),
                    ..Default::default()
                },
            )
            .await;
            let key = TenantContext {
                id: "default".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            }
            .cache_key();
            let url = format!("http://alice:pw@{address}/org/repo.git");
            git(root.path(), &["clone", "-q", &url, "main"]);
            let main = engine.main_repo_path(&key).await.unwrap();
            let facets = engine.facets_repo_path(&key).await.unwrap();
            if enabled {
                until(|| {
                    engine.maintenance_stats().runs_total > 0
                        && measure_repository(&facets).loose == 0
                })
                .await;
            }
            Self {
                root,
                bare,
                address,
                engine,
                key,
                main,
                facets,
            }
        }

        fn client(&self, branch: &str) -> PathBuf {
            let client = self.root.path().join(branch);
            if !client.exists() {
                let url = format!("http://alice:pw@{}/org/repo.git", self.address);
                git(
                    self.root.path(),
                    &["clone", "-q", "-b", branch, &url, branch],
                );
            }
            client
        }

        async fn reader(&self) -> Arc<dyn Send + Sync> {
            self.engine.acquire_reader_guard(&self.key).await.unwrap()
        }

        async fn wait_run(&self, before: u64) {
            until(|| self.engine.maintenance_stats().runs_total > before).await;
            assert_eq!(self.engine.maintenance_stats().failed_total, 0);
        }

        /// `fsck` also fails when a later pass deletes packs while it reads them. Only real damage
        /// is still there at the next attempts.
        async fn check(&self) {
            for path in [&self.main, &self.facets] {
                until(|| {
                    let out = git_cmd(path, &["fsck", "--full", "--no-dangling"]);
                    eprint!("{}", String::from_utf8_lossy(&out.stderr));
                    out.status.success()
                })
                .await;
            }
        }
    }

    // Prepare all commits before join! polls any of the push futures.
    fn push(
        client: PathBuf,
        branch: &'static str,
        text: String,
    ) -> impl std::future::Future<Output = (String, Duration)> {
        let oid = commit_files(&client, &[("public/readme.txt", Some(&text))], &text);
        async move {
            let start = Instant::now();
            let mut cmd = tokio::process::Command::new("git");
            cmd.current_dir(&client)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")])
                .kill_on_drop(true);
            let output = tokio::time::timeout(Duration::from_secs(25), cmd.output())
                .await
                .expect("push blocked waiting for the maintenance reader")
                .unwrap();
            let elapsed = start.elapsed();
            assert!(
                output.status.success(),
                "push to {branch}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            (oid, elapsed)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn real_pushes_trigger_pack_merges() {
        let f = Fixture::new(true, &[]).await;
        for n in 1..=3 {
            let before = f.engine.maintenance_stats().runs_total;
            push(f.client("main"), "main", format!("pack {n}")).await;
            f.wait_run(before).await;
        }
        // Each push adds a pack, so a single one is left only after a merge.
        until(|| {
            let store = measure_repository(&f.facets);
            (store.packs, store.loose) == (1, 0)
        })
        .await;
        f.check().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn push_returns_while_reader_defers_maintenance_and_preserves_every_commit() {
        let f = Fixture::new(true, &[]).await;
        let reader = f.reader().await;
        let before = f.engine.maintenance_stats();
        let mut accepted = Vec::new();
        for n in 1..=3 {
            let (oid, _) = push(f.client("main"), "main", format!("held {n}")).await;
            accepted.push((oid, git(&f.bare, &["rev-parse", "main"])));
        }
        until(|| {
            f.engine.maintenance_stats().deferred_readers_total > before.deferred_readers_total
        })
        .await;
        assert_eq!(f.engine.maintenance_stats().runs_total, before.runs_total);
        drop(reader);
        f.wait_run(before.runs_total).await;
        for (projected, upstream) in accepted {
            git(
                &f.facets,
                &["cat-file", "-e", &format!("{projected}^{{commit}}")],
            );
            git(
                &f.main,
                &["cat-file", "-e", &format!("{upstream}^{{commit}}")],
            );
        }
        f.check().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_branch_pushes_finish_before_reader_release() {
        for enabled in [false, true] {
            let f = Fixture::new(enabled, &["topic", "other"]).await;
            let clients = ["main", "topic", "other"].map(|branch| f.client(branch));
            let reader = f.reader().await;
            let before = f.engine.maintenance_stats();
            push(f.client("main"), "main", "warmup".into()).await;
            if enabled {
                until(|| {
                    f.engine.maintenance_stats().deferred_readers_total
                        > before.deferred_readers_total
                })
                .await;
            }
            let [main, topic, other] = clients;
            let ((_, main_time), (_, topic_time), (_, other_time)) = tokio::join!(
                push(main, "main", "change main".into()),
                push(topic, "topic", "change topic".into()),
                push(other, "other", "change other".into()),
            );
            assert_eq!(f.engine.maintenance_stats().runs_total, before.runs_total);
            for branch in ["main", "topic", "other"] {
                assert_eq!(
                    git(
                        &f.bare,
                        &["show", &format!("refs/heads/{branch}:public/readme.txt")]
                    ),
                    format!("change {branch}")
                );
            }
            drop(reader);
            if enabled {
                f.wait_run(before.runs_total).await;
            }
            eprintln!(
                "maintenance={enabled} main={main_time:?} topic={topic_time:?} other={other_time:?} max_exclusive_ms={}",
                f.engine.maintenance_stats_handle().max_exclusive_ms()
            );
            f.check().await;
        }
    }
}

/// Commits a symbolic link holding exactly `target`.
#[cfg(unix)]
fn commit_symlink(dir: &Path, link: &str, target: &str) -> String {
    let full = dir.join(link);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&full);
    std::os::unix::fs::symlink(target, &full).unwrap();
    commit_staged(dir, &format!("link {link}"))
}

/// ADR-029 end to end: refused by default, accepted once the root opts in, never usable to learn
/// about a hidden path, and masked with its target when the upstream moves.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_symlink_push_follows_the_root_policy_and_masks_hidden_targets() {
    let root = TempDir::new("symlinks");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let (gw_addr, _app, _facets) =
        start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    let url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let work = root.path().join("work");
    git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]);
    let push = |dir: PathBuf| {
        tokio::task::spawn_blocking(move || {
            let out = git_cmd(&dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        })
    };
    let reset = |dir: &Path| {
        git(dir, &["fetch", "-q", "origin"]);
        git(dir, &["reset", "-q", "--hard", "origin/main"]);
    };

    // Default policy: refused as before the ADR.
    commit_symlink(&work, "public/link", "readme.txt");
    let (ok, refusal) = push(work.clone()).await.unwrap();
    assert!(!ok);
    assert!(refusal.contains("format"), "{refusal}");

    // The root opts in; the change lands upstream, outside the gateway.
    commit_files(
        &seed,
        &[(
            ".permissions",
            Some("version: 2\nsymlinks: intra-facet\ngrants:\n  \"admin\": admin\n"),
        )],
        "allow links",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    reset(&work);

    // Out of contract, whatever the pusher's rights.
    for target in [
        "/etc/passwd",
        "../../outside",
        "../.git/config",
        ".permissions",
    ] {
        commit_symlink(&work, "public/link", target);
        let (ok, refusal) = push(work.clone()).await.unwrap();
        assert!(!ok, "{target}");
        assert!(refusal.contains("format"), "{target}: {refusal}");
        reset(&work);
    }

    // A hidden target and a missing one get the same answer.
    let mut answers = Vec::new();
    for target in ["../secret/flag.txt", "../secret/none.txt", "../nowhere.txt"] {
        commit_symlink(&work, "public/link", target);
        let commit = git(&work, &["rev-parse", "HEAD"]);
        let (ok, refusal) = push(work.clone()).await.unwrap();
        assert!(!ok, "{target}");
        assert!(!refusal.contains("secret"), "{refusal}");
        // The refusal alone: the push rate of this test may add an unrelated notice.
        let denied: Vec<String> = refusal
            .lines()
            .filter(|line| line.contains("denied: "))
            .map(|line| {
                line.replace(&commit, "COMMIT")
                    .replace(&commit[..12], "COMMIT")
                    .replace(&commit[..8], "COMMIT")
                    .replace(&commit[..7], "COMMIT")
            })
            .collect();
        assert_eq!(denied.len(), 1, "{refusal}");
        answers.push(denied);
        reset(&work);
    }
    assert_eq!(answers[0], answers[1]);
    assert_eq!(answers[0], answers[2]);

    // Accepted: mode and target bytes reach the upstream untouched.
    commit_symlink(&work, "public/link", "./readme.txt");
    let (ok, refusal) = push(work.clone()).await.unwrap();
    assert!(ok, "{refusal}");
    let entry = git(&bare, &["ls-tree", "main", "public/link"]);
    assert!(entry.starts_with("120000 blob "), "{entry}");
    assert_eq!(
        git(&bare, &["cat-file", "-p", "main:public/link"]),
        "./readme.txt"
    );
    reset(&work);
    assert_eq!(
        std::fs::read_link(work.join("public/link")).unwrap(),
        Path::new("./readme.txt")
    );

    // The pusher cannot break a link they are shown.
    commit_files(&work, &[("public/readme.txt", None)], "drop the target");
    let (ok, refusal) = push(work.clone()).await.unwrap();
    assert!(!ok);
    assert!(refusal.contains("public/link"), "{refusal}");
    reset(&work);

    // The target leaves the caller's facet upstream: the link leaves with it.
    git(&seed, &["pull", "-q", bare.to_str().unwrap(), "main"]);
    git(&seed, &["rm", "-q", "public/link"]);
    commit_symlink(&seed, "public/link", "../secret/flag.txt");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    reset(&work);
    assert!(std::fs::symlink_metadata(work.join("public/link")).is_err());

    // An unrelated push keeps the masked link upstream, and its path cannot be taken over.
    commit_files(&work, &[("public/other.txt", Some("other\n"))], "unrelated");
    let (ok, refusal) = push(work.clone()).await.unwrap();
    assert!(ok, "{refusal}");
    assert_eq!(
        git(&bare, &["cat-file", "-p", "main:public/link"]),
        "../secret/flag.txt"
    );
    reset(&work);
    commit_files(&work, &[("public/link", Some("mine\n"))], "take over");
    let (ok, refusal) = push(work.clone()).await.unwrap();
    assert!(!ok);
    assert!(!refusal.contains("secret"), "{refusal}");
}

/// ADR-029 end to end for a link to a folder: accepted when every reader of the link reads all of
/// it, refused like a missing target otherwise, and gone once part of the folder is restricted.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_symlink_to_a_folder_is_served_only_while_all_of_it_is_readable() {
    let root = TempDir::new("folder-symlinks");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    let closed = Some("version: 2\ninherit: false\ngrants:\n  \"admin\": admin\n");
    commit_files(
        &seed,
        &[
            (
                ".permissions",
                Some("version: 2\nsymlinks: intra-facet\ngrants:\n  \"admin\": admin\n"),
            ),
            ("public/skills/review/SKILL.md", Some("review\n")),
            ("public/box/open.txt", Some("open\n")),
            ("public/box/private/.permissions", closed),
            ("public/box/private/flag.txt", Some("hidden\n")),
        ],
        "allow links",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    let upstream_addr = start_upstream_http(bare.clone()).await;
    let (gw_addr, _app, _facets) =
        start_gateway(root.path(), &format!("http://{upstream_addr}")).await;
    let url = format!("http://alice:pw@{gw_addr}/org/repo.git");
    let work = root.path().join("work");
    git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]);
    let push = || {
        let dir = work.clone();
        tokio::task::spawn_blocking(move || {
            let out = git_cmd(&dir, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        })
    };
    let reset = || {
        git(&work, &["fetch", "-q", "origin"]);
        git(&work, &["reset", "-q", "--hard", "origin/main"]);
    };

    // A folder with a part hidden from alice, and a missing one: same answer, no name given.
    let mut answers = Vec::new();
    for target in ["../box", "../nowhere"] {
        commit_symlink(&work, "public/agents/link", target);
        let (ok, refusal) = push().await.unwrap();
        assert!(!ok, "{target}");
        assert!(!refusal.contains("private"), "{refusal}");
        let (_, why) = refusal.split_once("symbolic link target").unwrap();
        // Up to the commit identifier.
        answers.push(why.split(';').next().unwrap().to_owned());
        reset();
    }
    assert_eq!(answers[0], answers[1]);

    // Accepted: the upstream holds the very same link, and a clone reads the folder through it.
    commit_symlink(&work, "public/agents/skills", "../skills");
    let (ok, refusal) = push().await.unwrap();
    assert!(ok, "{refusal}");
    let entry = git(&bare, &["ls-tree", "main", "public/agents/skills"]);
    assert!(entry.starts_with("120000 blob "), "{entry}");
    assert_eq!(
        git(&bare, &["cat-file", "-p", "main:public/agents/skills"]),
        "../skills"
    );
    reset();
    let through = work.join("public/agents/skills/review/SKILL.md");
    assert_eq!(std::fs::read_to_string(&through).unwrap(), "review\n");

    // What would make the folder unusable is refused while alice sees the link.
    commit_symlink(&work, "public/skills/inner", "review/SKILL.md");
    let (ok, refusal) = push().await.unwrap();
    assert!(!ok);
    assert!(refusal.contains("public/agents/skills"), "{refusal}");
    reset();

    // Part of the folder is closed upstream: the link leaves, the readable files stay.
    git(&seed, &["pull", "-q", bare.to_str().unwrap(), "main"]);
    commit_files(
        &seed,
        &[
            ("public/skills/private/.permissions", closed),
            ("public/skills/private/flag.txt", Some("hidden\n")),
        ],
        "close a part",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    reset();
    assert!(std::fs::symlink_metadata(work.join("public/agents/skills")).is_err());
    assert!(work.join("public/skills/review/SKILL.md").exists());
    assert!(!work.join("public/skills/private").exists());

    // The masked link stays upstream, out of alice's reach.
    commit_files(&work, &[("public/other.txt", Some("other\n"))], "unrelated");
    let (ok, refusal) = push().await.unwrap();
    assert!(ok, "{refusal}");
    assert_eq!(
        git(&bare, &["cat-file", "-p", "main:public/agents/skills"]),
        "../skills"
    );
    reset();
    commit_files(
        &work,
        &[("public/agents/skills", Some("mine\n"))],
        "take over",
    );
    let (ok, refusal) = push().await.unwrap();
    assert!(!ok);
    assert!(!refusal.contains("private"), "{refusal}");
}

/// Audit event of pushes and merges (`gitfacet::audit`), and Git identity recorded on the commits
/// (Q-67). Single-threaded runtimes, so that the capture sees every task; git therefore runs on a
/// blocking thread.
mod recorded_identity {
    use super::*;
    use log_capture::CaptureGuard;

    const BOB: &str = "bob <bob@users.noreply.gitfacet.com>";
    const BOB_MAIL: &str = "bob <bob@example.test>";
    const DIFFERS: &str = "your view of the written commit differs";

    /// The only audit event in the log output `text`.
    fn audit_event(text: &str) -> String {
        let events: Vec<_> = text
            .lines()
            .filter(|line| line.contains("gitfacet::audit"))
            .collect();
        assert_eq!(events.len(), 1, "one audit event expected in:\n{text}");
        println!("{}", events[0]);
        events[0].to_owned()
    }

    /// Output of an accepted push, after checking the author warning against `recorded_as` and
    /// that no projection fault is reported, to the client or in the log.
    async fn accepted(work: &Path, refspec: &str, recorded_as: Option<&str>) -> String {
        let logs = CaptureGuard::start();
        let pushed = run_git(work, &["push", "origin", refspec]).await;
        assert!(pushed.status.success(), "{pushed:?}");
        let logs = logs.take();
        let stderr = String::from_utf8(pushed.stderr).unwrap();
        match recorded_as {
            Some(identity) => {
                let warning = format!("your authenticated identity {identity} as author");
                assert!(stderr.contains(&warning), "{stderr}");
                assert!(stderr.contains("run gfct sync"), "{stderr}");
            }
            None => assert!(!stderr.contains("warning"), "{stderr}"),
        }
        assert!(!stderr.contains(DIFFERS), "{stderr}");
        assert!(!logs.contains("ALERT"), "{logs}");
        let field = format!("author_rewritten={}", recorded_as.is_some());
        assert!(logs.contains(&field), "{field} missing from {logs}");
        logs
    }

    fn write_flag(work: &Path, text: &str) {
        std::fs::write(work.join("secret/flag.txt"), text).unwrap();
        git(work, &["add", "--all"]);
    }

    /// Commits the index as somebody else, with dates in unusual timezones.
    fn commit_as_carole(work: &Path, message: &str) {
        let out = std::process::Command::new("git")
            .current_dir(work)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Carole Petit")
            .env("GIT_AUTHOR_EMAIL", "carole@example.invalid")
            .env("GIT_AUTHOR_DATE", "1700000000 -0930")
            .env("GIT_COMMITTER_NAME", "Carole Petit")
            .env("GIT_COMMITTER_EMAIL", "carole@example.invalid")
            .env("GIT_COMMITTER_DATE", "1700003600 +0545")
            .args(["commit", "-qm", message])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    fn people(dir: &Path, revision: &str) -> String {
        git(
            dir,
            &["log", "-1", "--format=%an <%ae>|%cn <%ce>", revision],
        )
    }

    async fn run_git(dir: &Path, args: &[&str]) -> std::process::Output {
        let dir = dir.to_owned();
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        tokio::task::spawn_blocking(move || {
            git_cmd(&dir, &args.iter().map(String::as_str).collect::<Vec<_>>())
        })
        .await
        .unwrap()
    }

    /// Gateway over the shared fixture, with a clone of bob's view: he writes in `secret/` and
    /// does not see `public/`. The `mail` secret gives him a verified email.
    async fn bob(root: &TempDir, secret: &str) -> (PathBuf, PathBuf, SocketAddr) {
        let (_seed, bare, _, _) = seed_fixture_upstream(root.path());
        let upstream = start_upstream_http(bare.clone()).await;
        let (address, _, _) = start_gateway(root.path(), &format!("http://{upstream}")).await;
        let work = root.path().join("bob");
        let url = format!("http://bob:{secret}@{address}/org/repo.git");
        let cloned = run_git(root.path(), &["clone", "-q", &url, work.to_str().unwrap()]).await;
        assert!(cloned.status.success(), "{cloned:?}");
        (bare, work, address)
    }

    #[tokio::test]
    async fn a_declared_author_is_replaced_by_the_pusher_upstream_and_in_the_views() {
        let root = TempDir::new("author-replaced");
        let (bare, work, address) = bob(&root, "mail").await;
        write_flag(&work, "top secret v2\n");
        commit_as_carole(&work, "canary-message\n\nauthor Carole Petit <c@x> 1 +0000");
        let before = git(&bare, &["rev-parse", "main"]);
        let logs = accepted(&work, "HEAD:main", Some(BOB_MAIL)).await;

        let after = git(&bare, &["rev-parse", "main"]);
        let headers = format!(
            "author {BOB_MAIL} 1700000000 -0930\ncommitter {BOB_MAIL} 1700003600 +0545\n\n\
             canary-message\n\nauthor Carole Petit <c@x> 1 +0000"
        );
        let tree = git(&bare, &["rev-parse", "main^{tree}"]);
        assert_eq!(
            git(&bare, &["cat-file", "commit", "main"]),
            format!("tree {tree}\nparent {before}\n{headers}")
        );
        assert_eq!(
            git(&bare, &["show", "main:secret/flag.txt"]),
            "top secret v2"
        );
        assert_eq!(git(&bare, &["show", "main:public/readme.txt"]), "public v2");

        // Bob's own view: his commit, with only the identity replaced.
        assert!(run_git(&work, &["fetch", "-q"]).await.status.success());
        let tree = git(&work, &["rev-parse", "HEAD^{tree}"]);
        let parent = git(&work, &["rev-parse", "HEAD^"]);
        assert_eq!(
            git(&work, &["cat-file", "commit", "origin/main"]),
            format!("tree {tree}\nparent {parent}\n{headers}")
        );
        // Another reader's view.
        let url = format!("http://admin:pw@{address}/org/repo.git");
        let admin = root.path().join("admin");
        let args = ["clone", "-q", &url, admin.to_str().unwrap()];
        assert!(run_git(root.path(), &args).await.status.success());
        assert!(git(&admin, &["cat-file", "commit", "HEAD"]).ends_with(&headers));

        let event = audit_event(&logs);
        for field in [
            r#"operation="push" result="accepted" person="bob" subject="bob" tenant="default""#,
            r#"repo="org/repo" default_branch=true"#,
            &format!(r#"head_before="{before}" head_after="{after}""#),
        ] {
            assert!(event.contains(field), "{field} missing from {event}");
        }
        for absent in [
            "refusal_codes",
            "Carole",
            "carole",
            "canary-message",
            "flag",
        ] {
            assert!(!event.contains(absent), "{absent} found in {event}");
        }
    }

    #[tokio::test]
    async fn a_push_with_the_recorded_identity_keeps_the_commit_ids() {
        let root = TempDir::new("author-kept");
        let (bare, work, _) = bob(&root, "pw").await;
        for text in ["one\n", "two\n"] {
            write_flag(&work, text);
            commit(&work, text);
        }
        accepted(&work, "HEAD:main", None).await;
        assert_eq!(people(&bare, "main"), format!("{BOB}|{BOB}"));
        assert!(run_git(&work, &["fetch", "-q"]).await.status.success());
        let head = git(&work, &["rev-parse", "HEAD"]);
        assert_eq!(git(&work, &["rev-parse", "origin/main"]), head);
        // No sync needed before the next push.
        write_flag(&work, "three\n");
        commit(&work, "three");
        accepted(&work, "HEAD:main", None).await;
    }

    #[tokio::test]
    async fn a_new_branch_changes_ids_only_from_the_first_replaced_author() {
        let root = TempDir::new("author-branch");
        let (bare, work, _) = bob(&root, "pw").await;
        write_flag(&work, "one\n");
        let first = commit(&work, "one");
        write_flag(&work, "two\n");
        commit_as_carole(&work, "two");
        write_flag(&work, "three\n");
        commit(&work, "three");
        accepted(&work, "HEAD:refs/heads/topic", Some(BOB)).await;
        for revision in ["topic~2", "topic~1", "topic"] {
            assert_eq!(
                people(&bare, revision),
                format!("{BOB}|{BOB}"),
                "{revision}"
            );
        }
        assert_eq!(
            git(&bare, &["log", "--format=%s", "main..topic"]),
            "three\ntwo\none"
        );
        assert!(run_git(&work, &["fetch", "-q"]).await.status.success());
        assert_eq!(git(&work, &["rev-parse", "origin/topic~2"]), first);
        assert_ne!(
            git(&work, &["rev-parse", "origin/topic"]),
            git(&work, &["rev-parse", "HEAD"])
        );
        assert!(git(&work, &["diff", "HEAD", "origin/topic"]).is_empty());
        // Force-push of a rebased branch: replaced again.
        git(&work, &["reset", "-q", "--hard", "origin/main"]);
        write_flag(&work, "rebased\n");
        commit_as_carole(&work, "rebased");
        accepted(&work, "+HEAD:refs/heads/topic", Some(BOB)).await;
        assert_eq!(people(&bare, "topic"), format!("{BOB}|{BOB}"));
        assert_eq!(
            git(&bare, &["rev-parse", "topic^"]),
            git(&bare, &["rev-parse", "main"])
        );
    }

    #[tokio::test]
    async fn fast_forwarding_to_another_branch_keeps_the_authors_already_upstream() {
        let root = TempDir::new("author-fast-forward");
        let (bare, work, _) = bob(&root, "pw").await;
        let seed = root.path().join("seed");
        commit_files(&seed, &[("secret/colleague.txt", Some("x\n"))], "colleague");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
        assert!(run_git(&work, &["fetch", "-q"]).await.status.success());
        git(&work, &["reset", "-q", "--hard", "origin/topic"]);
        write_flag(&work, "mine\n");
        commit_as_carole(&work, "mine");
        accepted(&work, "HEAD:main", Some(BOB)).await;
        let colleague = "Test User <test@example.invalid>";
        assert_eq!(people(&bare, "main"), format!("{BOB}|{BOB}"));
        assert_eq!(people(&bare, "main^"), format!("{colleague}|{colleague}"));
        assert_eq!(
            git(&bare, &["rev-parse", "main^"]),
            git(&bare, &["rev-parse", "topic"])
        );
    }

    #[tokio::test]
    async fn refused_push_gives_the_code_without_path_branch_or_message() {
        let root = TempDir::new("audit-refused");
        let (bare, work, _) = bob(&root, "pw").await;
        commit_files(
            &work,
            &[("public/canary-path.txt", Some("canary-content\n"))],
            "canary-message",
        );

        let logs = CaptureGuard::start();
        let pushed = run_git(&work, &["push", "-q", "origin", "HEAD:canary-branch"]).await;
        assert!(!pushed.status.success());
        let event = audit_event(&logs.take());
        for field in [
            r#"operation="push" result="refused" person="bob""#,
            r#"default_branch=false"#,
            r#"refusal_codes="unauthorized""#,
        ] {
            assert!(event.contains(field), "{field} missing from {event}");
        }
        for absent in ["head_after", "canary", "public"] {
            assert!(!event.contains(absent), "{absent} found in {event}");
        }
        assert!(!git(&bare, &["branch", "--list"]).contains("canary"));

        // Refused from the ref command alone, before the push is processed.
        let deleted = run_git(&work, &["push", "-q", "origin", ":main"]).await;
        assert!(!deleted.status.success());
        let event = audit_event(&logs.take());
        for field in [
            r#"operation="push" result="refused" person="bob""#,
            r#"default_branch=true refusal_codes="branch""#,
        ] {
            assert!(event.contains(field), "{field} missing from {event}");
        }
    }

    #[tokio::test]
    async fn tag_pushes_have_their_own_operation_and_never_give_the_tag_name() {
        const ZERO: &str = "0000000000000000000000000000000000000000";
        let root = TempDir::new("audit-tag");
        let (bare, work, address) = bob(&root, "pw").await;
        write_flag(&work, "tagged\n");
        commit(&work, "tagged");
        accepted(&work, "HEAD:main", None).await;
        let main = git(&bare, &["rev-parse", "main"]);
        let created = accepted(&work, "HEAD:refs/tags/canary-tag", None).await;

        let logs = CaptureGuard::start();
        let refused = |out: std::process::Output| {
            assert!(!out.status.success(), "{out:?}");
            logs.take()
        };
        let moved = refused(run_git(&work, &["push", "origin", ":refs/tags/canary-tag"]).await);
        // Refused from the ref commands alone, before the push is processed.
        let two = [
            "push",
            "origin",
            "HEAD:refs/tags/canary-a",
            "HEAD:refs/tags/canary-b",
        ];
        let several = refused(run_git(&work, &two).await);
        let url = format!("http://admin:pw@{address}/org/repo.git");
        let out = run_git(&work, &["push", &url, ":refs/tags/canary-tag"]).await;
        assert!(out.status.success(), "{out:?}");
        let deleted = logs.take();
        assert!(git(&bare, &["tag"]).is_empty());

        for (log, expected) in [
            (
                created,
                format!(
                    r#"result="accepted" person="bob" subject="bob" tenant="default" repo="org/repo" head_before="{ZERO}" head_after="{main}""#
                ),
            ),
            (
                moved,
                r#"result="refused" person="bob" subject="bob" tenant="default" repo="org/repo" refusal_codes="unauthorized""#.into(),
            ),
            (
                several,
                r#"result="refused" person="bob" subject="bob" tenant="default" repo="org/repo" refusal_codes="branch""#.into(),
            ),
            (
                deleted,
                format!(
                    r#"result="accepted" person="admin" subject="admin" tenant="default" repo="org/repo" head_before="{main}" head_after="{ZERO}""#
                ),
            ),
        ] {
            let event = audit_event(&log);
            let expected = format!(r#"operation="tag_push" {expected}"#);
            assert!(event.contains(&expected), "{expected} missing from {event}");
            assert!(!event.contains("canary"), "{event}");
        }
    }

    /// A caller without any write access is refused while the body is still being received. The
    /// event must name the ref of the push, never assume the default branch.
    #[tokio::test]
    async fn a_refusal_before_the_end_of_the_body_audits_the_ref_of_the_push() {
        use flate2::{write::GzEncoder, Compression};
        use std::io::Write as _;

        let root = TempDir::new("audit-early");
        let (seed, bare, _, _) = seed_fixture_upstream(root.path());
        let users = ["admin", "alice", "bob", "member"]
            .map(|name| format!("  {name}:\n    email: {name}@example.test\n"))
            .concat();
        let users = format!("version: 2\nusers:\n{users}");
        let grants = "version: 2\ngrants:\n  admin: admin\n  member: read\n";
        let files = [
            (".org/users.yaml", Some(users.as_str())),
            (".permissions", Some(grants)),
        ];
        commit_files(&seed, &files, "read-only member");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        let upstream = start_upstream_http(bare.clone()).await;
        let (_, app, _) = start_gateway(root.path(), &format!("http://{upstream}")).await;
        let (status, _) = direct_receive_advertise(app.clone(), "member").await;
        assert_eq!(status, StatusCode::OK);
        let refs = git(&bare, &["for-each-ref"]);
        let head = git(&bare, &["rev-parse", "main"]);

        let body = |commands: &[u8]| {
            let mut body = commands.to_vec();
            body.resize(5 << 20, 0); // above the cap applied to a caller without write access
            body
        };
        let push = |reference: &str| {
            let mut commands = Vec::new();
            let command = format!("{head} {head} {reference}\0report-status\n");
            pktline::push_data(&mut commands, command.as_bytes());
            pktline::push_flush(&mut commands);
            body(&commands)
        };
        let gzip = |body: Vec<u8>, level: Compression| {
            let mut encoder = GzEncoder::new(Vec::new(), level);
            encoder.write_all(&body).unwrap();
            encoder.finish().unwrap()
        };
        let main = ("push", " default_branch=true");
        let branch = ("push", " default_branch=false");
        let tag = ("tag_push", "");
        for (label, encoding, body, (operation, target)) in [
            ("main", "identity", push("refs/heads/main"), main),
            ("branch", "identity", push("refs/heads/canary"), branch),
            ("tag", "identity", push("refs/tags/canary"), tag),
            // Over the cap once decompressed, then already over it on the wire.
            (
                "small gzip",
                "gzip",
                gzip(push("refs/tags/canary"), Compression::fast()),
                tag,
            ),
            (
                "large gzip",
                "gzip",
                gzip(push("refs/heads/main"), Compression::none()),
                main,
            ),
            ("unreadable", "identity", body(b"canary"), ("push", "")),
        ] {
            let request = Request::builder()
                .method("POST")
                .uri("/org/repo.git/git-receive-pack")
                .header(header::AUTHORIZATION, basic_auth("member", "pw"))
                .header(header::CONTENT_ENCODING, encoding)
                .body(Body::from(body))
                .unwrap();
            let logs = CaptureGuard::start();
            let response = router(app.clone()).oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{label}");
            let event = audit_event(&logs.take());
            let expected = format!(
                r#"operation="{operation}" result="refused" person="member" subject="member" tenant="default" repo="org/repo"{target} refusal_codes="unauthorized""#
            );
            assert!(event.contains(&expected), "{label}: {event}");
            assert!(!event.contains("canary"), "{label}: {event}");
        }
        assert_eq!(git(&bare, &["for-each-ref"]), refs);
    }

    #[tokio::test]
    async fn a_declared_tagger_is_replaced_by_the_pusher_and_kept_when_already_right() {
        let root = TempDir::new("tagger");
        let (bare, work, address) = bob(&root, "mail").await;
        write_flag(&work, "tagged\n");
        commit_as_carole(&work, "tagged");
        accepted(&work, "HEAD:main", Some(BOB_MAIL)).await;
        assert!(run_git(&work, &["fetch", "-q"]).await.status.success());
        let main = git(&bare, &["rev-parse", "main"]);
        // Annotated tag `name` on bob's view of main, declared by `tagger`.
        let push_tag = |name: &'static str, tagger: &str| {
            let target = git(&work, &["rev-parse", "origin/main"]);
            let body = format!(
                "object {target}\ntype commit\ntag {name}\ntagger {tagger} 1700000000 -0930\n\nnotes\n\ntagger x\n"
            );
            let file = root.path().join(name);
            std::fs::write(&file, body).unwrap();
            let file = file.to_str().unwrap();
            let id = git(&work, &["hash-object", "-t", "tag", "-w", file]);
            git(&work, &["update-ref", &format!("refs/tags/{name}"), &id]);
            let work = work.clone();
            async move {
                let logs = CaptureGuard::start();
                let out = run_git(&work, &["push", "origin", name]).await;
                let stderr = String::from_utf8(out.stderr).unwrap();
                assert!(out.status.success(), "{stderr}");
                (id, stderr, logs.take())
            }
        };
        let upstream = |name: &str| {
            format!(
                "object {main}\ntype commit\ntag {name}\ntagger {BOB_MAIL} 1700000000 -0930\n\nnotes\n\ntagger x"
            )
        };

        let (declared, stderr, logs) =
            push_tag("v1", "Carole Petit <carole@example.invalid>").await;
        for text in [
            &format!("your authenticated identity {BOB_MAIL} as tagger"),
            "git fetch --force origin tag v1",
        ] {
            assert!(stderr.contains(text), "{text} missing from {stderr}");
        }
        assert!(!stderr.contains("gfct sync"), "{stderr}");
        assert!(logs.contains("author_rewritten=true"), "{logs}");
        assert_eq!(git(&bare, &["cat-file", "tag", "v1"]), upstream("v1"));
        // The command of the warning replaces the local tag with the recorded one.
        let fetch = ["fetch", "-q", "--force", "origin", "tag", "v1"];
        assert!(run_git(&work, &fetch).await.status.success());
        assert_ne!(git(&work, &["rev-parse", "v1"]), declared);
        let shown = git(&work, &["cat-file", "tag", "v1"]);
        assert!(
            shown.contains(&format!("tagger {BOB_MAIL} 1700000000 -0930\n")),
            "{shown}"
        );

        let (declared, stderr, logs) = push_tag("v2", BOB_MAIL).await;
        assert!(!stderr.contains("warning"), "{stderr}");
        assert!(logs.contains("author_rewritten=false"), "{logs}");
        assert_eq!(git(&bare, &["cat-file", "tag", "v2"]), upstream("v2"));
        let url = format!("http://bob:mail@{address}/org/repo.git");
        let listed = run_git(root.path(), &["ls-remote", &url, "refs/tags/v2"]).await;
        assert!(String::from_utf8(listed.stdout)
            .unwrap()
            .starts_with(&declared));
    }

    /// Merges `topic`, whose only commit reached the upstream with another author, as `admin`.
    /// Returns the merged commit's author and committer with their dates, and the source's date.
    async fn merge(strategy: &str) -> (String, String) {
        let root = TempDir::new("audit-merge");
        let (bare, _, address) = bob(&root, "pw").await;
        let seed = root.path().join("seed");
        commit_files(&seed, &[("public/pull.txt", Some("pull\n"))], "source");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
        let before = git(&bare, &["rev-parse", "main"]);
        let call = |item: Value, step: &str| {
            let nonce = format!("audit-merge-{strategy}-{step}-001");
            let caller = json!({"sub": "user_admin", "emails": ["admin@example.test"]});
            let body = json!({"repo_path": "org/repo", "caller": caller, "items": [item]});
            async move { signed_internal_post(address, body, &nonce).await.1 }
        };
        let mut item = json!({"source": "topic", "target": "main"});
        let current = call(item.clone(), "current").await;
        item["expected"] = current[0]["evidence"].clone();
        item["strategy"] = strategy.into();
        let prepared = call(item.clone(), "prepare").await;
        item["publish"] = prepared[0]["intended"].clone();

        let logs = CaptureGuard::start();
        let merged = call(item, "publish").await;
        assert_eq!(merged[0]["outcome"], "merged", "{merged}");
        let after = git(&bare, &["rev-parse", "main"]);
        assert_eq!(prepared[0]["intended"], after.as_str());
        let event = audit_event(&logs.take());
        for field in [
            r#"operation="merge" result="merged" person="admin" subject="user_admin""#,
            &format!(r#"default_branch=true head_before="{before}" head_after="{after}""#),
        ] {
            assert!(event.contains(field), "{field} missing from {event}");
        }
        for absent in ["example.test", "topic", "pull.txt"] {
            assert!(!event.contains(absent), "{absent} found in {event}");
        }
        (
            git(
                &bare,
                &["log", "-1", "--format=%an <%ae> %at|%cn <%ce> %ct", "main"],
            ),
            git(&bare, &["log", "-1", "--format=%ct", "topic"]),
        )
    }

    #[tokio::test]
    async fn squash_and_merge_commits_name_the_person_who_merged() {
        for strategy in ["squash", "merge"] {
            let (people, date) = merge(strategy).await;
            let admin = format!("admin <admin@example.test> {date}");
            assert_eq!(people, format!("{admin}|{admin}"), "{strategy}");
        }
    }

    #[tokio::test]
    async fn rebase_merges_keep_the_authors_already_upstream() {
        let (people, date) = merge("rebase").await;
        let source = format!("Test User <test@example.invalid> {date}");
        assert_eq!(people, format!("{source}|{source}"));
    }
}
