// End-to-end HTTP integration tests for the internal facet read API.
//
// Spins up a real in-process axum gateway, `FacetEngine`, and bare Git Smart HTTP upstream
// so every status, isolation invariant, and metadata contract is verified over real HTTP.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use gitacl_core::{
    AclStore, AuthenticatedIdentity, FacetStore, IdentityProvider, Oid, ProtectedResourceMetadata,
    RequestTarget, Resolution, TenantContext, TenantError, TenantResolver, UpstreamAccess, Verdict,
};
use gitacl_gateway::pktline;
use gitacl_gateway::{http_client, router, App, Gateway, GatewayConfig, Telemetry};
use gitfacet_engine::{periods_codec, sync::SyncOptions, EngineConfig, FacetEngine};
use ring::{digest, hmac};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

const SECRET: &str = "facet-test-secret-0123456789abcdef";

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "gitfacet-facet-read-{label}-{}-{id}",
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

#[derive(Clone, Default)]
struct SingleTenant(Arc<std::sync::Mutex<Vec<Value>>>);

impl TenantResolver for SingleTenant {
    fn name(&self) -> &'static str {
        "facet-read-tests"
    }

    async fn resolve(
        &self,
        target: &RequestTarget<'_>,
        _identity: &AuthenticatedIdentity,
    ) -> Result<Resolution, TenantError> {
        if target.repo_path.as_str() != "org/repo" {
            return Err(TenantError::Unknown);
        }
        Ok(Resolution {
            tenant: TenantContext {
                id: "default".into(),
                repo: "org/repo".into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
        })
    }

    async fn notify_ci_push(
        &self,
        _: &TenantContext,
        _: &AuthenticatedIdentity,
        body: &[u8],
    ) -> Result<(), TenantError> {
        self.0
            .lock()
            .unwrap()
            .push(serde_json::from_slice(body).unwrap());
        Ok(())
    }

    async fn upstream_denied(&self, _tenant: &TenantContext) {}

    async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
        Ok(None)
    }
}

#[derive(Clone, Copy)]
struct TestIdentity(bool);

impl IdentityProvider for TestIdentity {
    fn name(&self) -> &'static str {
        if self.0 {
            "oidc"
        } else {
            "facet-read-tests"
        }
    }

    async fn identify(&self, person: &str, secret: &str) -> Verdict {
        if let ("gfct", Some((head, jti))) = (person, secret.split_once(':')) {
            return Verdict::Person(AuthenticatedIdentity {
                person: "agent-ci".into(),
                external_subject: "mch_ci".into(),
                issuer: Some("https://auth.example.test".into()),
                email: None,
                machine: true,
                secret_id: None,
                ci_scope: Some(gitacl_core::CiTokenScope {
                    job_id: "job".into(),
                    head_sha: head.into(),
                    workspace_id: if jti == "wrong-ws" {
                        "other"
                    } else {
                        "default"
                    }
                    .into(),
                    repo: if jti == "wrong-repo" {
                        "org/other"
                    } else {
                        "org/repo"
                    }
                    .into(),
                    jti: jti.into(),
                    single_use: true,
                }),
            });
        }
        Verdict::Person(AuthenticatedIdentity {
            person: person.to_owned(),
            external_subject: person.to_owned(),
            issuer: None,
            email: None,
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("HOME", dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit_files(dir: &Path, files: &[(&str, &str)], message: &str) -> String {
    for (rel, content) in files {
        let full = dir.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&full, content).unwrap();
        git(dir, &["add", "--", rel]);
    }
    git(
        dir,
        &[
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            message,
        ],
    );
    git(dir, &["rev-parse", "HEAD"])
}

async fn start_upstream_http(bare_repo: PathBuf) -> SocketAddr {
    async fn info_refs(State(repo): State<PathBuf>, req: Request<Body>) -> Response<Body> {
        if repo.join("deny").exists() {
            return Response::builder().status(403).body(Body::empty()).unwrap();
        }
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
        assert!(out.status.success());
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
        assert!(out.status.success());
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

pub struct Fixture {
    pub address: SocketAddr,
    app: Arc<
        App<
            SingleTenant,
            TestIdentity,
            gitfacet_engine::policy_store::NativePolicyStore,
            FacetEngine,
        >,
    >,
    facets: FacetEngine,
    pub head: String,
    _root: TempDir,
}

pub async fn start_fixture(empty: bool) -> Fixture {
    fixture_with_provider(empty, false).await
}

pub async fn fixture_with_provider(empty: bool, oidc: bool) -> Fixture {
    let root = TempDir::new(if empty { "empty" } else { "full" });
    let bare = root.path().join("upstream.git");
    let head = if empty {
        git(
            root.path(),
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        String::new()
    } else {
        let seed = root.path().join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        git(
            root.path(),
            &["init", "-q", "-b", "main", seed.to_str().unwrap()],
        );
        let head = commit_files(
            &seed,
            &[
                (
                    ".org/identities.yaml",
                    "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n    email: alice@example.test\n  bob:\n    type: user\n    sub: user_bob\n    email: bob@example.test\n  carol:\n    type: user\n    sub: user_carol\n    email: carol@example.test\n  dave:\n    type: user\n    sub: user_dave\n    email: dave@example.test\n  eve:\n    type: user\n    sub: user_eve\n    email: eve@example.test\n  agent-build:\n    type: service\n    sub: mch_build\n",
                ),
                (
                    ".org/groups/eng.yaml",
                    "version: 1\nmembers:\n  - bob\n  - dave\n",
                ),
                (
                    ".org/groups/ops.yaml",
                    "version: 1\nmembers:\n  - alice\n",
                ),
                (
                    ".permissions",
                    "version: 2\ngrants:\n  alice: admin\n  carol: read\n",
                ),
                (
                    "eng/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  alice: admin\n  dave: admin\n  \"@eng\": read\n",
                ),
                (
                    "secret/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  alice: admin\n",
                ),
                ("README.md", "# Root README\n"),
                ("eng/doc.md", "# Engineering Doc\n"),
                ("secret/flag.txt", "top secret payload\n"),
            ],
            "seed facet read matrix",
        );
        git(
            root.path(),
            &[
                "clone",
                "-q",
                "--bare",
                seed.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        head
    };

    let upstream_addr = start_upstream_http(bare).await;
    let mut vars = BTreeMap::new();
    vars.insert(
        "GITACL_STATE_DIR",
        root.path().join("state").to_string_lossy().into_owned(),
    );
    vars.insert(
        "GITACL_CACHE_DIR",
        root.path().join("cache").to_string_lossy().into_owned(),
    );
    vars.insert("GITACL_UPSTREAM_URL", format!("http://{upstream_addr}"));
    vars.insert("GITACL_LISTEN", "127.0.0.1:0".to_string());
    vars.insert("GITACL_PUSHES_PER_MINUTE", "1000".to_string());
    let cfg = GatewayConfig::from_lookup(|name| vars.get(name).cloned()).unwrap();
    cfg.prepare_state_dir().unwrap();

    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy_store = facets
        .policy_store(Some(cfg.upstream_url.clone()), SyncOptions::default())
        .with_max_branches(cfg.max_branches);
    let policy = AclStore::with_source(policy_store);
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: SingleTenant::default(),
        identity: TestIdentity(oidc),
        policy,
        facets: facets.clone(),
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new(SECRET)),
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app_serving = app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app_serving)).await.unwrap() });
    Fixture {
        address,
        app,
        facets,
        head,
        _root: root,
    }
}

fn sign(path: &str, body: &str, timestamp: i64, nonce: &str, secret: &str) -> String {
    let hash = digest::digest(&digest::SHA256, body.as_bytes());
    let hex_hash = hash
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let canonical = format!("POST\n{path}\n{timestamp}\n{nonce}\n{hex_hash}");
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, canonical.as_bytes());
    format!(
        "sha256={}",
        tag.as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub async fn post_signed(
    address: SocketAddr,
    path: &str,
    payload: Value,
    nonce: &str,
) -> (StatusCode, Value) {
    let body = payload.to_string();
    let timestamp = now_secs();
    let signature = sign(path, &body, timestamp, nonce, SECRET);
    let resp = reqwest::Client::new()
        .post(format!("http://{address}{path}"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", signature)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    let value = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    (status, value)
}

pub fn caller(name: &str) -> Value {
    json!({ "sub": format!("user_{name}"), "emails": [format!("{name}@example.test")] })
}

fn has_entry(tree: &Value, path: &str) -> bool {
    tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["path"] == path)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hmac_barrier_rejects_missing_invalid_stale_and_replayed_requests() {
    let fixture = start_fixture(true).await;
    let body =
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice") }).to_string();
    let now = now_secs();
    let client = reqwest::Client::new();
    let url = format!("http://{}/internal/facet/tree", fixture.address);

    // 1. Missing signature -> 401
    let res = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", "missing-sig-0001")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. Invalid signature -> 401
    let res = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", "invalid-sig-0001")
        .header(
            "x-gitfacet-signature",
            format!("sha256={}", "00".repeat(32)),
        )
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 3. Stale timestamp (>60 s) -> 401
    let stale_sig = sign(
        "/internal/facet/tree",
        &body,
        now - 61,
        "stale-ts-000001",
        SECRET,
    );
    let res = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", (now - 61).to_string())
        .header("x-gitfacet-nonce", "stale-ts-000001")
        .header("x-gitfacet-signature", stale_sig)
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 4. Replayed nonce -> 409
    let nonce = "replay-nonce-001";
    let sig = sign("/internal/facet/tree", &body, now, nonce, SECRET);
    let first = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", sig.clone())
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(
        first.status(),
        StatusCode::OK,
        "{}",
        first.text().await.unwrap()
    );
    let second = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", sig)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_branches_endpoint_returns_scoped_statuses_and_enforces_hmac() {
    let fixture = start_fixture(false).await;
    let seed = fixture._root.path().join("seed");
    let bare = fixture._root.path().join("upstream.git");
    for (branch, path, content) in [
        ("feature/eng", "eng/branch.md", "engineering branch\n"),
        ("feature/secret-only", "secret/branch.md", "secret branch\n"),
    ] {
        let work = fixture._root.path().join(branch.replace('/', "-"));
        git(
            fixture._root.path(),
            &[
                "clone",
                "-q",
                seed.to_str().unwrap(),
                work.to_str().unwrap(),
            ],
        );
        git(&work, &["checkout", "-q", "-b", branch, &fixture.head]);
        git(&work, &["rm", "-q", "-r", "--", "."]);
        commit_files(&work, &[(path, content)], branch);
        git(
            &work,
            &[
                "push",
                "-q",
                bare.to_str().unwrap(),
                &format!("HEAD:refs/heads/{branch}"),
            ],
        );
    }
    let orphan = fixture._root.path().join("orphan");
    git(
        fixture._root.path(),
        &[
            "clone",
            "-q",
            seed.to_str().unwrap(),
            orphan.to_str().unwrap(),
        ],
    );
    git(
        &orphan,
        &["checkout", "-q", "--orphan", "orphan/unanchored"],
    );
    git(&orphan, &["rm", "-q", "-r", "-f", "--", "."]);
    commit_files(&orphan, &[("eng/orphan.md", "unanchored\n")], "orphan");
    git(
        &orphan,
        &[
            "push",
            "-q",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/orphan/unanchored",
        ],
    );
    let path = "/internal/facet/branches";
    let body = json!({
        "repo_path": "org/repo",
        "caller": caller("alice")
    })
    .to_string();
    let now = now_secs();
    let client = reqwest::Client::new();
    let url = format!("http://{}{}", fixture.address, path);

    let missing = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", "branches-missing-01")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

    let invalid = client
        .post(&url)
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", now.to_string())
        .header("x-gitfacet-nonce", "branches-invalid-01")
        .header(
            "x-gitfacet-signature",
            format!("sha256={}", "00".repeat(32)),
        )
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);

    let (status, alice) = post_signed(
        fixture.address,
        path,
        json!({ "repo_path": "org/repo", "caller": caller("alice") }),
        "branches-alice-01",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "alice={alice}");
    assert_eq!(alice["status"], "ok");
    assert_eq!(alice["default_branch"], "main");
    let alice_branches = alice["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|branch| branch["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        alice_branches,
        ["main", "feature/eng", "feature/secret-only"]
    );
    assert!(alice["branches"]
        .as_array()
        .unwrap()
        .iter()
        .all(|branch| branch["facet_commit"]
            .as_str()
            .is_some_and(|oid| oid.len() == 40)));

    let (status, bob) = post_signed(
        fixture.address,
        path,
        json!({ "repo_path": "org/repo", "caller": caller("bob") }),
        "branches-bob-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "bob={bob}");
    assert_eq!(bob["status"], "ok");
    let bob_branches = bob["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|branch| branch["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(bob_branches, ["main", "feature/eng"]);

    let (status, eve) = post_signed(
        fixture.address,
        path,
        json!({ "repo_path": "org/repo", "caller": caller("eve") }),
        "branches-eve-001",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "eve={eve}");
    assert_eq!(eve["status"], "empty");
    assert!(eve["branches"].as_array().unwrap().is_empty());

    let (status, unlisted) = post_signed(
        fixture.address,
        path,
        json!({ "repo_path": "org/repo", "caller": caller("mallory") }),
        "branches-unlisted-1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "unlisted={unlisted}");
    assert_eq!(unlisted["status"], "unlisted");
    assert!(unlisted["branches"].as_array().unwrap().is_empty());

    let empty = start_fixture(true).await;
    let (status, empty_repo) = post_signed(
        empty.address,
        path,
        json!({ "repo_path": "org/repo", "caller": caller("alice") }),
        "branches-empty-01",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "empty_repo={empty_repo}");
    assert_eq!(empty_repo["status"], "empty_repo");
    assert!(empty_repo["branches"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_personas_statuses_batches_and_revocation_fence_over_http() {
    let fixture = start_fixture(false).await;
    let addr = fixture.address;

    // 2. Subfolder-only user (bob): ONLY eng/**, caller_groups == ["eng"], zero .org/ or secret/
    let (status, bob_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob") }),
        "bob-tree-0000001",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "bob_tree={bob_tree}");
    assert_eq!(bob_tree["status"], "ok");
    assert_eq!(bob_tree["me"], "bob");
    assert_eq!(bob_tree["is_repo_admin"], false);
    assert_eq!(bob_tree["caller_groups"], json!(["eng"]));
    assert!(bob_tree["directory_summary"].is_null());
    assert!(has_entry(&bob_tree, "eng/doc.md"));
    assert!(!has_entry(&bob_tree, "README.md"));
    assert!(!has_entry(&bob_tree, "secret/flag.txt"));
    assert!(!has_entry(&bob_tree, ".org/identities.yaml"));
    assert!(!has_entry(&bob_tree, ".org/groups/eng.yaml"));
    assert!(bob_tree.get("upstream_head").is_none());

    let (status, bob_ok) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob"), "path": "eng/doc.md" }),
        "bob-blob-ok-0001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(bob_ok["content_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(String::from_utf8(decoded).unwrap(), "# Engineering Doc\n");

    let mut hidden_bodies = Vec::new();
    for (i, path) in [
        "secret/flag.txt",
        ".org/identities.yaml",
        ".org/groups/eng.yaml",
        "missing.md",
    ]
    .into_iter()
    .enumerate()
    {
        let (st, body) = post_signed(
            addr,
            "/internal/facet/blob",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob"), "path": path }),
            &format!("bob-hide-{i:0>7}"),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "path {path}");
        hidden_bodies.push(body);
    }
    for body in &hidden_bodies[1..] {
        assert_eq!(body, &hidden_bodies[0]);
    }

    // 3. Root non-admin reader (carol): ADR-001 .org/ readable, secret/ closed and 404
    let (status, carol_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("carol") }),
        "carol-tree-00001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(carol_tree["status"], "ok");
    assert_eq!(carol_tree["me"], "carol");
    assert_eq!(carol_tree["is_repo_admin"], false);
    assert!(has_entry(&carol_tree, "README.md"));
    assert!(has_entry(&carol_tree, ".org/identities.yaml"));
    assert!(has_entry(&carol_tree, ".org/groups/eng.yaml"));
    assert!(!has_entry(&carol_tree, "secret/flag.txt"));

    for (i, path) in [".org/identities.yaml", ".org/groups/eng.yaml"]
        .into_iter()
        .enumerate()
    {
        let (st, _) = post_signed(
            addr,
            "/internal/facet/blob",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("carol"), "path": path }),
            &format!("carol-org-{i:0>6}"),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "ADR-001 root reader must read {path}");
    }
    let (st, _) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("carol"), "path": "secret/flag.txt" }),
        "carol-sec-000001",
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 4. Repo admin (alice): full tree, policy_files, directory_summary (no group_members), no upstream_head
    let (status, alice_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice") }),
        "alice-tree-00001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(alice_tree["status"], "ok");
    assert_eq!(alice_tree["is_repo_admin"], true);
    assert!(has_entry(&alice_tree, "secret/flag.txt"));
    assert!(alice_tree["policy_files"][".org/groups/eng.yaml"].is_string());
    assert!(alice_tree["policy_files"][".org/groups/ops.yaml"].is_string());
    assert!(alice_tree["directory_summary"]
        .get("group_members")
        .is_none());
    assert_eq!(
        alice_tree["directory_summary"]["hidden_parent_dirs"],
        json!([])
    );
    assert!(!alice_tree.to_string().contains("upstream_head"));

    // 5. Folder admin (dave): eng/** only, directory_summary.hidden_parent_dirs == ["eng"], no group_members, no .org/ or secret/
    let (status, dave_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("dave") }),
        "dave-tree-000001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dave_tree["status"], "ok");
    assert_eq!(dave_tree["is_repo_admin"], false);
    assert!(has_entry(&dave_tree, "eng/doc.md"));
    assert!(!has_entry(&dave_tree, "secret/flag.txt"));
    assert!(!has_entry(&dave_tree, ".org/identities.yaml"));
    assert!(dave_tree["policy_files"].get(".permissions").is_none());
    assert!(!dave_tree["policy_files"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.starts_with(".org/")));
    assert!(dave_tree["directory_summary"]
        .get("group_members")
        .is_none());
    assert_eq!(dave_tree["caller_groups"], json!(["eng"]));
    assert_eq!(
        dave_tree["directory_summary"]["hidden_parent_dirs"],
        json!(["eng"])
    );
    for (i, path) in [
        ".org/identities.yaml",
        ".org/groups/ops.yaml",
        "secret/flag.txt",
    ]
    .into_iter()
    .enumerate()
    {
        let (st, _) = post_signed(
            addr,
            "/internal/facet/blob",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("dave"), "path": path }),
            &format!("dave-hide-{i:0>6}"),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
    }

    // 6. Batch /internal/facet/blobs with snake_case repo_path
    let (status, batch) = post_signed(
        addr,
        "/internal/facet/blobs",
        json!({
            "repo_path": "org/repo",
            "branch": "main",
            "caller": caller("bob"),
            "paths": ["eng/doc.md", "secret/flag.txt", "missing.md"]
        }),
        "bob-batch-000001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(batch["blobs"]["eng/doc.md"].is_object());
    assert!(batch["blobs"]["secret/flag.txt"].is_null());
    assert!(batch["blobs"]["missing.md"].is_null());

    let (bad_batch_status, _) = post_signed(
        addr,
        "/internal/facet/blobs",
        json!({
            "repo_path": "org/repo",
            "branch": "main",
            "caller": caller("bob"),
            "paths": ["eng//doc.md"]
        }),
        "bob-batch-bad-01",
    )
    .await;
    assert_eq!(bad_batch_status, StatusCode::BAD_REQUEST);

    // 7. Path traversal rejected on single blob
    for (i, path) in ["../secret.md", "./README.md", "eng//doc.md", ""]
        .into_iter()
        .enumerate()
    {
        let (st, _) = post_signed(
            addr,
            "/internal/facet/blob",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice"), "path": path }),
            &format!("traversal-{i:0>6}"),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{path}");
    }

    // 8. Unlisted caller (mallory) -> status "unlisted"
    let (status, mallory_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("mallory") }),
        "mallory-tree-001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mallory_tree["status"], "unlisted");
    assert!(mallory_tree["me"].is_null());
    assert!(mallory_tree["entries"].as_array().unwrap().is_empty());
    let (st, _) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("mallory"), "path": "eng/doc.md" }),
        "mallory-blob-001",
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 9. Listed caller with zero grants (eve) -> status "empty"
    let (status, eve_tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("eve") }),
        "eve-tree-0000001",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(eve_tree["status"], "empty");
    assert_eq!(eve_tree["me"], "eve");
    assert!(eve_tree["entries"].as_array().unwrap().is_empty());
    let (st, _) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("eve"), "path": "eng/doc.md" }),
        "eve-blob-0000001",
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 11. Armed revocation fence on bob's facet fails closed on both tree and blob
    let session = gitacl_core::RepoSession::native(
        TenantContext {
            id: "default".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        UpstreamAccess::default(),
        String::new(),
    );
    let view = fixture
        .app
        .gw
        .policy
        .view_native_at(&session, &fixture.head, "bob")
        .await
        .unwrap()
        .expect("bob view");
    let periods = periods_codec::from_native_view(&view, |c| Oid::from_hex(c).ok());
    let facet_key = gitacl_core::FacetKey {
        repo: session.cache_key(),
        filter_hash: periods.filter_hash,
    };
    fixture
        .facets
        .arm_revocation_fence(&facet_key)
        .await
        .unwrap();

    let (fenced_tree_status, _) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob") }),
        "bob-fenced-tree1",
    )
    .await;
    assert_ne!(fenced_tree_status, StatusCode::OK);

    let (fenced_blob_status, _) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob"), "path": "eng/doc.md" }),
        "bob-fenced-blob1",
    )
    .await;
    assert_ne!(fenced_blob_status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_blob_expected_commit_pins_are_atomic_and_hide_unauthorized_resources() {
    let fixture = start_fixture(false).await;
    let (tree_status, tree) = post_signed(
        fixture.address,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice") }),
        "pin-tree-0000001",
    )
    .await;
    assert_eq!(tree_status, StatusCode::OK);
    let commit = tree["facet_commit"].as_str().unwrap();
    let (matching, _) = post_signed(
        fixture.address,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice"), "path": "README.md", "expected_facet_commit": commit }),
        "pin-match-0000001",
    )
    .await;
    assert_eq!(matching, StatusCode::OK);
    let (malformed, _) = post_signed(
        fixture.address,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice"), "path": "README.md", "expected_facet_commit": "not-an-oid" }),
        "pin-bad-00000001",
    )
    .await;
    assert_eq!(malformed, StatusCode::BAD_REQUEST);
    let (stale, _) = post_signed(
        fixture.address,
        "/internal/facet/blobs",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice"), "paths": ["README.md"], "expected_facet_commit": "0".repeat(40) }),
        "pin-stale-0000001",
    )
    .await;
    assert_eq!(stale, StatusCode::CONFLICT);
    let (hidden, _) = post_signed(
        fixture.address,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("bob"), "path": "secret/flag.txt", "expected_facet_commit": "0".repeat(40) }),
        "pin-hidden-0000001",
    )
    .await;
    assert_eq!(hidden, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_upstream_repo_returns_empty_repo_status_and_404_blob() {
    let fixture = start_fixture(true).await;
    let (status, tree) = post_signed(
        fixture.address,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice") }),
        "empty-repo-tree1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "empty_tree={tree}");
    assert_eq!(tree["status"], "empty_repo");
    assert!(tree["me"].is_null());
    assert!(tree["entries"].as_array().unwrap().is_empty());

    let (blob_status, _) = post_signed(
        fixture.address,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "main", "caller": caller("alice"), "path": "README.md" }),
        "empty-repo-blob1",
    )
    .await;
    assert_eq!(blob_status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_default_branch_reads_enforce_main_policy_and_missing_hidden_equivalence() {
    let root = TempDir::new("branches");
    let seed = root.path().join("seed");
    let bare = root.path().join("upstream.git");
    std::fs::create_dir_all(&seed).unwrap();
    git(
        root.path(),
        &["init", "-q", "-b", "main", seed.to_str().unwrap()],
    );
    commit_files(
        &seed,
        &[
            (
                ".org/identities.yaml",
                "version: 3\nidentities:\n  alice:\n    type: user\n    sub: user_alice\n    email: alice@example.test\n  bob:\n    type: user\n    sub: user_bob\n    email: bob@example.test\n  eve:\n    type: user\n    sub: user_eve\n    email: eve@example.test\n",
            ),
            (
                ".org/groups/eng.yaml",
                "version: 1\nmembers:\n  - bob\n",
            ),
            (
                ".permissions",
                "version: 2\ngrants:\n  alice: admin\n",
            ),
            (
                "eng/.permissions",
                "version: 2\ninherit: false\ngrants:\n  alice: admin\n  \"@eng\": read\n",
            ),
            (
                "secret/.permissions",
                "version: 2\ninherit: false\ngrants:\n  alice: admin\n",
            ),
            ("eng/doc.md", "# Engineering Doc\n"),
            ("secret/flag.txt", "top secret payload\n"),
        ],
        "seed main",
    );

    // Visible feature branch for bob & alice
    git(&seed, &["checkout", "-q", "-b", "feature/eng"]);
    commit_files(
        &seed,
        &[("eng/feature.md", "# Feature Doc\n")],
        "add eng feature doc",
    );

    // Hidden-only branch for bob (only secret/ remains, no eng/ files)
    git(
        &seed,
        &["checkout", "-q", "-b", "feature/secret-only", "main"],
    );
    git(&seed, &["rm", "-q", "-r", "eng"]);
    commit_files(
        &seed,
        &[("secret/only.txt", "secret only\n")],
        "keep only secret files",
    );

    // Orphan unanchored branch (no common ancestor with main)
    git(&seed, &["checkout", "-q", "--orphan", "orphan/unanchored"]);
    git(&seed, &["rm", "-q", "-rf", "."]);
    commit_files(
        &seed,
        &[("eng/orphan.md", "# Orphan Doc\n")],
        "orphan commit",
    );
    git(&seed, &["checkout", "-q", "main"]);

    git(
        root.path(),
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );

    let upstream_addr = start_upstream_http(bare).await;
    let mut vars = BTreeMap::new();
    vars.insert(
        "GITACL_STATE_DIR",
        root.path().join("state").to_string_lossy().into_owned(),
    );
    vars.insert(
        "GITACL_CACHE_DIR",
        root.path().join("cache").to_string_lossy().into_owned(),
    );
    vars.insert("GITACL_UPSTREAM_URL", format!("http://{upstream_addr}"));
    vars.insert("GITACL_LISTEN", "127.0.0.1:0".to_string());
    vars.insert("GITACL_PUSHES_PER_MINUTE", "1000".to_string());
    let cfg = GatewayConfig::from_lookup(|name| vars.get(name).cloned()).unwrap();
    cfg.prepare_state_dir().unwrap();

    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy_store = facets
        .policy_store(Some(cfg.upstream_url.clone()), SyncOptions::default())
        .with_max_branches(cfg.max_branches);
    let policy = AclStore::with_source(policy_store);
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: SingleTenant::default(),
        identity: TestIdentity(false),
        policy,
        facets: facets.clone(),
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new(SECRET)),
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });

    // Bob can read visible feature/eng tree & blob, while secret/ stays hidden
    let (status, tree) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob") }),
        "bob-feat-tree-01",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "tree={tree}");
    let paths: Vec<&str> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert!(paths.contains(&"eng/feature.md"), "paths={paths:?}");
    assert!(!paths.iter().any(|p| p.starts_with("secret")));

    let (status, blob) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "eng/feature.md" }),
        "bob-feat-blob-01",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "blob={blob}");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(blob["content_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(decoded, b"# Feature Doc\n");

    let (secret_status, _) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "secret/flag.txt" }),
        "bob-feat-blob-02",
    )
    .await;
    assert_eq!(secret_status, StatusCode::NOT_FOUND);

    // Absent, hidden-only, and orphan/suspended non-default branches return identical 404 on tree & blob
    let (missing_tree_st, missing_tree_body) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "does-not-exist", "caller": caller("bob") }),
        "bob-missing-t001",
    )
    .await;
    let (hidden_tree_st, hidden_tree_body) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "feature/secret-only", "caller": caller("bob") }),
        "bob-hidden-t0001",
    )
    .await;
    let (orphan_tree_st, orphan_tree_body) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "orphan/unanchored", "caller": caller("bob") }),
        "bob-orphan-t0001",
    )
    .await;
    assert_eq!(missing_tree_st, StatusCode::NOT_FOUND);
    assert_eq!(hidden_tree_st, missing_tree_st);
    assert_eq!(orphan_tree_st, missing_tree_st);
    assert_eq!(hidden_tree_body, missing_tree_body);
    assert_eq!(orphan_tree_body, missing_tree_body);

    let (missing_blob_st, missing_blob_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "does-not-exist", "caller": caller("bob"), "path": "secret/only.txt" }),
        "bob-missing-b001",
    )
    .await;
    let (hidden_blob_st, hidden_blob_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/secret-only", "caller": caller("bob"), "path": "secret/only.txt" }),
        "bob-hidden-b0001",
    )
    .await;
    let (orphan_blob_st, orphan_blob_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "orphan/unanchored", "caller": caller("bob"), "path": "eng/orphan.md" }),
        "bob-orphan-b0001",
    )
    .await;
    assert_eq!(missing_blob_st, StatusCode::NOT_FOUND);
    assert_eq!(hidden_blob_st, missing_blob_st);
    assert_eq!(orphan_blob_st, missing_blob_st);
    assert_eq!(hidden_blob_body, missing_blob_body);
    assert_eq!(orphan_blob_body, missing_blob_body);

    // Pin validation happens before path lookup, so a hidden and an absent path have the same
    // response for a stale pin. With a current pin, the single-path endpoint remains a uniform
    // 404 while the batch endpoint represents each missing value as JSON null.
    let stale_pin = "0".repeat(40);
    let (stale_hidden_st, stale_hidden_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "secret/flag.txt", "expected_facet_commit": stale_pin }),
        "bob-stale-hidden-1",
    )
    .await;
    let (stale_absent_st, stale_absent_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "missing.txt", "expected_facet_commit": "0".repeat(40) }),
        "bob-stale-absent-1",
    )
    .await;
    assert_eq!(stale_hidden_st, StatusCode::CONFLICT);
    assert_eq!(stale_absent_st, stale_hidden_st);
    assert_eq!(stale_absent_body, stale_hidden_body);

    let (current_hidden_st, current_hidden_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "secret/flag.txt" }),
        "bob-current-hidden-1",
    )
    .await;
    let (current_absent_st, current_absent_body) = post_signed(
        addr,
        "/internal/facet/blob",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "path": "missing.txt" }),
        "bob-current-absent-1",
    )
    .await;
    assert_eq!(current_hidden_st, StatusCode::NOT_FOUND);
    assert_eq!(current_absent_st, current_hidden_st);
    assert_eq!(current_absent_body, current_hidden_body);

    let (grouped_st, grouped_body) = post_signed(
        addr,
        "/internal/facet/blobs",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("bob"), "paths": ["secret/flag.txt", "missing.txt"] }),
        "bob-grouped-null-1",
    )
    .await;
    assert_eq!(grouped_st, StatusCode::OK);
    assert!(grouped_body["blobs"]["secret/flag.txt"].is_null());
    assert!(grouped_body["blobs"]["missing.txt"].is_null());

    // Zero-access listed member Eve receives identical 404 on feature/eng and absent branch
    let (eve_feat_st, eve_feat_body) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "feature/eng", "caller": caller("eve") }),
        "eve-feat-tree001",
    )
    .await;
    let (eve_miss_st, eve_miss_body) = post_signed(
        addr,
        "/internal/facet/tree",
        json!({ "repo_path": "org/repo", "branch": "does-not-exist", "caller": caller("eve") }),
        "eve-miss-tree001",
    )
    .await;
    assert_eq!(eve_feat_st, StatusCode::NOT_FOUND);
    assert_eq!(eve_miss_st, StatusCode::NOT_FOUND);
    assert_eq!(eve_feat_body, eve_miss_body);
}

async fn pr(f: &Fixture, who: &str, item: Value) -> Value {
    let nonce = format!(
        "pull-request-test-{:016}",
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let (status, result) = post_signed(
        f.address,
        "/internal/facet/pulls",
        json!({"repo_path":"org/repo","caller":caller(who),"items":[item]}),
        &nonce,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result[0].clone()
}

#[tokio::test]
async fn pull_visibility_uses_all_edges_and_retained_scope() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    commit_files(&seed, &[("eng/doc.md", "public edit")], "first");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    let query = json!({"source":"topic","target":"main"});
    let first = pr(&f, "bob", query.clone()).await;
    assert_eq!(first["patch"][0]["path"], "eng/doc.md", "{first}");
    // A CI check can read folders outside the diff. Its additional images use
    // file paths so the gateway checks the folder itself, including history.
    let mut check = first["evidence"].clone();
    check["images"][&f.head] = json!(["eng/doc.md", "eng/.permissions", "eng/.gitfacet/ci.yaml"]);
    let frozen_check =
        |inputs: &Value| json!({"source":"topic","target":"main","history":[inputs],"frozen":true});
    assert!(pr(&f, "bob", frozen_check(&check)).await.is_object());
    check["images"][&f.head]
        .as_array_mut()
        .unwrap()
        .push(json!("secret/.permissions"));
    assert!(pr(&f, "bob", frozen_check(&check)).await.is_null());
    assert!(pr(&f, "alice", frozen_check(&check)).await.is_object());
    commit_files(&seed, &[("secret/flag.txt", "classified")], "restricted");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    let mixed = pr(&f, "alice", query.clone()).await;
    assert_eq!(mixed["patch"].as_array().unwrap().len(), 2);
    assert!(pr(&f, "bob", query.clone()).await.is_null());
    assert!(pr(&f, "bob", json!({"source":"absent","target":"main"}))
        .await
        .is_null());
    commit_files(
        &seed,
        &[("secret/flag.txt", "top secret payload\n")],
        "undo",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    assert!(pr(&f, "bob", query.clone()).await.is_null());
    git(&bare, &["branch", "-D", "topic"]);
    let frozen =
        json!({"source":"topic","target":"main","history":[mixed["evidence"]],"frozen":true});
    assert!(pr(&f, "bob", frozen.clone()).await.is_null());
    assert!(pr(&f, "alice", frozen).await.is_object());
}

#[tokio::test]
async fn server_pull_merge_preserves_hidden_files_and_checks_both_tips() {
    for strategy in ["rebase", "squash", "merge"] {
        let f = start_fixture(false).await;
        let seed = f._root.path().join("seed");
        let bare = f._root.path().join("upstream.git");
        let source = commit_files(&seed, &[("eng/doc.md", "edited")], "feature");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
        let mut item = json!({"source":"topic","target":"main"});
        let current = pr(&f, "dave", item.clone()).await;
        item["expected"] = current["evidence"].clone();
        item["strategy"] = json!(strategy);
        let prepared = pr(&f, "dave", item.clone()).await;
        assert!(
            prepared["intended"].is_string(),
            "{strategy} {prepared} {current}"
        );
        assert_eq!(git(&bare, &["rev-parse", "main"]), f.head);
        item["publish"] = prepared["intended"].clone();
        assert_eq!(pr(&f, "dave", item.clone()).await["outcome"], "merged");
        assert_eq!(git(&bare, &["rev-parse", "main"]), prepared["intended"]);
        assert_eq!(git(&bare, &["rev-parse", "topic"]), source);
        assert_eq!(
            git(&bare, &["show", "main:secret/flag.txt"]),
            "top secret payload"
        );
        let parents = git(&bare, &["show", "-s", "--format=%P", "main"]);
        assert_eq!(
            parents.split_whitespace().count(),
            if strategy == "merge" { 2 } else { 1 }
        );
        assert_ne!(pr(&f, "dave", item).await["outcome"], "merged");
    }
}

#[tokio::test]
async fn pull_publication_refuses_a_moved_source_or_target() {
    for branch in ["topic", "main"] {
        let f = start_fixture(false).await;
        let seed = f._root.path().join("seed");
        let bare = f._root.path().join("upstream.git");
        commit_files(&seed, &[("eng/doc.md", "one")], "first");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
        let mut item = json!({"source":"topic","target":"main"});
        item["expected"] = pr(&f, "dave", item.clone()).await["evidence"].clone();
        item["strategy"] = json!("squash");
        item["publish"] = pr(&f, "dave", item.clone()).await["intended"].clone();
        assert!(item["publish"].is_string());
        if branch == "main" {
            git(&seed, &["reset", "--hard", &f.head]);
        }
        commit_files(&seed, &[("eng/another.md", "two")], "second");
        git(
            &seed,
            &[
                "push",
                "-q",
                bare.to_str().unwrap(),
                &format!("HEAD:{branch}"),
            ],
        );
        let before = git(&bare, &["show-ref"]);
        assert_eq!(pr(&f, "dave", item).await["outcome"], "refused");
        assert_eq!(git(&bare, &["show-ref"]), before);
    }
}

#[tokio::test]
async fn pull_move_and_deletion_require_the_old_image() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    git(&seed, &["mv", "secret/flag.txt", "eng/moved.md"]);
    commit_files(&seed, &[], "move");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    let query = json!({"source":"topic","target":"main"});
    assert!(pr(&f, "bob", query.clone()).await.is_null());
    let full = pr(&f, "alice", query).await;
    assert_eq!(full["patch"].as_array().unwrap().len(), 2);
    git(&bare, &["branch", "-D", "topic"]);
    let broken = json!({"source":"topic","target":"main","frozen":true,"history":[]});
    assert!(pr(&f, "alice", broken).await.is_null());
}

#[tokio::test]
async fn frozen_pull_obeys_current_groups_and_lost_history() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    commit_files(&seed, &[("eng/doc.md", "changed")], "edit");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    let query = json!({"source":"topic","target":"main"});
    let first = pr(&f, "bob", query).await;
    let frozen =
        json!({"source":"topic","target":"main","frozen":true,"history":[first["evidence"]]});
    assert!(pr(&f, "bob", frozen.clone()).await.is_object());
    git(&bare, &["branch", "-D", "topic"]);
    git(&seed, &["reset", "--hard", &f.head]);
    commit_files(
        &seed,
        &[(".org/groups/eng.yaml", "version: 1\nmembers:\n  - dave\n")],
        "remove reader",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    assert!(pr(&f, "bob", frozen.clone()).await.is_null());
    assert!(pr(&f, "dave", frozen.clone()).await.is_object());
    commit_files(
        &seed,
        &[(
            ".org/groups/eng.yaml",
            "version: 1\nmembers:\n  - bob\n  - dave\n",
        )],
        "grant again",
    );
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    assert!(pr(&f, "bob", frozen.clone()).await.is_null());
    let mut missing = frozen.clone();
    missing["history"][0]["images"] =
        json!({"1234567890123456789012345678901234567890":["eng/doc.md"]});
    assert!(pr(&f, "dave", missing).await.is_null());
}

#[tokio::test]
async fn pull_conflicts_and_policy_edits_fail_before_publication() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    commit_files(&seed, &[("eng/doc.md", "source")], "edit");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    git(&seed, &["reset", "--hard", &f.head]);
    commit_files(&seed, &[("eng/doc.md", "target")], "other");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    let mut query = json!({"source":"topic","target":"main"});
    query["expected"] = pr(&f, "dave", query.clone()).await["evidence"].clone();
    query["strategy"] = json!("merge");
    let before = git(&bare, &["show-ref"]);
    assert_eq!(pr(&f, "dave", query).await["outcome"], "refused");
    assert_eq!(git(&bare, &["show-ref"]), before);
    commit_files(
        &seed,
        &[(
            "eng/.permissions",
            "version: 2\ninherit: false\ngrants:\n  alice: admin\n  dave: admin\n  bob: admin\n",
        )],
        "side policy",
    );
    git(
        &seed,
        &["push", "-q", bare.to_str().unwrap(), "HEAD:policy"],
    );
    let mut policy = json!({"source":"policy","target":"main"});
    policy["expected"] = pr(&f, "bob", policy.clone()).await["evidence"].clone();
    policy["strategy"] = json!("squash");
    assert!(pr(&f, "bob", policy).await["intended"].is_null());
}

#[tokio::test]
async fn pull_binary_is_only_a_marker_and_target_only_edits_are_excluded() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    commit_files(&seed, &[("eng/image", "\0binary-content")], "image");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:topic"]);
    git(&seed, &["reset", "--hard", &f.head]);
    commit_files(&seed, &[("secret/flag.txt", "target only")], "unrelated");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);
    let snapshot = pr(&f, "bob", json!({"source":"topic","target":"main"})).await;
    assert_eq!(snapshot["patch"][0]["path"], "eng/image");
    assert!(!snapshot.to_string().contains("binary-content"));
    assert!(!snapshot.to_string().contains("secret/"));
}

#[tokio::test]
async fn pull_requires_a_unique_base_and_a_bounded_range() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    let left = commit_files(&seed, &[("eng/doc.md", "left")], "left");
    git(&seed, &["reset", "--hard", &f.head]);
    let right = commit_files(&seed, &[("eng/doc.md", "right")], "right");
    // Two independent merges with the same parents create two best bases.
    let tree = git(&seed, &["rev-parse", "HEAD^{tree}"]);
    let join = |a: &str, b: &str| {
        git(
            &seed,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.test",
                "commit-tree",
                &tree,
                "-p",
                a,
                "-p",
                b,
                "-m",
                "join",
            ],
        )
    };
    let a = join(&left, &right);
    let b = join(&right, &left);
    assert_eq!(
        git(&seed, &["merge-base", "--all", &a, &b]).lines().count(),
        2
    );
    git(
        &seed,
        &[
            "push",
            "-q",
            bare.to_str().unwrap(),
            &format!("{a}:refs/heads/alpha"),
            &format!("{b}:refs/heads/beta"),
        ],
    );
    let query = json!({"source":"alpha","target":"beta"});
    assert!(pr(&f, "alice", query).await.is_null());

    for i in 0..513 {
        std::fs::write(seed.join(format!("eng/entry-{i}")), "content").unwrap();
    }
    git(&seed, &["add", "eng"]);
    commit_files(&seed, &[], "large change");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:large"]);
    assert!(pr(&f, "alice", json!({"source":"large","target":"main"}))
        .await
        .is_null());
}

#[tokio::test]
async fn ci_shallow_fetch_is_pinned_filtered_and_single_use() {
    let f = start_fixture(false).await;
    let root = f._root.path();
    let seed = root.join("seed");
    let ids = std::fs::read_to_string(seed.join(".org/identities.yaml")).unwrap();
    commit_files(&seed, &[
        (".org/identities.yaml", &format!("{ids}  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_ci\n    iss: https://auth.example.test\n")),
        ("eng/.permissions", "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-ci: read\n"),
    ], "grant the CI machine engineering access");
    git(&seed, &["checkout", "-qb", "topic"]);
    let pin = commit_files(&seed, &[("eng/doc.md", "pinned\n")], "CI input");
    git(&seed, &["checkout", "-q", "main"]);
    commit_files(&seed, &[("eng/doc.md", "later\n")], "main advanced");
    git(&seed, &["push", "../upstream.git", "main", "topic"]);
    let url = format!("http://{}/org/repo.git", f.address);
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("gfct:{pin}:fetch"));
    let shell = |cwd: &Path, script: &str| {
        let mut cmd = tokio::process::Command::new("bash");
        cmd.current_dir(cwd)
            .env("auth", &auth)
            .env("CLONE_URL", &url)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_TRACE_CURL", "1")
            .args(["-euo", "pipefail", "-c", script]);
        cmd
    };
    let fetch = r#"git init source && cd source && git -c http.extraHeader="Authorization: Basic ${auth}" fetch --depth=1 "${CLONE_URL}" HEAD && git checkout --detach FETCH_HEAD"#;
    let result = shell(root, fetch).output().await.unwrap();
    let trace = String::from_utf8_lossy(&result.stderr);
    let requests: Vec<_> = trace
        .lines()
        .filter(|l| l.contains("=> Send header: GET ") || l.contains("=> Send header: POST "))
        .collect();
    eprintln!("{requests:#?}");
    assert!(result.status.success(), "{trace}");
    assert_eq!(
        requests
            .iter()
            .filter(|l| l.contains("GET /org/repo.git/info/refs?service=git-upload-pack"))
            .count(),
        1
    );
    assert!((1..=2).contains(
        &requests
            .iter()
            .filter(|l| l.contains("POST /org/repo.git/git-upload-pack"))
            .count()
    ));
    let source = root.join("source");
    assert_eq!(git(&source, &["show", "HEAD:eng/doc.md"]), "pinned");
    assert_eq!(git(&source, &["rev-list", "--count", "HEAD"]), "1");
    assert!(!source.join("secret").exists());
    assert!(!source.join("README.md").exists());
    let retry = root.join("retry");
    std::fs::create_dir(&retry).unwrap();
    for (cwd, script) in [
        (&retry, fetch),
        (
            &source,
            r#"git -c http.extraHeader="Authorization: Basic ${auth}" push "${CLONE_URL}" HEAD:main"#,
        ),
    ] {
        let out = shell(cwd, script).output().await.unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("403"));
    }
    let client = reqwest::Client::new();
    let advertise = |key: &str| {
        client
            .get(format!("{url}/info/refs?service=git-upload-pack"))
            .basic_auth("gfct", Some(format!("{pin}:{key}")))
    };
    for key in ["wrong-ws", "wrong-repo", "fetch"] {
        assert_eq!(advertise(key).send().await.unwrap().status(), 403);
    }
    for path in [
        "git-receive-pack",
        "gitfacet/pulls",
        "gitfacet/secrets",
        "gitfacet/replay-check",
    ] {
        assert_eq!(
            client
                .post(format!("{url}/{path}"))
                .basic_auth("gfct", Some(format!("{pin}:write")))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    // A client sending "done" immediately gets one pack, never a second.
    assert_eq!(advertise("single").send().await.unwrap().status(), 200);
    let mut single = Vec::new();
    let tip = git(&source, &["rev-parse", "HEAD"]);
    pktline::push_data(&mut single, format!("want {tip}\n").as_bytes());
    pktline::push_flush(&mut single);
    pktline::push_data(&mut single, b"done\n");
    for status in [200, 403] {
        let response = client
            .post(format!("{url}/git-upload-pack"))
            .basic_auth("gfct", Some(format!("{pin}:single")))
            .body(single.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        if status == 200 {
            assert!(response
                .bytes()
                .await
                .unwrap()
                .windows(4)
                .any(|s| s == b"PACK"));
        }
    }
    assert_eq!(advertise("bad-want").send().await.unwrap().status(), 200);
    let mut body = Vec::new();
    pktline::push_data(&mut body, format!("want {pin}\n").as_bytes());
    pktline::push_flush(&mut body);
    pktline::push_data(&mut body, b"done\n");
    assert_eq!(
        client
            .post(format!("{url}/git-upload-pack"))
            .basic_auth("gfct", Some(format!("{pin}:bad-want")))
            .body(body)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_tags_endpoint_lists_only_the_callers_tags_and_enforces_hmac() {
    let fixture = start_fixture(false).await;
    let seed = fixture._root.path().join("seed");
    let bare = fixture._root.path().join("upstream.git");
    let secret = commit_files(&seed, &[("secret/flag.txt", "v2\n")], "secret only");
    git(&seed, &["tag", "v1", &fixture.head]);
    git(&seed, &["tag", "secret-release", &secret]);
    git(
        &seed,
        &[
            "-c",
            "user.name=Release Bot",
            "-c",
            "user.email=bot@example.test",
            "tag",
            "-a",
            "-m",
            "Notes",
            "v1-notes",
            &fixture.head,
        ],
    );
    git(
        &seed,
        &["push", "-q", "--tags", bare.to_str().unwrap(), "HEAD:main"],
    );
    let path = "/internal/facet/tags";
    let request = |person: &str| json!({ "repo_path": "org/repo", "caller": caller(person) });

    let unsigned = reqwest::Client::new()
        .post(format!("http://{}{path}", fixture.address))
        .header("content-type", "application/json")
        .body(request("alice").to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);

    let names = |body: &Value| {
        body["tags"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tag| tag["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (_, alice) =
        post_signed(fixture.address, path, request("alice"), "tags-alice-000001").await;
    assert_eq!(names(&alice), ["secret-release", "v1", "v1-notes"]);
    let (status, bob) =
        post_signed(fixture.address, path, request("bob"), "tags-bob-00000001").await;
    assert_eq!((status, &bob["status"]), (StatusCode::OK, &json!("ok")));
    assert_eq!(names(&bob), ["v1", "v1-notes"]);
    assert!(!bob.to_string().contains(&fixture.head));
    let (light, notes) = (&bob["tags"][0], &bob["tags"][1]);
    assert_eq!(light["annotated"], false);
    assert_eq!(light["oid"], light["target_oid"]);
    assert_eq!(light["message"], Value::Null);
    assert_eq!(notes["annotated"], true);
    assert_eq!(notes["target_oid"], light["oid"]);
    assert_ne!(notes["oid"], notes["target_oid"]);
    assert_eq!(notes["message"], "Notes\n");
    assert!(notes["tagger"]
        .as_str()
        .unwrap()
        .starts_with("Release Bot <bot@example.test> "));

    for (person, expected) in [("eve", "empty"), ("mallory", "unlisted")] {
        let (status, body) = post_signed(
            fixture.address,
            path,
            request(person),
            &format!("tags-{person}-00000001"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({"status": expected, "default_branch": "main", "tags": []})
        );
    }
}

/// The read routes follow a link only inside the caller's facet: a member without rights on a hop
/// gets the answer of a missing path, for the link as for its target.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_reads_follow_a_symlink_only_inside_the_callers_facet() {
    let fixture = start_fixture(false).await;
    let seed = fixture._root.path().join("seed");
    for (link, target) in [
        ("eng/link.md", "doc.md"),
        ("eng/hop.md", "link.md"),
        ("eng/leak.txt", "../secret/flag.txt"),
        ("eng/outside", "/etc/passwd"),
    ] {
        std::os::unix::fs::symlink(target, seed.join(link)).unwrap();
        git(&seed, &["add", "--", link]);
    }
    commit_files(
        &seed,
        &[(
            ".permissions",
            "version: 2\nsymlinks: intra-facet\ngrants:\n  alice: admin\n  carol: read\n",
        )],
        "links",
    );
    let bare = fixture._root.path().join("upstream.git");
    git(&seed, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);

    // (caller, path, content served in base64, or None for the answer of a missing path)
    let cases = [
        ("bob", "eng/link.md", Some("IyBFbmdpbmVlcmluZyBEb2MK")),
        ("bob", "eng/hop.md", Some("IyBFbmdpbmVlcmluZyBEb2MK")),
        ("bob", "eng/leak.txt", None),
        ("bob", "eng/outside", None),
        ("bob", "eng/none.md", None),
        ("carol", "eng/link.md", None),
        ("carol", "eng/hop.md", None),
        ("eve", "eng/link.md", None),
        ("alice", "eng/link.md", Some("IyBFbmdpbmVlcmluZyBEb2MK")),
        ("alice", "eng/outside", None),
    ];
    let mut refusals = Vec::new();
    for (i, (name, path, expected)) in cases.into_iter().enumerate() {
        let (tree_status, tree) = post_signed(
            fixture.address,
            "/internal/facet/tree",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller(name) }),
            &format!("symlink-tree-{i:04}"),
        )
        .await;
        if tree_status == StatusCode::OK {
            assert_eq!(has_entry(&tree, path), expected.is_some(), "{name} {path}");
        }
        let (status, blob) = post_signed(
            fixture.address,
            "/internal/facet/blob",
            json!({ "repo_path": "org/repo", "branch": "main", "caller": caller(name), "path": path }),
            &format!("symlink-blob-{i:04}"),
        )
        .await;
        match expected {
            Some(text) => assert_eq!(blob["content_base64"], text, "{name} {path}: {blob}"),
            None => {
                assert_ne!(status, StatusCode::OK, "{name} {path}: {blob}");
                assert!(!blob.to_string().contains("secret"), "{blob}");
                if name == "bob" {
                    refusals.push((status, blob));
                }
            }
        }
    }
    assert!(refusals.windows(2).all(|pair| pair[0] == pair[1]));
}

/// A pull request built upstream may carry changes to a link its merger is not shown. Merging it
/// must leave that link as it is, whatever the strategy, while visible links stay editable.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_merge_never_touches_a_masked_symlink() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    let push = |refspec: &str| git(&seed, &["push", "-q", bare.to_str().unwrap(), refspec]);
    for (link, target) in [
        ("eng/link.md", "doc.md"),
        ("eng/leak", "../secret/flag.txt"),
    ] {
        std::os::unix::fs::symlink(target, seed.join(link)).unwrap();
        git(&seed, &["add", "--", link]);
    }
    let base = commit_files(
        &seed,
        &[(
            ".permissions",
            "version: 2\nsymlinks: intra-facet\ngrants:\n  alice: admin\n  carol: read\n",
        )],
        "links",
    );
    push("HEAD:main");

    // The link each branch removes, and the file it adds.
    let branches = [
        ("overwrite", "eng/leak", Some("eng/leak")),
        ("delete", "eng/leak", None),
        ("folder", "eng/leak", Some("eng/leak/file.md")),
        ("visible", "eng/link.md", Some("eng/link.md")),
    ];
    for (branch, link, file) in branches {
        git(&seed, &["reset", "-q", "--hard", &base]);
        git(&seed, &["rm", "-q", "--", link]);
        // A second file, so that the change is never only about the link.
        let mut files = vec![("eng/doc.md", "edited")];
        files.extend(file.map(|path| (path, "replaced")));
        commit_files(&seed, &files, branch);
        push(&format!("HEAD:{branch}"));
    }
    let prepare = |who: &'static str, branch: &'static str, strategy: &'static str| {
        let f = &f;
        async move {
            let mut item = json!({"source":branch,"target":"main"});
            item["expected"] = pr(f, who, item.clone()).await["evidence"].clone();
            assert!(item["expected"].is_object(), "{who} {branch}");
            item["strategy"] = json!(strategy);
            (pr(f, who, item.clone()).await, item)
        }
    };
    for strategy in ["rebase", "squash", "merge"] {
        for branch in ["overwrite", "delete", "folder"] {
            let (refused, _) = prepare("dave", branch, strategy).await;
            assert_eq!(
                refused,
                json!({"outcome":"refused"}),
                "dave {branch} {strategy}"
            );
            // Alice reads the target too: that facet shows the link, so Alice may repair it.
            let (prepared, _) = prepare("alice", branch, strategy).await;
            assert!(
                prepared["intended"].is_string(),
                "alice {branch} {strategy}: {prepared}"
            );
        }
    }
    assert_eq!(git(&bare, &["rev-parse", "main"]), base);

    let (prepared, mut item) = prepare("dave", "visible", "merge").await;
    item["publish"] = prepared["intended"].clone();
    assert_eq!(pr(&f, "dave", item).await["outcome"], "merged");
    let entry = |path: &str| git(&bare, &["ls-tree", "main", "--", path]);
    assert!(entry("eng/link.md").starts_with("100644 "));
    assert!(entry("eng/leak").starts_with("120000 "));
    assert_eq!(git(&bare, &["show", "main:eng/leak"]), "../secret/flag.txt");
}

/// The web app stores a pull request diff once and serves it to every reader, so no reader's
/// diff may carry the target of a link, even when that very reader can see it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_patch_never_shows_a_symlink_target() {
    let f = start_fixture(false).await;
    let seed = f._root.path().join("seed");
    let bare = f._root.path().join("upstream.git");
    let push = |refspec: &str| git(&seed, &["push", "-q", bare.to_str().unwrap(), refspec]);
    let link = |path: &str, target: &str| {
        let full = seed.join(path);
        let _ = std::fs::remove_file(&full);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, full).unwrap();
        git(&seed, &["add", "-A", "--", path]);
    };
    let secret = "../secret/flag.txt";
    link("eng/old", secret);
    link("eng/folder/link", "../../secret/flag.txt");
    let base = commit_files(&seed, &[("eng/file", "plain\n")], "links");
    push("HEAD:main");

    let marker = Some("Symbolic link change");
    // Expected diff of each path; None for an ordinary text diff.
    type Expected = Vec<(&'static str, Option<&'static str>)>;
    let cases: Vec<(&str, Expected)> = vec![
        ("create", vec![("eng/new", marker)]),
        ("edit", vec![("eng/old", marker)]),
        ("delete", vec![("eng/old", marker)]),
        ("link-to-file", vec![("eng/old", marker)]),
        ("file-to-link", vec![("eng/file", marker)]),
        // Git also matches what is below a path, on either side of the comparison.
        (
            "file-to-folder",
            vec![("eng/file", None), ("eng/file/link", marker)],
        ),
        (
            "folder-to-file",
            vec![("eng/folder", None), ("eng/folder/link", marker)],
        ),
    ];
    for (branch, expected) in cases {
        git(&seed, &["reset", "-q", "--hard", &base]);
        match branch {
            "create" => link("eng/new", secret),
            "edit" => link("eng/old", "./../secret/flag.txt"),
            "delete" => {
                git(&seed, &["rm", "-q", "--", "eng/old"]);
            }
            "link-to-file" => {
                git(&seed, &["rm", "-q", "--", "eng/old"]);
                std::fs::write(seed.join("eng/old"), "text\n").unwrap();
            }
            "file-to-link" => link("eng/file", secret),
            "file-to-folder" => {
                git(&seed, &["rm", "-q", "--", "eng/file"]);
                link("eng/file/link", "../../secret/flag.txt");
            }
            "folder-to-file" => {
                git(&seed, &["rm", "-rq", "--", "eng/folder"]);
                std::fs::write(seed.join("eng/folder"), "text\n").unwrap();
            }
            _ => unreachable!(),
        }
        git(&seed, &["add", "-A"]);
        commit_files(&seed, &[], branch);
        push(&format!("HEAD:{branch}"));
        for who in ["alice", "dave"] {
            let result = pr(&f, who, json!({"source":branch,"target":"main"})).await;
            assert!(
                !result.to_string().contains("secret"),
                "{who} {branch}: {result}"
            );
            let patch = result["patch"].as_array().unwrap();
            assert_eq!(patch.len(), expected.len(), "{who} {branch}: {result}");
            for (file, (path, diff)) in patch.iter().zip(&expected) {
                assert_eq!(file["path"], *path, "{who} {branch}");
                let text = file["diff"].as_str().unwrap();
                match diff {
                    Some(marker) => assert_eq!(text, *marker, "{who} {branch}"),
                    None => assert!(text.contains("@@ "), "{who} {branch}: {text}"),
                }
            }
        }
    }
}
