//! `gitacl_gateway`: Git Smart HTTP gateway backed by native materialized facets.

mod audit;
pub mod config;
pub mod facet_read;
mod internal_repo;
pub mod limits;
pub mod pktline;
pub mod proxy;
pub mod push;
pub mod readiness;
mod tags;
pub mod telemetry;

use std::future::IntoFuture;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Request, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use gitacl_core::{AclStore, FacetStore, IdentityProvider, PolicyStore, Secret, TenantResolver};
use tokio::sync::Semaphore;

pub use config::{GatewayConfig, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_PUSH_BYTES};
pub use gitacl_core::log_id;
pub use limits::LimitsConfig;
pub use proxy::App;
pub use telemetry::Telemetry;

pub(crate) const INTERNAL_FACET_TREE_MAX: usize = 2 * 1024 * 1024;
pub(crate) const INTERNAL_FACET_BLOB_MAX: usize = 2 * 1024 * 1024;
pub(crate) const INTERNAL_FACET_BLOBS_MAX: usize = 8 * 1024 * 1024;

/// Assembled modules and shared configuration.
pub struct Gateway<T, I, P, F> {
    pub cfg: GatewayConfig,
    pub tenants: T,
    pub identity: I,
    pub policy: AclStore<P>,
    pub facets: F,
    pub http: reqwest::Client,
    /// Optional OpenTelemetry export ([`Telemetry::from_env`]); disabled by default.
    pub telemetry: Telemetry,
    /// Secret shared with the web control plane for internal cache purge requests.
    pub internal_api_secret: Option<Secret>,
}

/// Shared HTTP client for upstream integrations with bounded timeouts and no redirects.
pub fn http_client(cfg: &GatewayConfig) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(cfg.limits.upstream_timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Gateway router: `/healthz` (liveness) and `/ready` (readiness, answered from memory) exempt
/// from limits, so that the host's probes are answered while requests fill the in-flight
/// request limit (SEC-05); everything else under that limit. Admission is deliberately
/// non-blocking. A saturated instance fails fast instead of queueing an unbounded number of
/// sockets behind the semaphore.
pub fn router<T, I, P, F>(app: Arc<App<T, I, P, F>>) -> axum::Router
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    let max = app.gw.cfg.limits.max_connections;
    let probes = app.clone();
    let connection_slots = Arc::new(Semaphore::new(max));
    let limited = axum::Router::new()
        .route(
            "/internal/facet/pulls",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_pulls(req).await
                },
            ),
        )
        .route(
            "/internal/cache-purge",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_purge(req).await
                },
            ),
        )
        .route(
            "/internal/facet/tree",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_tree(req).await
                },
            ),
        )
        .route(
            "/internal/facet/branches",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_branches(req).await
                },
            ),
        )
        .route(
            "/internal/facet/tags",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_tags(req).await
                },
            ),
        )
        .route(
            "/internal/facet/blob",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_blob(req).await
                },
            ),
        )
        .route(
            "/internal/facet/blobs",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_blobs(req).await
                },
            ),
        )
        .route(
            "/internal/facet/policy",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_policy(req).await
                },
            ),
        )
        .route(
            "/internal/facet/service-account",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_facet_service_account(req).await
                },
            ),
        )
        .route(
            "/internal/repo/commit",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_repo_commit(req).await
                },
            ),
        )
        .route(
            "/internal/repo/bootstrap",
            axum::routing::post(
                |State(app): State<Arc<App<T, I, P, F>>>, req: Request<Body>| async move {
                    app.internal_repo_bootstrap(req).await
                },
            ),
        )
        .fallback(
            |axum::extract::State(app): axum::extract::State<Arc<App<T, I, P, F>>>,
             req: axum::http::Request<axum::body::Body>| async move {
                telemetry::admitted();
                app.handle(req).await
            },
        )
        .layer(axum::middleware::from_fn_with_state(
            connection_slots,
            try_acquire_connection,
        ))
        .with_state(app.clone());
    // `/ready` is answered from memory, outside the limit, and still counted by telemetry.
    let ready = axum::Router::new().route(
        "/ready",
        axum::routing::any(move || {
            let app = probes.clone();
            async move { app.ready().await }
        }),
    );
    let (limited, ready) = if app.gw.telemetry.is_enabled() {
        let traced =
            axum::middleware::from_fn_with_state(app.gw.telemetry.clone(), telemetry::middleware);
        (limited.layer(traced.clone()), ready.layer(traced))
    } else {
        (limited, ready)
    };
    axum::Router::new()
        .route(
            "/healthz",
            axum::routing::get(|| async {
                (
                    [
                        (axum::http::header::CACHE_CONTROL, "no-store, private"),
                        (axum::http::header::VARY, "Authorization"),
                    ],
                    axum::body::Body::empty(),
                )
            }),
        )
        .merge(ready)
        .merge(limited)
}

async fn try_acquire_connection(
    State(slots): State<Arc<Semaphore>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let Ok(permit) = slots.try_acquire_owned() else {
        let body = Body::from("git-acl: instance busy, retry in 5 s\n");
        return crate::proxy::no_store(
            Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .header(header::CONTENT_LENGTH, 37)
                .header(header::RETRY_AFTER, "5")
                .body(body)
                .expect("valid busy response"),
        );
    };
    let response = next.run(request).await;
    drop(permit);
    response
}

/// Listens and serves, then shuts down gracefully on SIGINT and SIGTERM.
///
/// Shutdown: on the first signal the listener is closed (new connections are refused) and the
/// requests in flight may finish for at most `GITACL_DRAIN_SECS`; past that delay the remaining
/// connections are dropped. Either way the function returns `Ok` (exit code 0).
///
/// Before listening, prepares private state and configures the maximum duration of Git commands.
pub async fn serve<T, I, P, F>(gw: Gateway<T, I, P, F>) -> Result<()>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    F: FacetStore + 'static,
{
    gw.cfg.prepare_state_dir()?;
    gitacl_core::gitcmd::set_timeout(gw.cfg.limits.git_timeout_secs);
    let listen = gw.cfg.listen;
    let app = Arc::new(App::new(gw));

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(
        %listen,
        tenants = app.gw.tenants.name(),
        identity = app.gw.identity.name(),
        facets = "native",
        "git-acl ready"
    );
    let drain = Duration::from_secs(app.gw.cfg.drain_secs);
    let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, router(app.clone())).with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = stopping.send(());
    });
    // A push whose client left after its upstream write started runs on without a connection
    // (#85, `push::PushTask`): the drain also waits for every push permit to come back.
    let pushes = app.clone();
    let server = async move {
        server.into_future().await?;
        let all = pushes.limits.cfg.max_concurrent_pushes;
        while pushes.limits.available_pushes() < all {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    };
    drain_bounded(server, stopped, drain).await?;
    app.gw.telemetry.shutdown().await;
    Ok(())
}

/// Runs `server` until it ends by itself; once `stopping` fires (shutdown requested), waits at
/// most `drain` for it to finish draining, then drops it with whatever is still in flight.
async fn drain_bounded<F>(
    server: F,
    stopping: tokio::sync::oneshot::Receiver<()>,
    drain: Duration,
) -> std::io::Result<()>
where
    F: std::future::Future<Output = std::io::Result<()>>,
{
    tokio::pin!(server);
    let deadline = async {
        // A dropped sender means the server ended without a signal: the select below has
        // already returned the server's result.
        if stopping.await.is_ok() {
            tokio::time::sleep(drain).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        r = &mut server => r,
        _ = deadline => {
            tracing::warn!(
                drain_secs = drain.as_secs(),
                "shutdown: requests still in flight after the drain delay (GITACL_DRAIN_SECS); dropping them"
            );
            Ok(())
        }
    }
}

/// Graceful shutdown on SIGTERM (container) or SIGINT (terminal).
async fn shutdown_signal() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
    }
    tracing::info!("shutdown requested: refusing new connections, draining in-flight requests");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A push cannot pass for Git's pre-flight request (`Content-Length: 4`, admitted without
    /// a push permit): with `Transfer-Encoding: chunked` too, the server either refuses the
    /// request or drops the declared length before the handler sees it (#81).
    #[tokio::test]
    async fn chunked_body_never_keeps_a_declared_length() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(|req: axum::extract::Request| async move {
                let declared = req
                    .headers()
                    .get(axum::http::header::CONTENT_LENGTH)
                    .cloned();
                let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                    .await
                    .unwrap();
                format!("declared={declared:?} read={}", body.len())
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(
            b"POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\n\
              Connection: close\r\n\r\na\r\n0000000000\r\n0\r\n\r\n",
        )
        .await
        .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).await.unwrap();
        let status = out.split(' ').nth(1).unwrap_or("");
        assert!(
            status == "400" || (status == "200" && out.contains("declared=None read=10")),
            "{out}"
        );
    }

    #[tokio::test]
    async fn drain_waits_for_requests_in_flight() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        // Server that needs 50 ms to drain after the signal: ends well within a 5 s drain.
        let server = async move {
            let _ = tx.send(());
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        };
        let t0 = std::time::Instant::now();
        drain_bounded(server, rx, Duration::from_secs(5))
            .await
            .unwrap();
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(50) && took < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn drain_is_bounded() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        // A request that never ends: dropped after the drain delay.
        let server = async move {
            let _ = tx.send(());
            std::future::pending::<std::io::Result<()>>().await
        };
        let t0 = std::time::Instant::now();
        drain_bounded(server, rx, Duration::from_millis(200))
            .await
            .unwrap();
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(200) && took < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn server_error_without_signal_is_returned() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = async move {
            drop(tx);
            Err(std::io::Error::other("listener failed"))
        };
        assert!(drain_bounded(server, rx, Duration::from_secs(30))
            .await
            .is_err());
    }
}
