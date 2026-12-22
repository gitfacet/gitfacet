//! Exhaustive source-level route security gate.
//!
//! The gateway has several route surfaces assembled in different modules. Keeping the manifest
//! here makes adding a route an explicit security decision. The test scans the registrations and
//! fixed-path dispatchers so an unclassified route fails before deployment.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use gitacl_core::{
    AclStore, AuthenticatedIdentity, IdentityProvider, ProtectedResourceMetadata, RequestTarget,
    Resolution, Secret, TenantContext, TenantError, TenantResolver, Verdict,
};
use gitacl_gateway::{http_client, router, App, Gateway, GatewayConfig, Telemetry};
use gitfacet_engine::{sync::SyncOptions, EngineConfig, FacetEngine};
use tokio::net::TcpListener;

#[derive(Clone, Copy)]
struct RouteManifestTenant;

impl TenantResolver for RouteManifestTenant {
    fn name(&self) -> &'static str {
        "route-manifest"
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
struct RouteManifestIdentity;

impl IdentityProvider for RouteManifestIdentity {
    fn name(&self) -> &'static str {
        "route-manifest"
    }

    async fn identify(&self, _user: &str, _secret: &str) -> Verdict {
        Verdict::Refused("route manifest test identity is unused".to_string())
    }

    async fn is_ready(&self) -> bool {
        true
    }

    fn discovery(&self, _origin: &str) -> Option<ProtectedResourceMetadata> {
        None
    }
}

async fn start_live_gateway(secret: Option<&str>) -> SocketAddr {
    let root = std::env::temp_dir().join(format!(
        "gitfacet-route-manifest-{}-{}",
        std::process::id(),
        secret.is_some() as u8
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let cfg = GatewayConfig::from_lookup(|name| match name {
        "GITACL_STATE_DIR" => Some(root.join("state").to_string_lossy().into_owned()),
        "GITACL_CACHE_DIR" => Some(root.join("cache").to_string_lossy().into_owned()),
        "GITACL_LISTEN" => Some("127.0.0.1:0".to_string()),
        _ => None,
    })
    .unwrap();
    let facets = FacetEngine::new(EngineConfig {
        cache_root: PathBuf::from(&cfg.cache_dir),
        ..Default::default()
    });
    let policy = AclStore::with_source(
        facets.policy_store(Some(cfg.upstream_url.clone()), SyncOptions::default()),
    );
    let app = Arc::new(App::new(Gateway {
        cfg: cfg.clone(),
        tenants: RouteManifestTenant,
        identity: RouteManifestIdentity,
        policy,
        facets,
        http: http_client(&cfg).unwrap(),
        telemetry: Telemetry::disabled(),
        internal_api_secret: secret.map(Secret::new),
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router(app)).await.unwrap();
    });
    address
}

#[derive(Debug, Clone, Copy)]
struct RouteSpec {
    path: &'static str,
    surface: &'static str,
    auth_gate: &'static str,
    tenant_gate: &'static str,
    acl_gate: &'static str,
}

const GATEWAY_ROUTE_MANIFEST: &[RouteSpec] = &[
    RouteSpec {
        path: "/healthz",
        surface: "fixed",
        auth_gate: "none",
        tenant_gate: "none",
        acl_gate: "none",
    },
    RouteSpec {
        path: "/ready",
        surface: "fixed",
        auth_gate: "none",
        tenant_gate: "probe",
        acl_gate: "none",
    },
    RouteSpec {
        path: "/status",
        surface: "fixed",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "status",
    },
    RouteSpec {
        path: "/admin",
        surface: "fixed",
        auth_gate: "none",
        tenant_gate: "none",
        acl_gate: "404",
    },
    RouteSpec {
        path: "/",
        surface: "fixed",
        auth_gate: "none",
        tenant_gate: "none",
        acl_gate: "landing",
    },
    RouteSpec {
        path: "/.well-known/oauth-protected-resource",
        surface: "fixed",
        auth_gate: "none",
        tenant_gate: "none",
        acl_gate: "discovery",
    },
    RouteSpec {
        path: "/internal/cache-purge",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "purge",
        acl_gate: "purge",
    },
    RouteSpec {
        path: "/internal/facet/pulls",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "pulls",
    },
    RouteSpec {
        path: "/internal/facet/tree",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "tree",
    },
    RouteSpec {
        path: "/internal/facet/branches",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "branches",
    },
    RouteSpec {
        path: "/internal/facet/tags",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "tags",
    },
    RouteSpec {
        path: "/internal/facet/blob",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "blob",
    },
    RouteSpec {
        path: "/internal/facet/blobs",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "blobs",
    },
    RouteSpec {
        path: "/internal/facet/policy",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "policy",
    },
    RouteSpec {
        path: "/internal/facet/service-account",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "service-account",
    },
    RouteSpec {
        path: "/internal/repo/commit",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "push",
    },
    RouteSpec {
        path: "/internal/repo/bootstrap",
        surface: "internal",
        auth_gate: "hmac",
        tenant_gate: "resolve",
        acl_gate: "bootstrap",
    },
    RouteSpec {
        path: "/info/refs",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "advertise",
    },
    RouteSpec {
        path: "/git-upload-pack",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "upload",
    },
    RouteSpec {
        path: "/git-receive-pack",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "push",
    },
    RouteSpec {
        path: "/gitfacet/replay-check",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "replay-check",
    },
    RouteSpec {
        path: "/gitfacet/pulls",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "pulls",
    },
    RouteSpec {
        path: "/gitfacet/secrets",
        surface: "git",
        auth_gate: "basic",
        tenant_gate: "resolve",
        acl_gate: "secrets",
    },
];

fn quoted_after(line: &str, marker: &str) -> Option<String> {
    let tail = line.split_once(marker)?.1;
    let start = tail.find('"')? + 1;
    let end = tail[start..].find('"')? + start;
    Some(tail[start..end].to_string())
}

fn manifest_paths(surface: &str) -> BTreeSet<&'static str> {
    GATEWAY_ROUTE_MANIFEST
        .iter()
        .filter(|spec| spec.surface == surface)
        .map(|spec| spec.path)
        .collect()
}

fn registered_route_paths(source: &str) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    let mut remaining = source;
    while let Some(offset) = remaining.find(".route(") {
        let after_call = &remaining[offset + ".route(".len()..];
        let Some(quote) = after_call.find('"') else {
            break;
        };
        let after_quote = &after_call[quote + 1..];
        let Some(end) = after_quote.find('"') else {
            break;
        };
        paths.insert(after_quote[..end].to_string());
        remaining = &after_quote[end + 1..];
    }
    paths
}

#[test]
fn every_registered_route_is_classified_once() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    let proxy = std::fs::read_to_string(root.join("src/proxy.rs")).unwrap();
    let core = std::fs::read_to_string(root.join("../core/src/types.rs")).unwrap();

    let production_lib = lib
        .split_once("#[cfg(test)]")
        .map_or(lib.as_str(), |(production, _)| production);
    let registered = registered_route_paths(production_lib);
    let mut expected_registered: BTreeSet<String> = manifest_paths("internal")
        .into_iter()
        .map(str::to_string)
        .collect();
    expected_registered.insert("/healthz".into());
    expected_registered.insert("/ready".into());
    assert_eq!(
        registered, expected_registered,
        "router registrations changed without manifest review"
    );

    let mut fixed: BTreeSet<String> = proxy
        .lines()
        .filter(|line| line.contains("if path == ") && line.contains('"'))
        .filter_map(|line| quoted_after(line, "if path == "))
        .collect();
    fixed.insert("/.well-known/oauth-protected-resource".into());
    let expected_fixed: BTreeSet<String> = manifest_paths("fixed")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert_eq!(
        fixed, expected_fixed,
        "fixed gateway paths changed without manifest review"
    );

    let suffixes: BTreeSet<String> = core
        .lines()
        .skip_while(|line| !line.contains("pub const GIT_SUFFIXES"))
        .take_while(|line| !line.contains("];"))
        .filter_map(|line| quoted_after(line, ""))
        .collect();
    let expected_git: BTreeSet<String> = manifest_paths("git")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert_eq!(
        suffixes, expected_git,
        "GitService suffixes changed without manifest review"
    );

    for spec in GATEWAY_ROUTE_MANIFEST {
        assert!(
            !spec.auth_gate.is_empty() && !spec.tenant_gate.is_empty() && !spec.acl_gate.is_empty(),
            "incomplete security gates for {}",
            spec.path
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_router_enforces_manifest_authentication_and_no_store() {
    let public = start_live_gateway(None).await;
    let private = start_live_gateway(Some("route-manifest-secret-0123456789")).await;
    let client = reqwest::Client::new();
    let git_routes = [
        ("GET", "/org/repo.git/info/refs?service=git-upload-pack"),
        ("POST", "/org/repo.git/git-upload-pack"),
        ("POST", "/org/repo.git/git-receive-pack"),
        ("POST", "/org/repo.git/gitfacet/replay-check"),
        ("POST", "/org/repo.git/gitfacet/pulls"),
        ("POST", "/org/repo.git/gitfacet/secrets"),
    ];
    for (method, path) in git_routes {
        let response = client
            .request(method.parse().unwrap(), format!("http://{public}{path}"))
            .body(Vec::<u8>::new())
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "{path}"
        );
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store, private"),
            "{path}"
        );
    }

    for (path, expected) in [("/status", 404), ("/admin", 404)] {
        let response = client
            .get(format!("http://{public}{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected, "{path}");
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store, private"),
            "{path}"
        );
    }

    for path in ["/healthz", "/ready"] {
        let response = client
            .get(format!("http://{public}{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store, private"),
            "{path}"
        );
    }

    for route in GATEWAY_ROUTE_MANIFEST
        .iter()
        .filter(|route| route.surface == "internal")
    {
        assert_eq!(route.auth_gate, "hmac");
        let path = route.path;
        let public_response = client
            .post(format!("http://{public}{path}"))
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(
            public_response.status(),
            reqwest::StatusCode::NOT_FOUND,
            "{path}"
        );
        assert_eq!(
            public_response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store, private"),
            "{path}"
        );

        let private_response = client
            .post(format!("http://{private}{path}"))
            .header("content-type", "application/json")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(
            private_response.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "{path}"
        );
        assert_eq!(
            private_response
                .headers()
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store, private"),
            "{path}"
        );
    }
}
