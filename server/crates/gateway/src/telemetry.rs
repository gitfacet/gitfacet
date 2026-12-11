//! Request telemetry exported with OpenTelemetry (OTLP over HTTP), bounded by construction.
//!
//! # Privacy boundary
//!
//! This module is the only place where the gateway produces telemetry. Its public API accepts
//! closed enums ([`Operation`], [`Phase`], [`PhaseOutcome`]), numbers, HTTP status codes, and
//! [`RepoIds`], which can only be built from the resolved [`TenantContext`] and keeps its
//! workspace id and `owner/name` repository path, nothing below repository level. No function
//! here takes an arbitrary string or a `Display` value, so a request path, a query string, a
//! header, a ref or branch name, a file path, a filter or a commit message cannot be passed in
//! without changing this module. The generic `tracing` log stream is never bridged to OTLP.
//! See `docs/observability.md` for the full list of what is exported.
//!
//! # Cost when disabled
//!
//! Without `OTEL_EXPORTER_OTLP_ENDPOINT`, [`Telemetry::from_env`] builds nothing: no exporter,
//! no connection, no background thread or task. The request path then does one `Option`
//! check per request and one task-local lookup per instrumented phase.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant, SystemTime};

use axum::body::{Body, Bytes};
use axum::http::{Method, Response, StatusCode};
use gitacl_core::observe::{self, CacheUse, KeyCache, Observer, Probe};
use gitacl_core::{parse_git_path, TenantContext};
use opentelemetry::metrics::{Counter, Histogram, Meter, MeterProvider as _, UpDownCounter};
use opentelemetry::trace::{
    Span as _, SpanKind, Status, TraceContextExt as _, Tracer as _, TracerProvider as _,
};
use opentelemetry::{Context, KeyValue};
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::trace::{Sampler, SdkTracer, SdkTracerProvider};
use opentelemetry_sdk::Resource;

use crate::proxy::{route, Route, PROTECTED_RESOURCE_PATH};

/// Name of the service in exported resources.
const SERVICE_NAME: &str = "gitfacet-gateway";
/// Export interval of the periodic metric reader.
const METRIC_INTERVAL: Duration = Duration::from_secs(60);
/// Timeout of one export request.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum wait for the final flush at shutdown.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
/// Spans kept in memory waiting for export; beyond this, new spans are dropped.
const SPAN_QUEUE: usize = 2048;
/// Largest response body read back from the OTLP receiver.
const MAX_RECEIVER_RESPONSE: usize = 64 * 1024;
/// Duration histogram bounds, in seconds.
const DURATION_BOUNDS: [f64; 14] = [
    0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0,
];
/// Byte-size histogram bounds.
const SIZE_BOUNDS: [f64; 10] = [
    256.0, 1024.0, 4096.0, 16384.0, 65536.0, 262144.0, 1048576.0, 4194304.0, 16777216.0, 67108864.0,
];

/// Request kind, derived from the Git Smart HTTP route. Closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `GET …/info/refs?service=git-upload-pack` (start of a clone, fetch or `ls-remote`).
    Advertise,
    /// `POST …/git-upload-pack` (objects of a clone or fetch).
    Upload,
    /// `GET …/info/refs?service=git-receive-pack` (start of a push).
    ReceiveAdvertise,
    /// `POST …/git-receive-pack` (the push itself).
    ReceivePack,
    /// `/ready` or `/healthz`.
    Probe,
    /// OAuth protected-resource discovery document.
    Discovery,
    /// Anything else (answered 404 or 414).
    NotFound,
}

impl Operation {
    /// Classifies a request from its method and URI, reading nothing else. The URI is only
    /// matched against the gateway's routes; no part of it is kept.
    pub fn classify(method: &Method, path: &str, query: Option<&str>) -> Operation {
        match path {
            "/ready" | "/healthz" => return Operation::Probe,
            PROTECTED_RESOURCE_PATH => return Operation::Discovery,
            _ => {}
        }
        match parse_git_path(path).map(|(_, suffix)| route(method, suffix, query)) {
            Some(Route::Advertise) => Operation::Advertise,
            Some(Route::Upload) => Operation::Upload,
            Some(Route::ReceiveAdvertise) => Operation::ReceiveAdvertise,
            Some(Route::ReceivePack) => Operation::ReceivePack,
            Some(Route::NotFound) | None => Operation::NotFound,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Operation::Advertise => "advertise",
            Operation::Upload => "upload",
            Operation::ReceiveAdvertise => "receive_advertise",
            Operation::ReceivePack => "receive_pack",
            Operation::Probe => "probe",
            Operation::Discovery => "discovery",
            Operation::NotFound => "not_found",
        }
    }
}

/// A measured step of a request. Closed set; each maps to one span name and one value of the
/// `phase` metric attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// `IdentityProvider::identify`, as seen by the gateway.
    Authenticate,
    /// OIDC token verification inside the identity module, with the key cache outcome.
    IdentityVerify(KeyCache),
    /// `TenantResolver::resolve`.
    TenantResolve,
    /// `JoshRuntime::lease`.
    JoshLease,
    /// Mapping of the identity to a name of `.org/users.yaml`.
    Person,
    /// Reading the branch tip through josh.
    Head,
    /// `AclStore::rules_at`, with the rules cache outcome.
    Rules(CacheUse),
    /// `AclStore::view_at`, with the view cache outcome.
    View(CacheUse),
    /// `App::filter_at`: permission resolution and compilation for one identity.
    Filter,
    /// Pinned advertisement read from josh (josh and upstream time together).
    JoshAdvertisement,
    /// Reading the client's request body.
    RequestBody,
    /// Upload-pack request to josh, until josh's response headers (josh and upstream time).
    JoshUpload,
    /// `POST git-receive-pack` handling as a whole.
    PushReceive,
    /// Push validation and upstream write (`run_push`).
    PushRun,
    /// Replay of the pushed commits onto the full tree (`replay_on`).
    PushReplay,
    /// Sending the response body, from the handler's return to the last byte or a drop.
    Stream,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Authenticate => "gateway.authenticate",
            Phase::IdentityVerify(_) => "identity.verify",
            Phase::TenantResolve => "tenant.resolve",
            Phase::JoshLease => "josh.lease",
            Phase::Person => "directory.person",
            Phase::Head => "upstream.head",
            Phase::Rules(_) => "acl.rules",
            Phase::View(_) => "acl.view",
            Phase::Filter => "acl.filter",
            Phase::JoshAdvertisement => "josh.advertisement",
            Phase::RequestBody => "request.body",
            Phase::JoshUpload => "josh.upload",
            Phase::PushReceive => "push.receive",
            Phase::PushRun => "push.run",
            Phase::PushReplay => "push.replay",
            Phase::Stream => "response.stream",
        }
    }

    /// Cache attribute of the phase, if it has one (fixed values).
    fn cache(self) -> Option<KeyValue> {
        match self {
            Phase::IdentityVerify(k) => Some(KeyValue::new(
                "key_cache",
                match k {
                    KeyCache::Hit => "hit",
                    KeyCache::Miss => "miss",
                    KeyCache::Refresh => "refresh",
                    KeyCache::Skipped => "none",
                },
            )),
            Phase::Rules(c) | Phase::View(c) => Some(KeyValue::new(
                "cache",
                match c {
                    CacheUse::Hit => "hit",
                    CacheUse::Miss => "miss",
                },
            )),
            _ => None,
        }
    }
}

/// Outcome of a phase. Closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseOutcome {
    Ok,
    /// The phase answered with a refusal (token refused, no access, push refused).
    Refused,
    Error,
    /// Interrupted before its end (response body dropped by the connection).
    Aborted,
}

impl PhaseOutcome {
    fn as_str(self) -> &'static str {
        match self {
            PhaseOutcome::Ok => "ok",
            PhaseOutcome::Refused => "refused",
            PhaseOutcome::Error => "error",
            PhaseOutcome::Aborted => "aborted",
        }
    }

    /// From the HTTP status the step produced: 2xx/3xx ok, 4xx refused, 5xx error.
    pub fn of_status(status: StatusCode) -> Self {
        if status.is_server_error() {
            PhaseOutcome::Error
        } else if status.is_client_error() {
            PhaseOutcome::Refused
        } else {
            PhaseOutcome::Ok
        }
    }
}

/// How a response body ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamEnd {
    /// Last byte handed to the connection.
    Completed,
    /// Body dropped before its end (client went away, connection closed).
    Dropped,
    /// The upstream stream failed mid-body.
    Error,
}

impl StreamEnd {
    fn as_str(self) -> &'static str {
        match self {
            StreamEnd::Completed => "completed",
            StreamEnd::Dropped => "dropped",
            StreamEnd::Error => "error",
        }
    }
}

/// Internal identifiers of the repository a request was resolved to: the workspace id
/// (`default` in single-tenant mode, a UUID in SaaS) and the upstream `owner/name`. Built only
/// from a resolved [`TenantContext`]; the branch is deliberately not kept.
#[derive(Debug, Clone)]
pub struct RepoIds {
    tenant: String,
    repo: String,
}

impl RepoIds {
    pub fn of(tenant: &TenantContext) -> Self {
        RepoIds {
            tenant: tenant.id.clone(),
            repo: tenant.repo.clone(),
        }
    }
}

/// Telemetry handle shared by the gateway. Cheap to clone; disabled unless configured.
#[derive(Clone, Default)]
pub struct Telemetry(Option<Arc<Enabled>>);

impl std::fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Telemetry")
            .field(&if self.0.is_some() {
                "enabled"
            } else {
                "disabled"
            })
            .finish()
    }
}

struct Enabled {
    tracer: SdkTracer,
    tracers: SdkTracerProvider,
    meters: SdkMeterProvider,
    m: Instruments,
}

struct Instruments {
    requests: Counter<u64>,
    duration: Histogram<f64>,
    phase: Histogram<f64>,
    bytes: Counter<u64>,
    body_size: Histogram<u64>,
    active: UpDownCounter<i64>,
}

impl Instruments {
    fn new(meter: &Meter) -> Self {
        Instruments {
            requests: meter
                .u64_counter("gitfacet.gateway.requests")
                .with_description("Requests handled, by operation and outcome")
                .build(),
            duration: meter
                .f64_histogram("gitfacet.gateway.request.duration")
                .with_unit("s")
                .with_description("Request duration, until the last response byte")
                .with_boundaries(DURATION_BOUNDS.to_vec())
                .build(),
            phase: meter
                .f64_histogram("gitfacet.gateway.phase.duration")
                .with_unit("s")
                .with_description("Duration of one request phase")
                .with_boundaries(DURATION_BOUNDS.to_vec())
                .build(),
            bytes: meter
                .u64_counter("gitfacet.gateway.bytes")
                .with_unit("By")
                .with_description("Body bytes received from or sent to Git clients")
                .build(),
            body_size: meter
                .u64_histogram("gitfacet.gateway.body.size")
                .with_unit("By")
                .with_description("Body size of one request or response")
                .with_boundaries(SIZE_BOUNDS.to_vec())
                .build(),
            active: meter
                .i64_up_down_counter("gitfacet.gateway.requests.active")
                .with_description("Requests in progress, including response streaming")
                .build(),
        }
    }
}

impl Telemetry {
    /// Disabled telemetry: every call is a no-op.
    pub fn disabled() -> Self {
        Telemetry(None)
    }

    /// Reads the standard OpenTelemetry variables:
    /// - `OTEL_EXPORTER_OTLP_ENDPOINT`: base URL of an OTLP/HTTP receiver (`/v1/traces` and
    ///   `/v1/metrics` are appended). Unset or empty: telemetry disabled. Must be `https://`,
    ///   or `http://` to a loopback address.
    /// - `OTEL_EXPORTER_OTLP_HEADERS`: `key=value,…` headers sent with every export
    ///   (authentication of hosted services); read by the exporter, never logged.
    /// - `OTEL_TRACES_SAMPLER_ARG`: fraction of requests whose spans are exported, `0` to `1`
    ///   (default `1`); decided from the random trace id. Metrics always count every request.
    ///
    /// Must be called inside the Tokio runtime.
    pub fn from_env() -> Self {
        let Some(endpoint) = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
        else {
            return Telemetry::disabled();
        };
        let ratio = sample_ratio(std::env::var("OTEL_TRACES_SAMPLER_ARG").ok().as_deref());
        match build_otlp(&endpoint, ratio) {
            Ok(t) => {
                tracing::info!(
                    target: "gitacl_gateway::telemetry",
                    sample_ratio = ratio,
                    "telemetry export enabled (OTLP/HTTP)"
                );
                t
            }
            Err(e) => {
                tracing::warn!(target: "gitacl_gateway::telemetry", "telemetry export disabled: {e}");
                Telemetry::disabled()
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.0.is_some()
    }

    /// Flushes pending spans and metrics, waiting at most a few seconds.
    pub async fn shutdown(&self) {
        let Some(e) = self.0.clone() else {
            return;
        };
        let flush = tokio::task::spawn_blocking(move || {
            let _ = e.tracers.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
            let _ = e.meters.shutdown_with_timeout(SHUTDOWN_TIMEOUT);
        });
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, flush).await.is_err() {
            tracing::warn!(target: "gitacl_gateway::telemetry", "telemetry flush timed out at shutdown");
        }
    }

    /// Starts the telemetry of one request. `None` when disabled.
    pub fn start(&self, op: Operation) -> Option<Arc<RequestTrace>> {
        let e = self.0.clone()?;
        let started = Instant::now();
        let cx = if op == Operation::Probe {
            // Probes are only counted: no span, no duration.
            Context::new()
        } else {
            let span = e
                .tracer
                .span_builder("gateway.request")
                .with_kind(SpanKind::Server)
                .with_attributes([KeyValue::new("operation", op.as_str())])
                .start_with_context(&e.tracer, &Context::new());
            Context::new().with_span(span)
        };
        e.m.active
            .add(1, &[KeyValue::new("operation", op.as_str())]);
        Some(Arc::new(RequestTrace {
            e,
            cx,
            op,
            started,
            started_at: SystemTime::now(),
            bytes_in: AtomicU64::new(0),
            finished: AtomicBool::new(false),
        }))
    }

    #[cfg(test)]
    pub(crate) fn with_exporters(
        spans: opentelemetry_sdk::trace::InMemorySpanExporter,
        metrics: opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) -> Self {
        let tracers = SdkTracerProvider::builder()
            .with_simple_exporter(spans)
            .with_resource(resource())
            .build();
        let meters = SdkMeterProvider::builder()
            .with_reader(opentelemetry_sdk::metrics::PeriodicReader::builder(metrics).build())
            .with_resource(resource())
            .build();
        Telemetry(Some(Arc::new(Enabled::new(tracers, meters))))
    }

    #[cfg(test)]
    pub(crate) fn flush(&self) {
        if let Some(e) = &self.0 {
            e.tracers.force_flush().unwrap();
            e.meters.force_flush().unwrap();
        }
    }
}

impl Enabled {
    fn new(tracers: SdkTracerProvider, meters: SdkMeterProvider) -> Self {
        let tracer = tracers.tracer("gitacl_gateway");
        let m = Instruments::new(&meters.meter("gitacl_gateway"));
        register_memory_gauge(&meters.meter("gitacl_gateway"));
        Enabled {
            tracer,
            tracers,
            meters,
            m,
        }
    }
}

fn resource() -> Resource {
    // Built without the environment detectors: only these two fixed attributes.
    Resource::builder_empty()
        .with_service_name(SERVICE_NAME)
        .with_attribute(KeyValue::new("service.version", env!("CARGO_PKG_VERSION")))
        .build()
}

fn sample_ratio(arg: Option<&str>) -> f64 {
    arg.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|r| (0.0..=1.0).contains(r))
        .unwrap_or(1.0)
}

pub(crate) fn build_otlp(endpoint: &str, ratio: f64) -> Result<Telemetry, String> {
    use opentelemetry_otlp::{Protocol, WithExportConfig as _, WithHttpConfig as _};

    let url = reqwest::Url::parse(endpoint).map_err(|_| "invalid OTEL_EXPORTER_OTLP_ENDPOINT")?;
    let loopback = match url.host_str() {
        Some("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback)) {
        return Err("OTEL_EXPORTER_OTLP_ENDPOINT must use https (http only to loopback)".into());
    }
    let rt = tokio::runtime::Handle::try_current().map_err(|_| "no Tokio runtime")?;
    let client = Arc::new(OtlpClient {
        http: reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(EXPORT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("HTTP client: {e}"))?,
        rt,
    });
    let spans = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(format!("{endpoint}/v1/traces"))
        .with_timeout(EXPORT_TIMEOUT)
        .with_shared_http_client(client.clone())
        .build()
        .map_err(|e| format!("span exporter: {e}"))?;
    let metrics = opentelemetry_otlp::MetricExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(format!("{endpoint}/v1/metrics"))
        .with_timeout(EXPORT_TIMEOUT)
        .with_shared_http_client(client)
        .build()
        .map_err(|e| format!("metric exporter: {e}"))?;
    let batch = opentelemetry_sdk::trace::BatchSpanProcessor::builder(spans)
        .with_batch_config(
            opentelemetry_sdk::trace::BatchConfigBuilder::default()
                .with_max_queue_size(SPAN_QUEUE)
                .with_max_export_batch_size(512)
                .with_scheduled_delay(Duration::from_secs(5))
                .build(),
        )
        .build();
    let tracers = SdkTracerProvider::builder()
        .with_span_processor(batch)
        // Root spans only (no incoming trace context is ever read): ratio of the trace id.
        .with_sampler(Sampler::TraceIdRatioBased(ratio))
        .with_resource(resource())
        .build();
    let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(metrics)
        .with_interval(METRIC_INTERVAL)
        .build();
    let meters = SdkMeterProvider::builder()
        .with_reader(reader)
        .with_resource(resource())
        .build();
    Ok(Telemetry(Some(Arc::new(Enabled::new(tracers, meters)))))
}

/// OTLP HTTP client on the gateway's own `reqwest` and `rustls`. The SDK's export threads are
/// not Tokio threads, so each request runs as a task on the gateway's runtime.
#[derive(Debug)]
struct OtlpClient {
    http: reqwest::Client,
    rt: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl opentelemetry_http::HttpClient for OtlpClient {
    async fn send_bytes(
        &self,
        request: opentelemetry_http::Request<Bytes>,
    ) -> Result<opentelemetry_http::Response<Bytes>, opentelemetry_http::HttpError> {
        let request = reqwest::Request::try_from(request)?;
        let http = self.http.clone();
        let (status, headers, body) = self
            .rt
            .spawn(async move {
                let mut resp = http.execute(request).await?;
                let status = resp.status();
                let headers = resp.headers().clone();
                let mut body = Vec::new();
                while let Some(chunk) = resp.chunk().await? {
                    if body.len() + chunk.len() > MAX_RECEIVER_RESPONSE {
                        break;
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok::<_, reqwest::Error>((status, headers, body))
            })
            .await??;
        let mut out = opentelemetry_http::Response::new(Bytes::from(body));
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        Ok(out)
    }
}

/// Resident memory of the process (Linux only: one read of `/proc/self/status` per export).
#[cfg(target_os = "linux")]
fn register_memory_gauge(meter: &Meter) {
    let _ = meter
        .u64_observable_gauge("process.memory.usage")
        .with_unit("By")
        .with_description("Resident memory of the gateway process")
        .with_callback(|g| {
            if let Some(rss) = resident_bytes() {
                g.observe(rss, &[]);
            }
        })
        .build();
}

#[cfg(not(target_os = "linux"))]
fn register_memory_gauge(_meter: &Meter) {}

#[cfg(target_os = "linux")]
fn resident_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Telemetry of one request in progress.
pub struct RequestTrace {
    e: Arc<Enabled>,
    /// Holds the request span (non-recording when not sampled, empty for probes).
    cx: Context,
    op: Operation,
    started: Instant,
    started_at: SystemTime,
    bytes_in: AtomicU64,
    /// Set once the request has been recorded (by [`Self::finish`] or on drop).
    finished: AtomicBool,
}

tokio::task_local! {
    static CURRENT: Arc<RequestTrace>;
}

impl RequestTrace {
    fn wall(&self, at: Instant) -> SystemTime {
        self.started_at + at.saturating_duration_since(self.started)
    }

    fn record_phase(&self, phase: Phase, outcome: PhaseOutcome, started: Instant, ended: Instant) {
        if self.op == Operation::Probe {
            return;
        }
        let mut attrs = vec![
            KeyValue::new("phase", phase.name()),
            KeyValue::new("outcome", outcome.as_str()),
        ];
        attrs.extend(phase.cache());
        self.e.m.phase.record(
            ended.saturating_duration_since(started).as_secs_f64(),
            &attrs,
        );
        if self.cx.span().span_context().is_sampled() {
            let mut span = self
                .e
                .tracer
                .span_builder(phase.name())
                .with_kind(SpanKind::Internal)
                .with_start_time(self.wall(started))
                .with_attributes(attrs)
                .start_with_context(&self.e.tracer, &self.cx);
            if outcome == PhaseOutcome::Error {
                span.set_status(Status::error(""));
            }
            span.end_with_timestamp(self.wall(ended));
        }
    }

    /// Runs the request handler with this trace as the current one (for [`timed`],
    /// [`add_bytes_in`], [`repo`] and the core probes), then wraps the response body so the
    /// request ends with its last byte.
    pub async fn run<F>(self: Arc<Self>, handler: F) -> Response<Body>
    where
        F: Future<Output = Response<Body>>,
    {
        let observer: Arc<dyn Observer> = self.clone();
        let response = CURRENT
            .scope(self.clone(), observe::scope(observer, handler))
            .await;
        let handled = Instant::now();
        let status = response.status();
        let (parts, body) = response.into_parts();
        let body = Body::new(CountedBody {
            inner: body,
            trace: Some(self),
            status,
            handled,
            bytes_out: 0,
        });
        Response::from_parts(parts, body)
    }

    fn finish(&self, status: StatusCode, handled: Instant, bytes_out: u64, end: StreamEnd) {
        if self.finished.swap(true, Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let op = self.op.as_str();
        let outcome = PhaseOutcome::of_status(status).as_str();
        let class = status_class(status);
        let m = &self.e.m;
        m.active.add(-1, &[KeyValue::new("operation", op)]);
        let attrs = [
            KeyValue::new("operation", op),
            KeyValue::new("outcome", outcome),
            KeyValue::new("http.status_class", class),
        ];
        m.requests.add(1, &attrs);
        if self.op == Operation::Probe {
            return;
        }
        let stream_outcome = match end {
            StreamEnd::Completed => PhaseOutcome::Ok,
            StreamEnd::Dropped => PhaseOutcome::Aborted,
            StreamEnd::Error => PhaseOutcome::Error,
        };
        self.record_phase(Phase::Stream, stream_outcome, handled, now);
        m.duration.record(
            now.saturating_duration_since(self.started).as_secs_f64(),
            &attrs,
        );
        let bytes_in = self.bytes_in.load(Ordering::Relaxed);
        for (direction, n) in [("in", bytes_in), ("out", bytes_out)] {
            let a = [
                KeyValue::new("operation", op),
                KeyValue::new("direction", direction),
            ];
            m.bytes.add(n, &a);
            m.body_size.record(n, &a);
        }
        let span = self.cx.span();
        span.set_attributes([
            KeyValue::new("outcome", outcome),
            KeyValue::new("http.status_class", class),
            KeyValue::new("http.response.status_code", i64::from(status.as_u16())),
            KeyValue::new("bytes_in", bytes_in as i64),
            KeyValue::new("bytes_out", bytes_out as i64),
            KeyValue::new("stream.end", end.as_str()),
        ]);
        if status.is_server_error() || end == StreamEnd::Error {
            span.set_status(Status::error(""));
        }
        span.end_with_timestamp(self.wall(now));
    }
}

impl Drop for RequestTrace {
    /// The handler was cancelled before producing a response (client gone): the request is
    /// counted as `aborted`, without status.
    fn drop(&mut self) {
        if self.finished.swap(true, Ordering::Relaxed) {
            return;
        }
        let op = self.op.as_str();
        self.e.m.active.add(-1, &[KeyValue::new("operation", op)]);
        self.e.m.requests.add(
            1,
            &[
                KeyValue::new("operation", op),
                KeyValue::new("outcome", PhaseOutcome::Aborted.as_str()),
            ],
        );
        let span = self.cx.span();
        span.set_attributes([
            KeyValue::new("outcome", PhaseOutcome::Aborted.as_str()),
            KeyValue::new("stream.end", StreamEnd::Dropped.as_str()),
        ]);
        span.end();
    }
}

impl Observer for RequestTrace {
    fn observe(&self, probe: Probe, started: Instant, ended: Instant) {
        let phase = match probe {
            Probe::IdentityVerify(k) => Phase::IdentityVerify(k),
            Probe::Rules(c) => Phase::Rules(c),
            Probe::View(c) => Phase::View(c),
        };
        self.record_phase(phase, PhaseOutcome::Ok, started, ended);
    }
}

fn status_class(status: StatusCode) -> &'static str {
    match status.as_u16() {
        100..=199 => "1xx",
        200..=299 => "2xx",
        300..=399 => "3xx",
        400..=499 => "4xx",
        _ => "5xx",
    }
}

/// Times `fut` as `phase` of the current request, with an outcome derived from its result.
/// Outside a traced request: awaits `fut` and nothing else.
pub(crate) async fn timed<F, T>(phase: Phase, fut: F, outcome: impl FnOnce(&T) -> PhaseOutcome) -> T
where
    F: Future<Output = T>,
{
    let Ok(trace) = CURRENT.try_with(Arc::clone) else {
        return fut.await;
    };
    let started = Instant::now();
    let r = fut.await;
    trace.record_phase(phase, outcome(&r), started, Instant::now());
    r
}

/// Outcome of a step that returns a ready response on failure.
pub(crate) fn of_result<T>(r: &Result<T, Response<Body>>) -> PhaseOutcome {
    match r {
        Ok(_) => PhaseOutcome::Ok,
        Err(resp) => PhaseOutcome::of_status(resp.status()),
    }
}

/// Outcome of a step that returns a response.
pub(crate) fn of_response(r: &Response<Body>) -> PhaseOutcome {
    PhaseOutcome::of_status(r.status())
}

/// Adds `n` bytes read from the client's request body to the current request. The caller
/// passes chunk lengths only.
pub(crate) fn add_bytes_in(n: u64) {
    let _ = CURRENT.try_with(|t| t.bytes_in.fetch_add(n, Ordering::Relaxed));
}

/// Attaches the workspace and repository identifiers to the current request span.
pub(crate) fn repo(ids: RepoIds) {
    let _ = CURRENT.try_with(|t| {
        t.cx.span().set_attributes([
            KeyValue::new("gitfacet.tenant.id", ids.tenant),
            KeyValue::new("gitfacet.repo", ids.repo),
        ])
    });
}

/// Response body that counts the bytes it yields (lengths only, never the content) and ends
/// the request's telemetry when the stream finishes, fails, or is dropped.
struct CountedBody {
    inner: Body,
    trace: Option<Arc<RequestTrace>>,
    status: StatusCode,
    handled: Instant,
    bytes_out: u64,
}

impl CountedBody {
    fn end(&mut self, end: StreamEnd) {
        if let Some(t) = self.trace.take() {
            t.finish(self.status, self.handled, self.bytes_out, end);
        }
    }
}

impl http_body::Body for CountedBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    self.bytes_out += data.len() as u64;
                }
                if self.inner.is_end_stream() {
                    self.end(StreamEnd::Completed);
                }
            }
            Poll::Ready(Some(Err(_))) => self.end(StreamEnd::Error),
            Poll::Ready(None) => self.end(StreamEnd::Completed),
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for CountedBody {
    fn drop(&mut self) {
        // An empty body may be dropped without ever being polled: that is a complete response.
        let end = if http_body::Body::is_end_stream(&self.inner) {
            StreamEnd::Completed
        } else {
            StreamEnd::Dropped
        };
        self.end(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_without_endpoint() {
        // `from_env` with the variable unset builds nothing.
        assert!(std::env::var_os("OTEL_EXPORTER_OTLP_ENDPOINT").is_none());
        assert!(!Telemetry::from_env().is_enabled());
        assert!(Telemetry::disabled().start(Operation::Upload).is_none());
    }

    #[test]
    fn operation_follows_the_git_protocol_not_the_method() {
        let (get, post) = (Method::GET, Method::POST);
        let c = Operation::classify;
        let repo = "/o/r.git";
        let up = Some("service=git-upload-pack");
        let rp = Some("service=git-receive-pack");
        assert_eq!(
            c(&get, &format!("{repo}/info/refs"), up),
            Operation::Advertise
        );
        assert_eq!(
            c(&post, &format!("{repo}/git-upload-pack"), None),
            Operation::Upload
        );
        assert_eq!(
            c(&get, &format!("{repo}/info/refs"), rp),
            Operation::ReceiveAdvertise
        );
        assert_eq!(
            c(&post, &format!("{repo}/git-receive-pack"), None),
            Operation::ReceivePack
        );
        assert_eq!(c(&get, "/ready", None), Operation::Probe);
        assert_eq!(c(&get, "/healthz", None), Operation::Probe);
        assert_eq!(c(&get, PROTECTED_RESOURCE_PATH, None), Operation::Discovery);
        assert_eq!(c(&get, "/x", None), Operation::NotFound);
        assert_eq!(
            c(&post, &format!("{repo}/info/refs"), up),
            Operation::NotFound
        );
    }

    #[test]
    fn sample_ratio_is_bounded() {
        assert_eq!(sample_ratio(None), 1.0);
        assert_eq!(sample_ratio(Some("0.25")), 0.25);
        assert_eq!(sample_ratio(Some("2")), 1.0);
        assert_eq!(sample_ratio(Some("x")), 1.0);
    }

    #[test]
    fn endpoint_must_be_https_or_loopback() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _g = rt.enter();
        assert!(build_otlp("http://collector.example:4318", 1.0).is_err());
        assert!(build_otlp("not a url", 1.0).is_err());
        let ok = build_otlp("http://127.0.0.1:4318", 1.0).unwrap();
        assert!(ok.is_enabled());
        rt.block_on(ok.shutdown());
    }
}
