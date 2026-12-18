//! Native gateway integration coverage with real in-process HTTP and local bare Git upstreams.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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
use tokio::io::AsyncWriteExt;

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

#[derive(Clone, Copy)]
struct TestIdentity;

impl IdentityProvider for TestIdentity {
    fn name(&self) -> &'static str {
        "test"
    }

    async fn identify(&self, person: &str, _secret: &str) -> Verdict {
        Verdict::Person(AuthenticatedIdentity {
            person: person.to_owned(),
            external_subject: person.to_owned(),
            issuer: None,
            email: None,
            machine: false,
            secret_id: None,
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

async fn start_gateway(
    root: &Path,
    upstream_url: &str,
) -> (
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
) {
    let cfg = gateway_config(root, upstream_url);
    start_gateway_with_config(cfg).await
}

async fn start_gateway_with_config(
    cfg: GatewayConfig,
) -> (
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
        tenants: SingleTestTenant {
            repo: "org/repo",
            branch: "main",
        },
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets: facets.clone(),
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new(SYNC_SECRET)),
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app_serving = app.clone();
    tokio::spawn(async move { axum::serve(listener, router(app_serving)).await.unwrap() });
    (addr, app, facets)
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
    let stale_out = git_cmd(&alice_stale, &["push", "origin", "HEAD:refs/heads/main"]);
    assert!(
        !stale_out.status.success(),
        "stale cmd.old push must be rejected"
    );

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
    let mut req_body = Vec::new();
    for oid in shallow_oids {
        pktline::push_data(&mut req_body, format!("shallow {oid}\n").as_bytes());
    }
    let cmd = format!("{old_oid} {new_oid} refs/heads/main\0report-status side-band-64k\n");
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

const SYNC_SECRET: &str = "test-internal-key-for-signed-facet-sync";

fn signed_sync(
    addr: SocketAddr,
    value: &serde_json::Value,
    nonce: &str,
    path: &str,
) -> reqwest::RequestBuilder {
    use ring::{digest, hmac};
    let body = value.to_string();
    let timestamp = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let hash = hex(digest::digest(&digest::SHA256, body.as_bytes()).as_ref());
    let canonical = format!("POST\n{path}\n{timestamp}\n{nonce}\n{hash}");
    let key = hmac::Key::new(hmac::HMAC_SHA256, SYNC_SECRET.as_bytes());
    let signature = hex(hmac::sign(&key, canonical.as_bytes()).as_ref());
    reqwest::Client::new()
        .post(format!("http://{addr}/internal/facet-push"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp)
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", format!("sha256={signature}"))
        .body(body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_sync_isolated_machine_projection_and_fast_forward() {
    use gitacl_core::{Secret, Sha256};
    use gitacl_gateway::facet_sync::{
        export_facet_to_isolated_bare, plan_sync_action, push_isolated_facet, Limits, SyncAction,
    };
    let root = TempDir::new("facet-sync");
    let (seed, bare, _, _) = seed_fixture_upstream(root.path());
    commit_files(&seed, &[
        (".org/users.yaml", None),
        (".org/identities.yaml", Some("version: 3\nidentities:\n  admin: {sub: user_a}\n  alice: {sub: user_b}\n  bob: {sub: user_c}\n  agent-ci: {type: service, sub: mch_ci}\n")),
        ("public/.permissions", Some("version: 2\ngrants:\n  agent-ci: read\n")),
    ], "bind machine");
    let hidden = commit_files(
        &seed,
        &[("secret/flag.txt", Some("hidden only"))],
        "private change",
    );
    let blob = git(&seed, &["rev-parse", "HEAD:secret/flag.txt"]);
    git(&seed, &["push", bare.to_str().unwrap(), "main"]);
    let upstream = start_upstream_http(bare.clone()).await;
    let (addr, _, engine) = start_gateway(root.path(), &format!("http://{upstream}")).await;
    let inspect = serde_json::json!({"operation":"inspect","repo":"org/repo","tenant_id":"default",
        "issuer":"https://auth.example","machine_id":"mch_ci","service_account_name":"agent-ci"});
    let path = "/internal/facet-push";
    let nonce = "shared-nonce-123456";
    let denied = signed_sync(addr, &inspect, nonce, "/internal/cache-purge")
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let response = signed_sync(addr, &inspect, nonce, path)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let first = response.json::<serde_json::Value>().await.unwrap();
    let snapshot = &first["snapshot"];
    assert_eq!(snapshot["main_head"], hidden);
    assert_eq!(
        signed_sync(addr, &inspect, nonce, path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let mut wrong = inspect.clone();
    wrong["machine_id"] = "mch_other".into();
    assert_eq!(
        signed_sync(addr, &wrong, "unknown-machine-1234", path)
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap(),
        serde_json::json!({"revoked":true})
    );
    let hash = Sha256::from_hex(snapshot["filter_hash"].as_str().unwrap()).unwrap();
    let tip = Oid::from_hex(snapshot["facet_tip"].as_str().unwrap()).unwrap();
    let key = TenantContext {
        id: "default".into(),
        repo: "org/repo".into(),
        branch: "main".into(),
    }
    .cache_key();
    let facets = engine.facets_repo_path(&key).await.unwrap();
    assert!(facets.join("objects/info/alternates").exists());
    assert!(!git(&facets, &["for-each-ref", "refs/facets-meta"]).is_empty());
    assert!(git_cmd(&facets, &["cat-file", "-e", &hidden])
        .status
        .success());
    let export = export_facet_to_isolated_bare(&facets, &hash, "main", tip, Limits::default())
        .await
        .unwrap();
    assert_eq!(
        git(export.path(), &["show", "main:public/readme.txt"]),
        "public v2"
    );
    assert_eq!(
        git(export.path(), &["for-each-ref", "--format=%(refname)"]),
        "refs/heads/main"
    );
    assert!(!export.path().join("objects/info/alternates").exists());
    let objects = git(export.path(), &["rev-list", "--all", "--objects"]);
    assert!(objects.contains(&tip.to_hex()));
    assert!(!objects.contains("secret/"));
    for id in [&hidden, &blob] {
        assert!(!objects.contains(id));
        assert!(!git_cmd(export.path(), &["cat-file", "-e", id])
            .status
            .success());
    }
    for (limits, reason) in [
        (
            Limits {
                pack_bytes: 12,
                ..Limits::default()
            },
            "pack exceeds",
        ),
        (
            Limits {
                objects: 1,
                ..Limits::default()
            },
            "object count",
        ),
        (
            Limits {
                blob_bytes: 1,
                ..Limits::default()
            },
            "blob exceeds",
        ),
    ] {
        let err = export_facet_to_isolated_bare(&facets, &hash, "main", tip, limits)
            .await
            .err()
            .unwrap();
        assert!(err.to_string().contains(reason), "{err}");
    }
    let token = Secret::new("FAKE_BEARER_SECRET");
    let failure = push_isolated_facet(
        &export,
        &format!("file://{}/{}", root.path().display(), token.expose()),
        &token,
    )
    .await
    .unwrap_err();
    assert!(!format!("{failure:?}").contains(token.expose()));
    let failure = push_isolated_facet(&export, "https://127.0.0.1:0/repo.git", &token)
        .await
        .unwrap_err();
    assert!(!format!("{failure:?}").contains(token.expose()));
    let remote = root.path().join("remote.git");
    git(root.path(), &["init", "--bare", remote.to_str().unwrap()]);
    let url = format!("file://{}", remote.display());
    push_isolated_facet(&export, &url, &token).await.unwrap();
    assert_eq!(git(&remote, &["rev-parse", "main"]), tip.to_hex());

    commit_files(
        &seed,
        &[("public/readme.txt", Some("public v3"))],
        "visible advance",
    );
    git(&seed, &["push", bare.to_str().unwrap(), "main"]);
    let mut next = inspect.clone();
    next["previous_filter_hash"] = hash.to_hex().into();
    next["previous_tip"] = tip.to_hex().into();
    let second = signed_sync(addr, &next, "next-advance-123456", path)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(second["action"], "push");
    assert_eq!(second["snapshot"]["filter_hash"], hash.to_hex());
    let new_tip = Oid::from_hex(second["snapshot"]["facet_tip"].as_str().unwrap()).unwrap();
    assert_ne!(new_tip, tip);
    let updated = export_facet_to_isolated_bare(&facets, &hash, "main", new_tip, Limits::default())
        .await
        .unwrap();
    push_isolated_facet(&updated, &url, &token).await.unwrap();
    assert_eq!(
        git(&remote, &["show", "main:public/readme.txt"]),
        "public v3"
    );
    assert!(push_isolated_facet(&export, &url, &token).await.is_err());
    assert!(!git_cmd(&remote, &["cat-file", "-e", &blob])
        .status
        .success());
    assert_eq!(
        plan_sync_action(Some("a"), "a", Some("t"), "t"),
        SyncAction::NoOp
    );
    assert_eq!(
        plan_sync_action(Some("a"), "b", Some("t"), "t"),
        SyncAction::RotateRepo
    );
    commit_files(
        &seed,
        &[(
            "secret/.permissions",
            Some("version: 2\ngrants:\n  agent-ci: read\n"),
        )],
        "expand machine rights",
    );
    git(&seed, &["push", bare.to_str().unwrap(), "main"]);
    let third = signed_sync(addr, &next, "changed-acl-123456", path)
        .send()
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(third["action"], "rotate");
    let mut stale = inspect;
    stale["operation"] = "push".into();
    stale["snapshot"] = snapshot.clone();
    assert_eq!(
        signed_sync(addr, &stale, "stale-request-12345", path)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
}
