//! `gitacl_gateway`: Git Smart HTTP gateway in front of josh-proxy (filtered fetch and
//! identity-controlled push), generic over its pluggable modules.
//!
//! Processing pipeline (plan §2.4): fixed routes, path (`RepoPath`), identity, tenant,
//! josh lease and hardening, permissions, relay. Binaries select the modules and call [`serve`].

pub mod config;
pub mod limits;
pub mod pktline;
pub mod proxy;
pub mod push;
pub mod readiness;
pub mod static_josh;
pub mod telemetry;

use std::future::IntoFuture;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Result;
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, Request, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use gitacl_core::{AclStore, IdentityProvider, JoshRuntime, PolicyStore, TenantResolver};
use gitacl_reference_repository::ReferenceGitService;
use tokio::sync::Semaphore;

/// Returns a process-local pseudonymous identifier for a sensitive log value.
///
/// The key is generated once per process, so identifiers are stable within one process while
/// remaining unlinkable across restarts. Only the first 64 bits of the keyed HMAC are logged.
pub fn log_id(value: &str) -> String {
    static KEY: OnceLock<ring::hmac::Key> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
            .expect("system random source unavailable")
    });
    let tag = ring::hmac::sign(key, value.as_bytes());
    let mut id = String::with_capacity(16);
    for byte in tag.as_ref().iter().take(8) {
        use std::fmt::Write;
        write!(&mut id, "{byte:02x}").expect("writing to String cannot fail");
    }
    id
}

pub use config::{GatewayConfig, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_PUSH_BYTES};
pub use limits::LimitsConfig;
pub use proxy::App;
pub use static_josh::StaticJosh;
pub use telemetry::Telemetry;

/// Assembled modules and shared configuration.
pub struct Gateway<T, I, P, J> {
    pub cfg: GatewayConfig,
    pub tenants: T,
    pub identity: I,
    pub policy: AclStore<P>,
    pub josh: J,
    pub http: reqwest::Client,
    /// Optional OpenTelemetry export ([`Telemetry::from_env`]); disabled by default.
    pub telemetry: Telemetry,
    /// Internal loopback upstream used by managed JoshPool. `None` preserves composed mode.
    pub reference_git: Option<Arc<ReferenceGitService>>,
}

/// HTTP client to josh: bounded timeouts, no redirects followed (SEC-05, SEC-20).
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
pub fn router<T, I, P, J>(app: Arc<App<T, I, P, J>>) -> axum::Router
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    let max = app.gw.cfg.limits.max_connections;
    let probes = app.clone();
    let connection_slots = Arc::new(Semaphore::new(max));
    let limited = axum::Router::new()
        .fallback(
            |axum::extract::State(app): axum::extract::State<Arc<App<T, I, P, J>>>,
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
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_LENGTH, 37)
            .header(header::RETRY_AFTER, "5")
            .body(body)
            .expect("valid busy response");
    };
    let response = next.run(request).await;
    drop(permit);
    response
}

/// Listens, serves, shuts down gracefully on SIGINT and SIGTERM, then calls `josh.shutdown()`.
///
/// Shutdown: on the first signal the listener is closed (new connections are refused) and the
/// requests in flight may finish for at most `GITACL_DRAIN_SECS`; past that delay the remaining
/// connections are dropped. Either way the function returns `Ok` (exit code 0), and managed
/// `josh-proxy` workers are stopped only afterwards via `josh.shutdown()`, so the requests drained
/// here can still reach them.
///
/// Before listening: prepares private state dir (removes push leftovers), configures max
/// duration of `git` commands. Background task: probes josh hardening on the fixed repository
/// returned by `tenants.probe()` (single-tenant), once per second until verified; an unhardened
/// josh aborts the process (exit code 2). Without a fixed repository, verification happens on
/// the first use of each josh instance.
pub async fn serve<T, I, P, J>(gw: Gateway<T, I, P, J>) -> Result<()>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    gw.cfg.prepare_state_dir()?;
    gitacl_core::gitcmd::set_timeout(gw.cfg.limits.git_timeout_secs);
    let listen = gw.cfg.listen;
    let app = Arc::new(App::new(gw));

    let probe = app.clone();
    tokio::spawn(async move { probe.hardening_probe().await });

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!(
        %listen,
        tenants = app.gw.tenants.name(),
        identity = app.gw.identity.name(),
        josh = app.gw.josh.name(),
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
    app.gw.josh.shutdown().await;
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
