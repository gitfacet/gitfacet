//! HTTP-level coverage for the internal facet read barrier.
//!
//! These tests deliberately use the real axum router and request verifier. The semantic read
//! matrix is exercised by the native push tests' materialized facet fixture, while this file keeps
//! the internal API's authentication and path guarantees independent of an upstream provider.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gitacl_core::{
    AclStore, AuthenticatedIdentity, IdentityProvider, ProtectedResourceMetadata, RequestTarget,
    Resolution, TenantContext, TenantError, TenantResolver, Verdict,
};
use gitacl_gateway::{http_client, router, App, Gateway, GatewayConfig, Telemetry};
use gitfacet_engine::{sync::SyncOptions, EngineConfig, FacetEngine};
use ring::{digest, hmac};
use serde_json::json;
use tokio::net::TcpListener;

#[path = "push_native_tests.rs"]
mod native;

static SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
struct NoTenant;

impl TenantResolver for NoTenant {
    fn name(&self) -> &'static str {
        "facet-read-tests"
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
struct TestIdentity;

impl IdentityProvider for TestIdentity {
    fn name(&self) -> &'static str {
        "facet-read-tests"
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

fn config(root: PathBuf) -> GatewayConfig {
    let mut vars = BTreeMap::new();
    vars.insert(
        "GITACL_STATE_DIR",
        root.join("state").to_string_lossy().into_owned(),
    );
    vars.insert(
        "GITACL_CACHE_DIR",
        root.join("cache").to_string_lossy().into_owned(),
    );
    vars.insert("GITACL_UPSTREAM_URL", "http://127.0.0.1:9".to_string());
    vars.insert("GITACL_LISTEN", "127.0.0.1:0".to_string());
    vars.insert("GITACL_PUSHES_PER_MINUTE", "1000".to_string());
    GatewayConfig::from_lookup(|name| vars.get(name).cloned()).unwrap()
}

async fn server() -> std::net::SocketAddr {
    let root = std::env::temp_dir().join(format!(
        "gitfacet-facet-read-tests-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let cfg = config(root);
    cfg.prepare_state_dir().unwrap();
    let facets = FacetEngine::new(EngineConfig {
        cache_root: cfg.cache_dir.clone(),
        ..Default::default()
    });
    let policy = facets
        .policy_store(None, SyncOptions::default())
        .local_only();
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: NoTenant,
        identity: TestIdentity,
        policy: AclStore::with_source(policy),
        facets,
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: Some(gitacl_core::Secret::new("facet-test-secret")),
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(app)).await.unwrap();
    });
    address
}

fn signed(path: &str, body: &str, timestamp: i64, nonce: &str, secret: &str) -> String {
    let hash = digest::digest(&digest::SHA256, body.as_bytes());
    let canonical = format!(
        "POST\n{path}\n{timestamp}\n{nonce}\n{}",
        hash.as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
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

fn request(
    address: std::net::SocketAddr,
    body: &str,
    timestamp: i64,
    nonce: &str,
    signature: Option<String>,
) -> reqwest::RequestBuilder {
    let client = reqwest::Client::new();
    let mut req = client
        .post(format!("http://{address}/internal/facet/tree"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .body(body.to_owned());
    if let Some(signature) = signature {
        req = req.header("x-gitfacet-signature", signature);
    }
    req
}

async fn facet_tree(
    address: std::net::SocketAddr,
    caller: &str,
    email: &str,
    nonce: &str,
) -> (reqwest::StatusCode, serde_json::Value) {
    let body = json!({"repo_path":"org/repo","branch":"main","caller":{"sub":format!("user_{caller}"),"emails":[email]}}).to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signature = signed(
        "/internal/facet/tree",
        &body,
        timestamp,
        nonce,
        "facet-test-secret",
    );
    let response = reqwest::Client::new()
        .post(format!("http://{address}/internal/facet/tree"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", signature)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let value = response.json().await.unwrap_or_else(|_| json!({}));
    (status, value)
}

async fn facet_blob(
    address: std::net::SocketAddr,
    caller: &str,
    email: &str,
    path: &str,
    nonce: &str,
) -> reqwest::StatusCode {
    let body = json!({"repo_path":"org/repo","branch":"main","caller":{"sub":format!("user_{caller}"),"emails":[email]},"path":path}).to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signature = signed(
        "/internal/facet/blob",
        &body,
        timestamp,
        nonce,
        "facet-test-secret",
    );
    reqwest::Client::new()
        .post(format!("http://{address}/internal/facet/blob"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", signature)
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
}

async fn facet_blobs(
    address: std::net::SocketAddr,
    paths: &[&str],
    nonce: &str,
) -> (reqwest::StatusCode, serde_json::Value) {
    let body = json!({"repo_path":"org/repo","branch":"main","caller":{"sub":"user_alice","emails":["alice@example.test"]},"paths":paths}).to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signature = signed(
        "/internal/facet/blobs",
        &body,
        timestamp,
        nonce,
        "facet-test-secret",
    );
    let response = reqwest::Client::new()
        .post(format!("http://{address}/internal/facet/blobs"))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", nonce)
        .header("x-gitfacet-signature", signature)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or_else(|_| json!({})))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_tree_http_returns_caller_scoped_materialized_views() {
    let fixture = native::facet_fixture().await;
    let (status, admin) = facet_tree(
        fixture.address,
        "admin",
        "admin@example.test",
        "facet-admin-000000",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(admin["status"], "ok");
    assert_eq!(admin["me"], "admin");
    assert_eq!(admin["is_repo_admin"], true);
    assert!(admin.get("upstream_head").is_none());
    assert!(admin["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["path"] == "secret/flag.txt"));

    let (status, alice) = facet_tree(
        fixture.address,
        "alice",
        "alice@example.test",
        "facet-alice-0000",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(alice["status"], "ok");
    assert_eq!(alice["me"], "alice");
    assert!(!alice["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["path"] == "secret/flag.txt"));

    let (status, absent) = facet_tree(
        fixture.address,
        "mallory",
        "mallory@example.test",
        "facet-mallory-00",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(absent["status"], "unlisted");
    assert_eq!(absent["me"], serde_json::Value::Null);
    assert!(absent["entries"].as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_blob_http_is_identical_for_hidden_and_missing_paths() {
    let fixture = native::facet_fixture().await;
    assert_eq!(
        facet_blob(
            fixture.address,
            "alice",
            "alice@example.test",
            "public/readme.txt",
            "blob-visible-000"
        )
        .await,
        200
    );
    for (index, path) in [
        "secret/flag.txt",
        ".org/users.yaml",
        "missing.md",
        "../secret.md",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            facet_blob(
                fixture.address,
                "alice",
                "alice@example.test",
                path,
                &format!("blob-hidden-{index:0>4}")
            )
            .await,
            404,
            "{path}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn facet_batch_http_uses_repo_path_and_nulls_hidden_or_missing_blobs() {
    let fixture = native::facet_fixture().await;
    let (status, value) = facet_blobs(
        fixture.address,
        &["public/readme.txt", "secret/flag.txt", "missing.md"],
        "batch-paths-000000",
    )
    .await;
    assert_eq!(status, 200);
    assert!(value["blobs"]["public/readme.txt"].is_object());
    assert!(value["blobs"]["secret/flag.txt"].is_null());
    assert!(value["blobs"]["missing.md"].is_null());
    let body = json!({"repo_path":"org/repo","branch":"main","caller":{"sub":"user_alice","emails":["alice@example.test"]},"paths":["eng//doc.md"]}).to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let signature = signed(
        "/internal/facet/blobs",
        &body,
        timestamp,
        "batch-invalid-0000",
        "facet-test-secret",
    );
    let response = reqwest::Client::new()
        .post(format!("http://{}/internal/facet/blobs", fixture.address))
        .header("content-type", "application/json")
        .header("x-gitfacet-timestamp", timestamp.to_string())
        .header("x-gitfacet-nonce", "batch-invalid-0000")
        .header("x-gitfacet-signature", signature)
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn facet_http_authentication_rejects_missing_invalid_stale_and_replayed_requests() {
    let address = server().await;
    let body =
        json!({"repo_path":"org/repo","branch":"main","caller":{"sub":"user_alice","emails":[]}})
            .to_string();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_eq!(
        request(address, &body, now, "missing-signature", None)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        request(
            address,
            &body,
            now,
            "bad-signature-000",
            Some("sha256=00".repeat(32))
        )
        .send()
        .await
        .unwrap()
        .status(),
        401
    );
    let stale = signed(
        "/internal/facet/tree",
        &body,
        now - 61,
        "stale-request-000",
        "facet-test-secret",
    );
    assert_eq!(
        request(address, &body, now - 61, "stale-request-000", Some(stale))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let nonce = "replay-request-000";
    let signature = signed(
        "/internal/facet/tree",
        &body,
        now,
        nonce,
        "facet-test-secret",
    );
    assert_eq!(
        request(address, &body, now, nonce, Some(signature.clone()))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        request(address, &body, now, nonce, Some(signature))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
}

#[tokio::test]
async fn facet_http_paths_reject_traversal_before_upstream_access() {
    let address = server().await;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    for (index, path) in ["../secret.md", "./README.md", "eng//doc.md", ""]
        .into_iter()
        .enumerate()
    {
        let body = json!({"repo_path":"org/repo","branch":"main","caller":{"sub":"user_alice","emails":[]},"path":path}).to_string();
        let nonce = format!("blob-path-{index:0>8}");
        let signature = signed(
            "/internal/facet/blob",
            &body,
            now,
            &nonce,
            "facet-test-secret",
        );
        let response = reqwest::Client::new()
            .post(format!("http://{address}/internal/facet/blob"))
            .header("content-type", "application/json")
            .header("x-gitfacet-timestamp", now.to_string())
            .header("x-gitfacet-nonce", &nonce)
            .header("x-gitfacet-signature", signature)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{path}");
    }
}
