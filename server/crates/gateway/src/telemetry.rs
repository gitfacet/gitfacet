//! Compile-time telemetry boundary for the gateway.
//!
//! OpenTelemetry is only compiled when the `telemetry` feature is enabled. The public gateway
//! uses this module's no-op implementation, which contains no OTLP dependencies or `OTEL_*`
//! configuration handling.

#[cfg(feature = "telemetry")]
#[path = "telemetry_enabled.rs"]
mod enabled;

#[cfg(feature = "telemetry")]
pub use enabled::*;

#[cfg(not(feature = "telemetry"))]
mod disabled {
    use std::future::Future;
    use std::sync::Arc;
    use std::time::Instant;

    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{Method, Request, Response, StatusCode};
    use axum::middleware::Next;
    use gitacl_core::TenantContext;

    use crate::proxy::PROTECTED_RESOURCE_PATH;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Operation {
        Advertise,
        Upload,
        ReceiveAdvertise,
        ReceivePack,
        Probe,
        Discovery,
        NotFound,
    }

    impl Operation {
        pub fn classify(method: &Method, path: &str, query: Option<&str>) -> Self {
            if matches!(path, "/ready" | "/healthz")
                || (path == "/" && matches!(method, &Method::GET | &Method::HEAD))
            {
                return Self::Probe;
            }
            if path == PROTECTED_RESOURCE_PATH {
                return Self::Discovery;
            }
            match crate::proxy::parse_route_for_telemetry(method, path, query) {
                Some(Self::Advertise) => Self::Advertise,
                Some(Self::Upload) => Self::Upload,
                Some(Self::ReceiveAdvertise) => Self::ReceiveAdvertise,
                Some(Self::ReceivePack) => Self::ReceivePack,
                _ => Self::NotFound,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Phase {
        Queue,
        Authenticate,
        IdentityVerify(gitacl_core::observe::KeyCache),
        TenantResolve,
        JoshLease,
        Person,
        Head,
        Rules(gitacl_core::observe::CacheUse),
        View(gitacl_core::observe::CacheUse),
        Filter,
        JoshAdvertisement,
        RequestBody,
        JoshUpload,
        PushReceive,
        PushRun,
        PushReplay,
        Stream,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PhaseOutcome {
        Ok,
        Refused,
        Error,
        Aborted,
    }

    impl PhaseOutcome {
        pub fn of_status(status: StatusCode) -> Self {
            if status.is_server_error() {
                Self::Error
            } else if status.is_client_error() {
                Self::Refused
            } else {
                Self::Ok
            }
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) struct RepoIds {
        _tenant: String,
        _repo: String,
    }

    impl RepoIds {
        pub(crate) fn of(tenant: &TenantContext) -> Self {
            Self {
                _tenant: tenant.id.clone(),
                _repo: tenant.repo.clone(),
            }
        }
    }

    #[derive(Clone, Default)]
    pub struct Telemetry;

    impl Telemetry {
        pub fn disabled() -> Self {
            Self
        }
        pub fn from_env() -> Self {
            Self
        }
        pub fn is_enabled(&self) -> bool {
            false
        }
        pub async fn shutdown(&self) {}
        pub fn start(&self, _op: Operation) -> Option<Arc<RequestTrace>> {
            None
        }
    }

    impl std::fmt::Debug for Telemetry {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_tuple("Telemetry").field(&"disabled").finish()
        }
    }

    pub struct RequestTrace;

    impl RequestTrace {
        pub async fn run<F>(self: Arc<Self>, handler: F) -> Response<Body>
        where
            F: Future<Output = Response<Body>>,
        {
            let _ = self;
            handler.await
        }
    }

    pub(crate) async fn middleware(
        State(_telemetry): State<Telemetry>,
        req: Request<Body>,
        next: Next,
    ) -> Response<Body> {
        next.run(req).await
    }

    pub(crate) fn admitted() {}

    pub(crate) async fn timed<F, T>(_: Phase, fut: F, _: impl FnOnce(&T) -> PhaseOutcome) -> T
    where
        F: Future<Output = T>,
    {
        fut.await
    }

    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Deferred;

    pub(crate) async fn timed_response<F>(_: Phase, fut: F) -> Response<Body>
    where
        F: Future<Output = Response<Body>>,
    {
        let mut response = fut.await;
        response.extensions_mut().remove::<Deferred>();
        response
    }

    #[derive(Clone, Default)]
    pub(crate) struct Carried;

    pub(crate) fn carry() -> Carried {
        Carried
    }

    impl Carried {
        pub(crate) async fn scope<F: Future>(self, fut: F) -> F::Output {
            fut.await
        }
        pub(crate) fn record(&self, _: Phase, _: PhaseOutcome, _: Instant) {}
        pub(crate) fn set_outcome(&self, _: PhaseOutcome) {}
    }

    pub(crate) fn of_result<T>(r: &Result<T, Response<Body>>) -> PhaseOutcome {
        match r {
            Ok(_) => PhaseOutcome::Ok,
            Err(resp) => PhaseOutcome::of_status(resp.status()),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn of_response(r: &Response<Body>) -> PhaseOutcome {
        PhaseOutcome::of_status(r.status())
    }
    pub(crate) fn add_bytes_in(_: u64) {}
    pub(crate) fn repo(_: RepoIds) {}

    #[cfg(test)]
    pub(crate) use log_capture::{capture_logs, CaptureGuard};

    #[cfg(test)]
    mod log_capture {
        use std::cell::RefCell;

        thread_local! {
            static CAPTURE: RefCell<Option<tracing::Dispatch>> = const { RefCell::new(None) };
        }

        struct ToCurrentThread;

        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ToCurrentThread {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _: tracing_subscriber::layer::Context<'_, S>,
            ) {
                CAPTURE.with(|c| {
                    if let Some(capture) = c.borrow().as_ref() {
                        if capture.enabled(event.metadata()) {
                            capture.event(event);
                        }
                    }
                });
            }
        }

        pub(crate) struct CaptureGuard(Option<tracing::Dispatch>);

        impl Drop for CaptureGuard {
            fn drop(&mut self) {
                let previous = self.0.take();
                CAPTURE.with(|c| *c.borrow_mut() = previous);
            }
        }

        pub(crate) fn capture_logs(
            subscriber: impl tracing::Subscriber + Send + Sync + 'static,
        ) -> CaptureGuard {
            static GLOBAL: std::sync::Once = std::sync::Once::new();
            GLOBAL.call_once(|| {
                tracing::subscriber::set_global_default(
                    tracing_subscriber::layer::SubscriberExt::with(
                        tracing_subscriber::Registry::default(),
                        ToCurrentThread,
                    ),
                )
                .expect("no other global tracing subscriber in the gateway's unit tests");
            });
            let previous =
                CAPTURE.with(|c| c.borrow_mut().replace(tracing::Dispatch::new(subscriber)));
            CaptureGuard(previous)
        }
    }
}

#[cfg(not(feature = "telemetry"))]
pub use disabled::*;
