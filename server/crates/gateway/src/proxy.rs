//! HTTP request pipeline (plan §2.4) and read relay: fixed routes, path, identity,
//! tenant, josh lease and hardening, permissions, then pinned advertisement at tip H and
//! object request at that same H.

use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use acl::PeriodError;
use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, Method, Request, Response, StatusCode};
use base64::Engine;
use gitacl_core::{
    loggable, parse_git_path, AuthenticatedIdentity, Bounded, IdentityProvider, JoshError, JoshOp,
    JoshRuntime, PolicyStore, RepoKey, RepoSession, RequestTarget, RulesError, TenantError,
    TenantResolver, Verdict, ViewError, JOSH_HARDENED, JOSH_UNKNOWN, JOSH_UNSAFE,
};

use crate::limits::Limits;
use crate::pktline::{self, PktError, UploadRequest};
use crate::readiness::{self, Probe, Readiness, Tip};
use crate::telemetry::{self, of_result, Phase, PhaseOutcome, RepoIds};
use crate::Gateway;

/// Duration during which an advertisement made to an identity remains usable for the
/// following object request (a clone or fetch: a few requests over a few seconds).
/// This is not a rule TTL: the request is served at the advertised commit with that same
/// commit's rules.
pub const ANNOUNCE_RETENTION: Duration = Duration::from_secs(300);
const ANNOUNCES_KEPT: usize = 4096;
/// Repositories whose last seen tip is remembered (`/ready`).
const HEADS_KEPT: usize = 1024;
/// Maximum uncompressed size of an upload-pack request (`want` and `have` list).
const MAX_REQUEST_BODY: usize = 32 << 20;
/// Maximum size of a josh advertisement (two refs expected).
const MAX_ADVERTISEMENT: usize = 1 << 20;
/// Maximum wait while reading an upload-pack request body.
const UPLOAD_BODY_WAIT: Duration = Duration::from_secs(30);
/// Maximum path + query length (T-DOS-11): far above any real Git URL.
const MAX_URI_LEN: usize = 8 * 1024;

/// 404 response for an invalid path or unknown route (before authentication).
pub const NOT_FOUND: &str = "git-acl: not found";
/// Public response for the gateway origin. It deliberately contains no repository or identity
/// information. Git clients use the repository URL below this origin, while a browser or a
/// mistaken request to the bare origin gets a useful answer instead of an opaque route error.
pub const LANDING: &str = "GitFacet Git gateway";
/// 404 response for an unknown or unauthorized repository, identical in all cases.
pub const UNKNOWN_REPO: &str = "git-acl: repository not found or access denied";
/// 503 response when the tenant resolver is unreachable.
pub const TENANTS_UNAVAILABLE: &str = "git-acl: service unavailable";
/// Refusal of an identity absent from `.org/users.yaml` (or whose name belongs to someone else).
pub const ACCESS_DENIED: &str =
    "git-acl: access denied: account not authorized for this repository";

/// CLI discovery (RFC 9728): OIDC issuer and OAuth client for `gfct auth login`.
pub const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource";

/// `(repo, identity, advertised commit SHA)`.
type AnnounceKey = (RepoKey, String, String);

/// Running gateway: pluggable modules plus state shared across requests.
pub struct App<T, I, P, J> {
    pub gw: Gateway<T, I, P, J>,
    /// `(repo, identity, advertised SHA under refs/heads/<branch>)` → `(commit H, timestamp)`.
    announced: Mutex<Bounded<AnnounceKey, (String, Instant)>>,
    /// Resource limits (concurrent pushes, rate limit).
    pub limits: Limits,
    /// Last tip successfully read, per repository, and when: identity names (`person`) and
    /// `/ready`.
    pub(crate) last_head: Mutex<Bounded<RepoKey, (String, Instant)>>,
    /// `/ready` state: last background refresh (`readiness` module).
    readiness: Readiness,
}

/// Client headers forwarded to Josh. Neither `Authorization`, `Git-Protocol` (josh is always
/// queried in v0), nor `Content-Encoding` (the gateway decodes the body).
const REQUEST_HEADERS: &[&str] = &["content-type", "accept", "accept-encoding", "user-agent"];
/// Josh headers returned to the client for an upload-pack response.
const RESPONSE_HEADERS: &[&str] = &["content-type", "content-encoding"];

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Route {
    /// `GET …/info/refs?service=git-upload-pack`.
    Advertise,
    /// `POST …/git-upload-pack`.
    Upload,
    /// `GET …/info/refs?service=git-receive-pack`.
    ReceiveAdvertise,
    /// `POST …/git-receive-pack`.
    ReceivePack,
    NotFound,
}

/// Route derived from HTTP method, validated suffix from `parse_git_path`, and `service` param.
#[doc(hidden)]
#[allow(dead_code)]
pub(crate) fn parse_route_for_telemetry(
    method: &Method,
    path: &str,
    query: Option<&str>,
) -> Option<crate::telemetry::Operation> {
    let (_, suffix) = parse_git_path(path)?;
    match route(method, suffix, query) {
        Route::Advertise => Some(crate::telemetry::Operation::Advertise),
        Route::Upload => Some(crate::telemetry::Operation::Upload),
        Route::ReceiveAdvertise => Some(crate::telemetry::Operation::ReceiveAdvertise),
        Route::ReceivePack => Some(crate::telemetry::Operation::ReceivePack),
        Route::NotFound => None,
    }
}

pub fn route(method: &Method, suffix: &str, query: Option<&str>) -> Route {
    // Exactly one `service` parameter: duplicates make the request ambiguous (T-URL-05).
    let mut services = query
        .into_iter()
        .flat_map(|q| q.split('&'))
        .filter_map(|kv| kv.strip_prefix("service="));
    let service = match (services.next(), services.next()) {
        (Some(s), None) => Some(s),
        _ => None,
    };
    match (method, suffix, service) {
        (&Method::GET, "/info/refs", Some("git-upload-pack")) => Route::Advertise,
        (&Method::POST, "/git-upload-pack", _) => Route::Upload,
        (&Method::GET, "/info/refs", Some("git-receive-pack")) => Route::ReceiveAdvertise,
        (&Method::POST, "/git-receive-pack", _) => Route::ReceivePack,
        _ => Route::NotFound,
    }
}

/// `(username, password)` from `Authorization: Basic`. The token is the password.
pub fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, b64) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let raw = String::from_utf8(raw).ok()?;
    let (user, password) = raw.split_once(':').unwrap_or((raw.as_str(), ""));
    Some((user.to_string(), password.to_string()))
}

pub(crate) fn no_store(mut r: Response<Body>) -> Response<Body> {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store, private".parse().unwrap());
    h.insert(header::VARY, "Authorization".parse().unwrap());
    r
}

pub(crate) fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let body = format!("{msg}\n");
    no_store(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap(),
    )
}

/// Byte-for-byte identical 401 whether the header is missing or the token was refused.
fn unauthorized() -> Response<Body> {
    let mut r = text(StatusCode::UNAUTHORIZED, "authentication required");
    r.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Basic realm=\"git-acl\"".parse().unwrap(),
    );
    r
}

pub(crate) fn unavailable() -> Response<Body> {
    text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: access rules unavailable",
    )
}

pub(crate) fn bad_gateway() -> Response<Body> {
    text(StatusCode::BAD_GATEWAY, "git-acl: Git server unavailable")
}

pub(crate) fn busy() -> Response<Body> {
    let mut r = text(
        StatusCode::SERVICE_UNAVAILABLE,
        "git-acl: Git server busy, try again",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, "5".parse().unwrap());
    r
}

/// Filter identifier for info logs: prefix of its SHA-256 digest (the filter text contains
/// paths and is only logged at `debug` level).
pub(crate) fn filter_id(filter: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, filter.as_bytes());
    d.as_ref()[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// Response body that holds the session (including the josh lease) until streaming finishes:
/// the clone payload is sent after the handler returns.
struct HoldSession<S> {
    inner: Pin<Box<S>>,
    _session: RepoSession,
}

impl<S, E> futures_core::Stream for HoldSession<S>
where
    S: futures_core::Stream<Item = Result<axum::body::Bytes, E>>,
{
    type Item = Result<axum::body::Bytes, E>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl<T, I, P, J> App<T, I, P, J>
where
    T: TenantResolver + 'static,
    I: IdentityProvider + 'static,
    P: PolicyStore + 'static,
    J: JoshRuntime + 'static,
{
    pub fn new(gw: Gateway<T, I, P, J>) -> Self {
        App {
            limits: Limits::new(gw.cfg.limits),
            gw,
            announced: Mutex::new(Bounded::new(ANNOUNCES_KEPT)),
            last_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            readiness: Readiness::default(),
        }
    }

    fn remember(&self, s: &RepoSession, user: &str, tip: &str, head: &str) {
        self.announced.lock().unwrap().insert(
            (s.cache_key(), user.to_string(), tip.to_string()),
            (head.to_string(), Instant::now()),
        );
    }

    /// Commit H at which `want` was advertised to `user` in this repo, if recent.
    fn announced_head(&self, s: &RepoSession, user: &str, want: &str) -> Option<String> {
        self.announced
            .lock()
            .unwrap()
            .get(&(s.cache_key(), user.to_string(), want.to_string()))
            .filter(|(_, at)| at.elapsed() < ANNOUNCE_RETENTION)
            .map(|(h, _)| h)
    }

    /// Full request pipeline.
    pub async fn handle(self: &Arc<Self>, req: Request<Body>) -> Response<Body> {
        let path = req.uri().path().to_string();
        let query = req.uri().query().map(str::to_string);
        if path.len() + query.as_deref().map_or(0, str::len) > MAX_URI_LEN {
            return text(StatusCode::URI_TOO_LONG, "git-acl: URI too long");
        }

        // 0. Fixed routes.
        if path == "/ready" {
            return self.ready().await;
        }
        if path == "/healthz" {
            // Liveness (process responds); readiness to serve is `/ready`.
            return text(StatusCode::OK, "ok");
        }
        if path == "/" && matches!(req.method(), &Method::GET | &Method::HEAD) {
            return text(StatusCode::OK, LANDING);
        }
        if path == PROTECTED_RESOURCE_PATH && req.method() == Method::GET {
            return self.protected_resource();
        }

        // 1. Path: stateless response (reveals nothing).
        let Some((repo_path, suffix)) = parse_git_path(&path) else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        let route = route(req.method(), suffix, query.as_deref());
        if route == Route::NotFound {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        }

        // 2. Identity, before checking anything about the repository.
        let Some((basic_user, password)) = basic_credentials(req.headers()) else {
            return unauthorized();
        };
        let verdict = telemetry::timed(
            Phase::Authenticate,
            self.gw.identity.identify(&basic_user, &password),
            |v| match v {
                Verdict::Person(_) => PhaseOutcome::Ok,
                Verdict::Refused(_) => PhaseOutcome::Refused,
                Verdict::Unavailable(_) => PhaseOutcome::Error,
            },
        )
        .await;
        let identity = match verdict {
            Verdict::Person(id) => id,
            Verdict::Refused(why) => {
                tracing::info!(
                    provider = self.gw.identity.name(),
                    "token refused: {}",
                    loggable(&why, 200)
                );
                return unauthorized();
            }
            Verdict::Unavailable(why) => {
                // No WWW-Authenticate: git must not erase the saved token.
                tracing::error!(
                    provider = self.gw.identity.name(),
                    "identity unavailable: {}",
                    loggable(&why, 200)
                );
                return text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: identity provider unavailable",
                );
            }
        };
        let user = identity.person.clone();

        // 3. Tenant.
        let host = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("")
            .to_string();
        let target = RequestTarget {
            host: &host,
            repo_path: &repo_path,
        };
        let resolved = telemetry::timed(
            Phase::TenantResolve,
            self.gw.tenants.resolve(&target, &identity),
            |r| match r {
                Ok(_) => PhaseOutcome::Ok,
                Err(TenantError::Unknown) => PhaseOutcome::Refused,
                Err(TenantError::Unavailable(_)) => PhaseOutcome::Error,
            },
        )
        .await;
        let resolution = match resolved {
            Ok(r) => {
                telemetry::repo(RepoIds::of(&r.tenant));
                r
            }
            Err(TenantError::Unknown) => {
                tracing::info!(%user, repo = %repo_path.as_str(), "unknown repository or access denied");
                return text(StatusCode::NOT_FOUND, UNKNOWN_REPO);
            }
            Err(TenantError::Unavailable(why)) => {
                tracing::error!(
                    tenants = self.gw.tenants.name(),
                    "tenants unavailable: {}",
                    loggable(&why, 300)
                );
                return text(StatusCode::SERVICE_UNAVAILABLE, TENANTS_UNAVAILABLE);
            }
        };

        // Push admission (#81): directory from memory, rate limit and push permit, before
        // josh-proxy and any read.
        let admission = if matches!(route, Route::ReceivePack | Route::ReceiveAdvertise) {
            let post = route == Route::ReceivePack;
            match self.admit_push(&resolution.tenant, &identity, req.headers(), post) {
                Ok(p) => p,
                Err(r) => return r,
            }
        } else {
            None
        };

        // 4. Josh lease, hardening. Git's pre-flight request (admitted without a permit) writes
        // nothing: a read lease, since the name lookup below may still read the rules.
        let op = if route == Route::ReceivePack && admission.is_some() {
            JoshOp::Write
        } else {
            JoshOp::Read
        };
        let leased = telemetry::timed(
            Phase::JoshLease,
            self.gw.josh.lease(&resolution.tenant, op),
            |r| match r {
                Ok(_) => PhaseOutcome::Ok,
                Err(JoshError::Busy) => PhaseOutcome::Refused,
                Err(JoshError::Unavailable(_)) => PhaseOutcome::Error,
            },
        )
        .await;
        let lease = match leased {
            Ok(l) => l,
            Err(JoshError::Busy) => {
                tracing::warn!(tenant = %resolution.tenant.id, "josh busy (pool saturated or pack maintenance)");
                return busy();
            }
            Err(JoshError::Unavailable(why)) => {
                tracing::error!(tenant = %resolution.tenant.id, "josh unavailable: {}", loggable(&why, 300));
                return unavailable();
            }
        };
        let session = RepoSession {
            tenant: resolution.tenant,
            upstream: resolution.upstream,
            josh: lease,
        };
        match session.josh.hardening.load(Ordering::SeqCst) {
            JOSH_HARDENED => {}
            JOSH_UNKNOWN => {
                // First use of this josh instance: nothing is relayed before verification.
                if let Err(e) = self.check_josh(&session).await {
                    tracing::warn!(%user, tenant = %session.tenant.id, "josh hardening unverified: {e}");
                    return unavailable();
                }
            }
            _ => return unavailable(),
        }

        // 5. Name in rules: `.org/users.yaml` directory at tip (`iss` + `sub` key).
        let user = match telemetry::timed(
            Phase::Person,
            self.person(&session, &identity),
            of_result,
        )
        .await
        {
            Ok(u) => u,
            Err(r) => return r,
        };

        // 6-7. Permissions and relay.
        match route {
            Route::Advertise => self.advertise(&session, &user).await,
            Route::Upload => self.upload(session, &user, req).await,
            Route::ReceiveAdvertise => self.receive_advertise(&session, &user).await,
            Route::ReceivePack => {
                // A push answered with keepalive packets ends its `push.receive` phase when
                // its response ends (`push.rs`), not when the handler returns.
                telemetry::timed_response(
                    Phase::PushReceive,
                    self.receive(session, &user, req, admission),
                )
                .await
            }
            Route::NotFound => text(StatusCode::NOT_FOUND, NOT_FOUND),
        }
    }

    /// Name of `identity` in permission rules, according to `.org/users.yaml` at the last
    /// seen tip (read from josh if none yet). A name already assigned to another person is
    /// refused (403): another account never inherits their permissions.
    async fn person(
        &self,
        s: &RepoSession,
        identity: &AuthenticatedIdentity,
    ) -> Result<String, Response<Body>> {
        let known = self.last_head.lock().unwrap().get(&s.cache_key());
        let head = match known {
            Some((h, _)) => h,
            None => self.current_head(s).await?,
        };
        let acl = match self.gw.policy.rules_at(s, &head).await {
            Ok(a) => a,
            Err(e) => return Err(self.rules_failure(s, &identity.person, &e).await),
        };
        Self::name_in(&acl, identity)
    }

    /// Name of `identity` in already loaded rules (`.org/users.yaml`), or the 403 refusal.
    pub(crate) fn name_in(
        acl: &acl::Acl,
        identity: &AuthenticatedIdentity,
    ) -> Result<String, Response<Body>> {
        let claimed = acl::Claimed {
            issuer: identity.issuer.as_deref(),
            subject: &identity.external_subject,
            email: identity.email.as_deref(),
            derived: &identity.person,
        };
        let sub = loggable(&identity.external_subject, 200);
        match acl.resolve_person(claimed) {
            Ok(acl::Person::Pending(name)) => {
                tracing::warn!(user = %name, %sub, "pending binding: add this sub to {}", acl::USERS_PATH);
                Ok(name)
            }
            Ok(p) => Ok(p.name().to_string()),
            Err(acl::DirectoryError::Unlisted) => {
                tracing::warn!(user = %identity.person, %sub, path = acl::USERS_PATH, "access denied: account absent from directory");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
            Err(acl::DirectoryError::NameTaken(name)) => {
                tracing::warn!(user = %name, %sub, path = acl::USERS_PATH, "access denied: name already bound to another user");
                Err(text(StatusCode::FORBIDDEN, ACCESS_DENIED))
            }
        }
    }

    /// Advertised URL comes from `PUBLIC_URL` (required in OIDC), never from the `Host`
    /// header (SEC-13). Content comes from the identity module (`None` → 404, `dev` case).
    fn protected_resource(&self) -> Response<Body> {
        let origin = self.gw.cfg.public_url.clone();
        let Some(doc) = self.gw.identity.discovery(origin.as_deref().unwrap_or("")) else {
            return text(StatusCode::NOT_FOUND, NOT_FOUND);
        };
        if origin.is_none() {
            tracing::error!("PUBLIC_URL unset: discovery unavailable");
            return text(
                StatusCode::SERVICE_UNAVAILABLE,
                "git-acl: PUBLIC_URL not configured",
            );
        }
        let mut body = serde_json::json!({
            "resource": doc.resource,
            "resource_name": "GitFacet",
            "authorization_servers": doc.authorization_servers,
        });
        if let Some(id) = &doc.gitfacet_cli_client_id {
            body["gitfacet_cli_client_id"] = id.clone().into();
        }
        if let Some(secret) = &doc.gitfacet_cli_client_secret {
            body["gitfacet_cli_client_secret"] = secret.clone().into();
        }
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
    }

    /// Readiness: josh ready (checked locally on every probe), identity ready, tenants
    /// reachable; with a fixed repo (single-tenant), hardening verified, tip read recently and
    /// rules at that tip valid. Answered from memory (`readiness` module): the network checks
    /// run in a single background refresh, which a probe waits for at most
    /// `READY_WAIT` (recent success known) or `READY_WAIT_UNKNOWN` (SEC-15, #81).
    pub(crate) async fn ready(self: &Arc<Self>) -> Response<Body> {
        let not_ready = |why: &str| {
            // The reason is useful to operators, but the public probe body must not disclose
            // which dependency is unavailable. Keep the response status-only and log a fixed
            // reason class instead.
            tracing::warn!(reason = why, "/ready: service unavailable");
            no_store(
                Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        let ready = || {
            no_store(
                Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        // Bound concurrent probes. If all slots are occupied, answer from the last known state
        // rather than letting a public probe flood make a healthy instance fail its host check.
        let Ok(_probe) = self.readiness.probes.try_acquire() else {
            let (last, tip, tip_read) = self.ready_state();
            return match readiness::answer_saturated(last.as_ref(), tip, tip_read, Instant::now()) {
                Ok(()) => ready(),
                Err(why) => not_ready(why),
            };
        };
        if !self.gw.josh.is_ready().await {
            return not_ready("not ready");
        }
        let now = Instant::now();
        let (last, tip, tip_read) = self.ready_state();
        let previous_refresh_at = last.as_ref().map(|p| p.at);
        let plan = readiness::plan(last.as_ref(), tip, tip_read, now);
        // Registered before the refresh starts, so that its end cannot be missed.
        let done = self.readiness.done.notified();
        tokio::pin!(done);
        done.as_mut().enable();
        if plan.refresh && self.readiness.try_start() {
            let app = self.clone();
            tokio::spawn(async move {
                let probing = app.clone();
                // Own task and time limit: neither a panic nor a hung network call can leave
                // the refresh marked running.
                app.readiness
                    .refresh(
                        async move { probing.probe_readiness().await },
                        readiness::READY_REFRESH_TIMEOUT,
                    )
                    .await;
            });
        }
        let outcome = match plan.now {
            Some(o) => o,
            None => {
                let wait = readiness::wait_for(last.as_ref(), tip, tip_read, now);
                let _ = tokio::time::timeout(wait, done).await;
                let (last, tip, tip_read) = self.ready_state();
                // A successful multi-tenant refresh has no repository tip to cache. It is
                // valid for this probe because it completed during the wait, but it must not
                // be accepted by `answer` on a later saturated probe. The refresh timestamp
                // distinguishes that fresh result from the previous tip-less success.
                let fresh_tipless_success = last.as_ref().is_some_and(|p| {
                    p.tip.is_none()
                        && p.outcome.is_ok()
                        && previous_refresh_at.is_none_or(|at| p.at > at)
                });
                if fresh_tipless_success {
                    Ok(())
                } else {
                    readiness::answer(last.as_ref(), tip, tip_read, Instant::now())
                }
            }
        };
        match outcome {
            Ok(()) => ready(),
            Err(why) => not_ready(why),
        }
    }

    /// Last refresh, tip seen by requests compared to it, and when requests last read that tip.
    /// Memory only: never reads josh nor waits on the rules loading lock.
    fn ready_state(&self) -> (Option<Probe>, Tip, Option<Instant>) {
        let last = self.readiness.last();
        let Some((key, head)) = last.as_ref().and_then(|p| p.tip.clone()) else {
            return (last, Tip::Same, None);
        };
        let seen = self.last_head.lock().unwrap().get(&key);
        match seen {
            None => (last, Tip::Same, None),
            Some((h, at)) if h == head => (last, Tip::Same, Some(at)),
            Some((h, at)) => match self.gw.policy.cached_rules(&key, &h) {
                Some(Ok(_)) => (last, Tip::MovedValid, Some(at)),
                Some(Err(_)) => (last, Tip::MovedInvalid, None),
                None => (last, Tip::MovedUnknown, None),
            },
        }
    }

    /// Background refresh of `/ready`: the checks that need the network.
    async fn probe_readiness(&self) -> Probe {
        let failed = |why: &'static str| Probe {
            at: Instant::now(),
            tip: None,
            outcome: Err(why),
        };
        if !self.gw.identity.is_ready().await {
            return failed("identity provider unavailable");
        }
        let resolution = match self.gw.tenants.probe().await {
            Ok(Some(r)) => r,
            Ok(None) => {
                return Probe {
                    at: Instant::now(),
                    tip: None,
                    outcome: Ok(()),
                }
            }
            Err(_e) => {
                tracing::warn!("/ready: tenants unavailable");
                return failed("tenants unavailable");
            }
        };
        let lease = match self.gw.josh.lease(&resolution.tenant, JoshOp::Read).await {
            Ok(l) => l,
            Err(_) => return failed("not ready"),
        };
        let session = RepoSession {
            tenant: resolution.tenant,
            upstream: resolution.upstream,
            josh: lease,
        };
        if session.josh.hardening.load(Ordering::SeqCst) != JOSH_HARDENED {
            return failed("not ready");
        }
        let head = match self.current_head(&session).await {
            Ok(h) => h,
            Err(_) => return failed("rules unavailable"),
        };
        let outcome = match self.gw.policy.rules_at(&session, &head).await {
            Ok(_) => Ok(()),
            Err(_) => Err("rules unavailable"),
        };
        Probe {
            at: Instant::now(),
            tip: Some((session.cache_key(), head)),
            outcome,
        }
    }

    /// Background task of [`crate::serve`]: verifies josh hardening on the fixed repo
    /// (`tenants.probe()`), probing once per second until verified. An unhardened josh aborts
    /// the process (exit code 2). Without a fixed repo: exits (verified on first use).
    pub async fn hardening_probe(&self) {
        let mut warned = false;
        loop {
            let r = match self.gw.tenants.probe().await {
                Ok(None) => return,
                Ok(Some(res)) => match self.gw.josh.lease(&res.tenant, JoshOp::Read).await {
                    Ok(lease) => {
                        let session = RepoSession {
                            tenant: res.tenant,
                            upstream: res.upstream,
                            josh: lease,
                        };
                        match session.josh.hardening.load(Ordering::SeqCst) {
                            JOSH_HARDENED => Ok(()),
                            _ => self.check_josh(&session).await,
                        }
                    }
                    Err(JoshError::Unavailable(why)) if why.contains("unhardened") => {
                        Err(PktError::NotHardened(why))
                    }
                    Err(e) => Err(PktError::Encoding(format!("{e:?}"))),
                },
                Err(e) => Err(PktError::Encoding(format!("{e:?}"))),
            };
            match r {
                Ok(()) => {
                    tracing::info!("hardened josh-proxy: verified");
                    return;
                }
                Err(e @ PktError::NotHardened(_)) => {
                    tracing::error!("{e}; gateway refusing to start");
                    std::process::exit(2);
                }
                Err(e) => {
                    if !warned {
                        tracing::warn!("josh not yet verified (retrying every second): {e}");
                        warned = true;
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// Verifies hardening of `s`'s josh: reads the rights-view advertisement at tip and
    /// rejects capabilities of an unhardened josh. Records the outcome in `s.josh.hardening`
    /// (an unhardened josh cuts off service for that josh).
    pub async fn check_josh(&self, s: &RepoSession) -> Result<(), PktError> {
        let head = self
            .gw
            .policy
            .head(s)
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        let url = format!(
            "{}/info/refs?service=git-upload-pack",
            s.pinned_url(&head, acl::ACL_FILTER)
        );
        let mut out = self.gw.http.get(&url);
        if let Some(auth) = &s.upstream.authorization {
            out = out.header("authorization", auth.as_str());
        }
        let resp = out
            .send()
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(PktError::Encoding(format!(
                "josh returned {}",
                resp.status()
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| PktError::Encoding(e.to_string()))?;
        let r = pktline::rewrite_advertisement(&body, &head, &s.tenant.branch).map(|_| ());
        josh_checked(s, &r);
        r
    }

    /// Response for a rules-loading failure. Upstream denial (401/403 from josh): 502 and
    /// tenant resolver is notified (never 401: git would erase the user's token).
    pub(crate) async fn rules_failure(
        &self,
        s: &RepoSession,
        user: &str,
        e: &RulesError,
    ) -> Response<Body> {
        match e {
            RulesError::UpstreamDenied(code) => {
                self.upstream_read_denied(s, user, *code).await;
                bad_gateway()
            }
            _ => {
                tracing::error!(%user, tenant = %s.tenant.id, "{e}");
                unavailable()
            }
        }
    }

    /// Upstream refused a read with the supplied credentials.
    pub(crate) async fn upstream_read_denied(&self, s: &RepoSession, user: &str, code: u16) {
        tracing::error!(
            %user, tenant = %s.tenant.id, repo = %s.tenant.repo, status = code,
            "ALERT upstream configuration: upstream refused read with service credentials"
        );
        self.gw.tenants.upstream_denied(&s.tenant).await;
    }

    /// Tip last read for `s`'s repository (by any request), without reading it again.
    pub(crate) fn known_head(&self, s: &RepoSession) -> Option<String> {
        self.last_head
            .lock()
            .unwrap()
            .get(&s.cache_key())
            .map(|(h, _)| h)
    }

    pub(crate) async fn current_head(&self, s: &RepoSession) -> Result<String, Response<Body>> {
        let head = telemetry::timed(Phase::Head, self.gw.policy.head(s), |r| {
            if r.is_ok() {
                PhaseOutcome::Ok
            } else {
                PhaseOutcome::Error
            }
        })
        .await;
        match head {
            Ok(head) => {
                self.last_head
                    .lock()
                    .unwrap()
                    .insert(s.cache_key(), (head.clone(), Instant::now()));
                Ok(head)
            }
            Err(e) => {
                if !matches!(e, RulesError::UpstreamDenied(_)) {
                    tracing::error!(tenant = %s.tenant.id, "tip of {} unreadable: {e}", s.tenant.branch);
                }
                Err(self.rules_failure(s, "-", &e).await)
            }
        }
    }

    /// Filter for `user` at commit `head` (including history cutoff), or refusal response.
    pub(crate) async fn filter_at(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
    ) -> Result<String, Response<Body>> {
        telemetry::timed(Phase::Filter, self.view_filter(s, user, head), of_result).await
    }

    async fn view_filter(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
    ) -> Result<String, Response<Body>> {
        match self.gw.policy.view_at(s, head, user).await {
            Ok(Some(v)) => Ok(v.filter),
            Ok(None) => {
                tracing::info!(%user, %head, "no access");
                Err(text(
                    StatusCode::FORBIDDEN,
                    "git-acl: no access to this repository",
                ))
            }
            Err(ViewError::Rules(e)) => Err(self.rules_failure(s, user, &e).await),
            Err(ViewError::Period(PeriodError::Compile(e))) => {
                tracing::error!(%user, %head, "filter compilation failed: {e}");
                Err(text(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "git-acl: rules not compilable",
                ))
            }
            Err(ViewError::Period(e)) => {
                // Log without filter or paths: cause, number of periods, length.
                tracing::error!(%user, %head, "view unavailable: {e}");
                Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: view unavailable: contact a super-admin",
                ))
            }
            Err(e @ ViewError::NonLinear { .. }) => {
                tracing::error!(%user, %head, "{e}");
                Err(text(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "git-acl: non-linear history on main: history cutoff unsafe",
                ))
            }
        }
    }

    /// `GET info/refs`: tip H, rules at H, filter, rewritten advertisement of H's view.
    async fn advertise(&self, s: &RepoSession, user: &str) -> Response<Body> {
        let head = match self.current_head(s).await {
            Ok(h) => h,
            Err(r) => return r,
        };
        let filter = match self.filter_at(s, user, &head).await {
            Ok(f) => f,
            Err(r) => return r,
        };
        tracing::info!(%user, tenant = %s.tenant.id, %head, filter_len = filter.len(), filter_sha = %filter_id(&filter), rest = %"info/refs", "fetch");
        tracing::debug!(%user, %head, %filter, "fetch: filter");
        let adv = match self.pinned_advertisement(s, user, &head, &filter).await {
            Ok(a) => a,
            Err(r) => return r,
        };
        if let Some(tip) = &adv.tip {
            self.remember(s, user, tip, &head);
        }
        no_store(
            Response::builder()
                .status(StatusCode::OK)
                .header(
                    header::CONTENT_TYPE,
                    "application/x-git-upload-pack-advertisement",
                )
                .body(Body::from(adv.body))
                .unwrap(),
        )
    }

    /// Advertisement of view `filter` at commit `head` read from josh, rewritten and checked
    /// (including josh hardening).
    pub(crate) async fn pinned_advertisement(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        filter: &str,
    ) -> Result<pktline::Advertisement, Response<Body>> {
        telemetry::timed(
            Phase::JoshAdvertisement,
            self.read_advertisement(s, user, head, filter),
            of_result,
        )
        .await
    }

    async fn read_advertisement(
        &self,
        s: &RepoSession,
        user: &str,
        head: &str,
        filter: &str,
    ) -> Result<pktline::Advertisement, Response<Body>> {
        let url = format!(
            "{}/info/refs?service=git-upload-pack",
            s.pinned_url(head, filter)
        );
        let mut out = self.gw.http.get(&url);
        if let Some(auth) = &s.upstream.authorization {
            out = out.header("authorization", auth.as_str());
        }
        let resp = match out.send().await {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(%user, "josh-proxy unreachable: {e:#}");
                return Err(bad_gateway());
            }
        };
        let status = resp.status();
        if matches!(status.as_u16(), 401 | 403) {
            self.upstream_read_denied(s, user, status.as_u16()).await;
            return Err(bad_gateway());
        }
        let encoding = resp
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let raw = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(%user, "josh advertisement interrupted: {e:#}");
                return Err(bad_gateway());
            }
        };
        if !status.is_success() {
            tracing::error!(%user, %head, %status, "josh rejected advertisement: {}",
                loggable(&String::from_utf8_lossy(&raw), 300));
            return Err(bad_gateway());
        }
        let rewritten = pktline::decode_body(&raw, encoding.as_deref(), MAX_ADVERTISEMENT)
            .and_then(|b| pktline::rewrite_advertisement(&b, head, &s.tenant.branch));
        josh_checked(s, &rewritten.as_ref().map(|_| ()).map_err(Clone::clone));
        match rewritten {
            Ok(a) => Ok(a),
            Err(e @ PktError::NotHardened(_)) => {
                tracing::error!(%user, "{e}");
                Err(unavailable())
            }
            Err(e) => {
                tracing::error!(%user, %head, "josh advertisement rejected: {e}");
                Err(bad_gateway())
            }
        }
    }

    /// `POST git-upload-pack`: served at the commit H where the requested SHA was advertised
    /// to this identity; otherwise at the current tip. In both cases, the filter comes from
    /// the rules of the same H as the pinned URL. Session lives until the body finishes.
    async fn upload(&self, s: RepoSession, user: &str, req: Request<Body>) -> Response<Body> {
        let (parts, body) = req.into_parts();
        let read = telemetry::timed(
            Phase::RequestBody,
            tokio::time::timeout(
                UPLOAD_BODY_WAIT,
                axum::body::to_bytes(body, MAX_REQUEST_BODY),
            ),
            |r| match r {
                Ok(Ok(_)) => PhaseOutcome::Ok,
                _ => PhaseOutcome::Refused,
            },
        )
        .await;
        let raw = match read {
            Ok(Ok(b)) => {
                telemetry::add_bytes_in(b.len() as u64);
                b
            }
            Err(_) => return text(StatusCode::REQUEST_TIMEOUT, "git-acl: request timed out"),
            Ok(Err(_)) => {
                return text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "git-acl: request body too large",
                )
            }
        };
        let encoding = parts
            .headers
            .get(header::CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok());
        let plain = match pktline::decode_body(&raw, encoding, MAX_REQUEST_BODY) {
            Ok(b) => b,
            Err(e) => {
                tracing::info!(%user, "unreadable upload-pack request: {e}");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        };
        let wants = match pktline::parse_upload_request(&plain) {
            Ok(UploadRequest::V0 { wants }) => wants,
            Ok(UploadRequest::V2) => {
                return text(
                    StatusCode::BAD_REQUEST,
                    "git-acl: protocol v2 not advertised, use v0",
                )
            }
            Err(e) => {
                tracing::info!(%user, "unreadable upload-pack request: {e}");
                return text(StatusCode::BAD_REQUEST, "git-acl: unreadable request");
            }
        };

        // Every `want` must be the view tip advertised to this identity in this repo:
        // over stateless HTTP, git upload-pack inside josh serves any object reachable from
        // its internal refs, including unfiltered views (SEC-01, measured by T-SHA-02).
        let announced = wants
            .first()
            .and_then(|w| self.announced_head(&s, user, w))
            .filter(|h| {
                wants
                    .iter()
                    .all(|w| self.announced_head(&s, user, w).as_ref() == Some(h))
            });
        let (head, pinned, filter) = match announced {
            Some(h) => match self.filter_at(&s, user, &h).await {
                Ok(f) => (h, "advertised", f),
                Err(r) => return r,
            },
            None => {
                let head = match self.current_head(&s).await {
                    Ok(h) => h,
                    Err(r) => return r,
                };
                let filter = match self.filter_at(&s, user, &head).await {
                    Ok(f) => f,
                    Err(r) => return r,
                };
                let adv = match self.pinned_advertisement(&s, user, &head, &filter).await {
                    Ok(a) => a,
                    Err(r) => return r,
                };
                match &adv.tip {
                    Some(tip) if wants.iter().all(|w| w == tip) => {
                        self.remember(&s, user, tip, &head);
                        (head, "head", filter)
                    }
                    _ => {
                        tracing::warn!(%user, wants = wants.len(), "request for unadvertised objects refused");
                        return text(StatusCode::FORBIDDEN, "git-acl: unadvertised object");
                    }
                }
            }
        };
        let url = format!("{}/git-upload-pack", s.pinned_url(&head, &filter));
        tracing::info!(%user, tenant = %s.tenant.id, %head, filter_len = filter.len(), filter_sha = %filter_id(&filter), rest = %"git-upload-pack", commit = %pinned, "fetch");
        tracing::debug!(%user, %head, %filter, "fetch: filter");

        let mut out = self.gw.http.post(&url);
        for name in REQUEST_HEADERS {
            for v in parts.headers.get_all(*name) {
                out = out.header(*name, v.as_bytes());
            }
        }
        if let Some(auth) = &s.upstream.authorization {
            out = out.header("authorization", auth.as_str());
        }
        let sent = telemetry::timed(Phase::JoshUpload, out.body(plain).send(), |r| match r {
            Ok(r) if r.status() == reqwest::StatusCode::OK => PhaseOutcome::Ok,
            Ok(r) if r.status().is_client_error() => PhaseOutcome::Refused,
            _ => PhaseOutcome::Error,
        })
        .await;
        let resp = match sent {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(%user, "josh-proxy unreachable: {e:#}");
                return bad_gateway();
            }
        };
        if resp.status() != reqwest::StatusCode::OK {
            let status = resp.status();
            if matches!(status.as_u16(), 401 | 403) {
                self.upstream_read_denied(&s, user, status.as_u16()).await;
                return bad_gateway();
            }
            let body = resp.bytes().await.unwrap_or_default();
            tracing::error!(%user, %head, %status, "josh rejected upload-pack request: {}",
                loggable(&String::from_utf8_lossy(&body), 300));
            return bad_gateway();
        }
        let mut builder = Response::builder().status(resp.status().as_u16());
        for name in RESPONSE_HEADERS {
            for v in resp.headers().get_all(*name) {
                builder = builder.header(HeaderName::from_static(name), v.as_bytes());
            }
        }
        let stream = HoldSession {
            inner: Box::pin(resp.bytes_stream()),
            _session: s,
        };
        no_store(builder.body(Body::from_stream(stream)).unwrap())
    }
}

/// Records the outcome of josh capability verification in the session. An unhardened josh
/// shuts down service for that josh.
fn josh_checked(s: &RepoSession, r: &Result<(), PktError>) {
    match r {
        Ok(()) => {
            let _ = s.josh.hardening.compare_exchange(
                JOSH_UNKNOWN,
                JOSH_HARDENED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        Err(e @ PktError::NotHardened(_)) => {
            if s.josh.hardening.swap(JOSH_UNSAFE, Ordering::SeqCst) != JOSH_UNSAFE {
                tracing::error!("{e}; service halted");
            }
        }
        Err(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    use gitacl_core::{
        AclStore, AuthenticatedIdentity, MaintenanceConfig, PackMaintenance,
        ProtectedResourceMetadata, Resolution, TenantContext, UpstreamAccess,
    };

    use crate::pktline::{push_data, push_flush};
    use crate::{GatewayConfig, StaticJosh};

    const REPO: &str = "private/depot";
    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const HBAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    /// Tip whose rules include a `.org/users.yaml` directory.
    const HDIR: &str = "dddddddddddddddddddddddddddddddddddddddd";
    /// Tip whose rules name a folder carrying the telemetry canary marker.
    const HCANARY: &str = "cccccccccccccccccccccccccccccccccccccccc";
    /// Marker that must never appear in exported telemetry.
    const CANARY: &str = "CANARY_7f3a";
    const TEST_ISS: &str = "https://iss.test";
    const CAPS: &str = "multi_ack thin-pack side-band side-band-64k ofs-delta shallow no-done";

    #[test]
    fn duplicate_service_is_not_routed() {
        let q = Some("service=git-upload-pack&service=git-receive-pack");
        assert_eq!(route(&Method::GET, "/info/refs", q), Route::NotFound);
    }

    #[test]
    fn routes() {
        let (get, post) = (Method::GET, Method::POST);
        let up = Some("service=git-upload-pack");
        let rp = Some("service=git-receive-pack");
        assert_eq!(route(&get, "/info/refs", up), Route::Advertise);
        assert_eq!(route(&post, "/git-upload-pack", None), Route::Upload);
        assert_eq!(route(&get, "/info/refs", rp), Route::ReceiveAdvertise);
        assert_eq!(route(&post, "/git-receive-pack", None), Route::ReceivePack);
        assert_eq!(route(&get, "/info/refs", None), Route::NotFound);
        assert_eq!(route(&get, "/git-upload-pack", None), Route::NotFound);
        assert_eq!(route(&post, "/info/refs", up), Route::NotFound);
        // Client-forged filter or commit: rejected at path parsing.
        for p in [
            "/etdej/git-acl-demo.git:/.git/info/refs",
            "/etdej/git-acl-demo.git@0123456789012345678901234567890123456789.git/info/refs",
            "/etdej/git-acl-demo.git/info/lfs",
            "/~/graphql/etdej/git-acl-demo.git/info/refs",
        ] {
            assert!(parse_git_path(p).is_none(), "{p}");
        }
    }

    fn auth(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, v.parse().unwrap());
        h
    }

    #[test]
    fn basic_auth_credentials() {
        let enc = |s: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(s)
            )
        };
        let c = |u: &str, p: &str| Some((u.to_string(), p.to_string()));
        assert_eq!(basic_credentials(&auth(&enc("claire:x"))), c("claire", "x"));
        assert_eq!(basic_credentials(&auth(&enc("claire"))), c("claire", ""));
        assert_eq!(basic_credentials(&auth(&enc("x:a.b:c"))), c("x", "a.b:c"));
        assert_eq!(basic_credentials(&auth("Bearer abc")), None);
        assert_eq!(basic_credentials(&HeaderMap::new()), None);
    }

    // ---- Full gateway in front of a fake josh (local HTTP server) and fake modules.

    struct Src {
        head: Mutex<String>,
        head_reads: AtomicUsize,
        /// Delay of every tip read, in milliseconds (a slow upstream).
        head_delay_ms: std::sync::atomic::AtomicU64,
        /// Every tip read panics after its delay (a bug in the processing).
        head_panic: AtomicBool,
    }
    fn rules(rh: &str) -> Vec<(String, String)> {
        vec![
            (
                ".org/users.yaml".into(),
                "version: 2\nusers:\n  etienne:\n    admin: true\n    email: etienne@acme.test\n  claire:\n    email: claire@acme.test\n".into(),
            ),
            (
                ".org/groups/rh.yaml".into(),
                "version: 1\nmembers:\n  - claire\n".into(),
            ),
            (
                ".permissions".into(),
                "version: 2\ngrants:\n  \"@rh\": read\n".into(),
            ),
            ("rh/.permissions".into(), rh.into()),
        ]
    }
    impl PolicyStore for Src {
        async fn head(&self, _s: &RepoSession) -> anyhow::Result<String> {
            self.head_reads.fetch_add(1, Ordering::SeqCst);
            let delay = self.head_delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            if self.head_panic.load(Ordering::SeqCst) {
                panic!("tip read failed: upstream text");
            }
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(
            &self,
            _s: &RepoSession,
            head: &str,
        ) -> anyhow::Result<(String, Vec<(String, String)>)> {
            Ok(match head {
                H1 => (
                    "t1".into(),
                    rules("version: 2\ngrants:\n  \"@rh\": write\n"),
                ),
                H2 => (
                    "t2".into(),
                    rules("version: 2\ninherit: false\ngrants:\n  etienne: admin\n"),
                ),
                HBAD => ("tb".into(), rules("version: 2\nnope: 1\n")),
                HCANARY => {
                    // claire only reads the marked folder: her filter names it.
                    let mut r = rules("version: 2\ngrants:\n  etienne: admin\n");
                    for (path, text) in r.iter_mut() {
                        if path == ".permissions" {
                            *text = "version: 2\ngrants:\n  etienne: admin\n".into();
                        }
                    }
                    r.push((
                        format!("{CANARY}_dir/.permissions"),
                        "version: 2\ngrants:\n  claire: read\n".into(),
                    ));
                    ("tc".into(), r)
                }
                HDIR => {
                    let mut r = rules("version: 2\ngrants:\n  \"@rh\": write\n");
                    r.retain(|(p, _)| p != ".org/users.yaml");
                    r.push((
                        ".org/users.yaml".into(),
                        format!(
                            "version: 2\nusers:\n  etienne:\n    admin: true\n    iss: {TEST_ISS}\n    sub: user_e\n  claire:\n    email: claire@acme.test\n"
                        ),
                    ));
                    ("td".into(), r)
                }
                _ => anyhow::bail!("unknown"),
            })
        }
    }

    /// Test identity: Basic username; password `refuse` → 401, `outage` → 503.
    #[derive(Default)]
    struct Who {
        discovery: Option<ProtectedResourceMetadata>,
    }
    impl IdentityProvider for Who {
        fn name(&self) -> &'static str {
            "test"
        }
        async fn identify(&self, user: &str, secret: &str) -> Verdict {
            match secret {
                "refuse" => Verdict::Refused("token refused".into()),
                "outage" => Verdict::Unavailable("issuer unreachable".into()),
                // Holds the request (and its concurrency slot) for a while.
                "slow" => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: format!("sub-{user}"),
                        issuer: None,
                        email: None,
                    })
                }
                // `oidc-iss:<issuer host>:<sub>:<email>`: every identity field chosen by the
                // caller (the gateway holds no other field, such as a display name).
                s if s.starts_with("oidc-iss:") => {
                    let mut parts = s.splitn(4, ':').skip(1);
                    let iss = parts.next().unwrap_or_default();
                    let sub = parts.next().unwrap_or_default();
                    let email = parts.next().unwrap_or_default();
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: sub.into(),
                        issuer: Some(format!("https://{iss}")),
                        email: Some(email.into()),
                    })
                }
                // `oidc:<sub>:<email>`: identity with issuer, like an OIDC token.
                s if s.starts_with("oidc:") => {
                    let mut parts = s.splitn(3, ':').skip(1);
                    let sub = parts.next().unwrap_or_default();
                    let email = parts.next().filter(|e| !e.is_empty());
                    Verdict::Person(AuthenticatedIdentity {
                        person: user.into(),
                        external_subject: sub.into(),
                        issuer: Some(TEST_ISS.into()),
                        email: email.map(str::to_string),
                    })
                }
                _ => Verdict::Person(AuthenticatedIdentity {
                    person: user.into(),
                    external_subject: format!("sub-{user}"),
                    issuer: None,
                    email: None,
                }),
            }
        }
        async fn is_ready(&self) -> bool {
            true
        }
        fn discovery(&self, origin: &str) -> Option<ProtectedResourceMetadata> {
            self.discovery.clone().map(|mut d| {
                d.resource = origin.to_string();
                d
            })
        }
    }

    /// Single repository, `private/depot`; counts calls.
    #[derive(Default)]
    struct One {
        resolved: AtomicUsize,
        denied: AtomicUsize,
    }
    fn resolution() -> Resolution {
        Resolution {
            tenant: TenantContext {
                id: "default".into(),
                repo: REPO.into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
        }
    }
    impl TenantResolver for One {
        fn name(&self) -> &'static str {
            "test"
        }
        async fn resolve(
            &self,
            target: &RequestTarget<'_>,
            _identity: &AuthenticatedIdentity,
        ) -> Result<Resolution, TenantError> {
            self.resolved.fetch_add(1, Ordering::SeqCst);
            if target.repo_path.as_str() == REPO {
                Ok(resolution())
            } else {
                Err(TenantError::Unknown)
            }
        }
        async fn upstream_denied(&self, _tenant: &TenantContext) {
            self.denied.fetch_add(1, Ordering::SeqCst);
        }
        async fn probe(&self) -> Result<Option<Resolution>, TenantError> {
            Ok(Some(resolution()))
        }
    }

    type TestApp = App<One, Who, Src, StaticJosh>;

    /// View commit SHA served by fake josh for `(commit, filter)`.
    fn view_id(head: &str, filter: &str) -> String {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(head, filter), &mut h);
        format!("{:040x}", std::hash::Hasher::finish(&h))
    }

    type Seen = Arc<Mutex<Vec<String>>>;

    /// Fake josh: v0 advertisement of a pinned URL (plus an extra tag), and for upload-pack
    /// returns the list of `want`s and URL params. `deny`: 403 on everything (upstream
    /// refuses service credentials).
    async fn fake_josh(unsafe_caps: bool, deny: Arc<AtomicBool>) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let s2 = seen.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let seen = s2.clone();
            let deny = deny.clone();
            async move {
                let path = req.uri().path().to_string();
                seen.lock()
                    .unwrap()
                    .push(format!("{} {}", req.method(), path));
                if deny.load(Ordering::SeqCst) {
                    let mut r = Response::new(Body::from("remote: Permission denied SECRET-X"));
                    *r.status_mut() = StatusCode::FORBIDDEN;
                    return r;
                }
                let (repo_pin, rest) = path.split_once(".git/").unwrap();
                let at = repo_pin.split_once('@').unwrap().1;
                let (head, filter) = at.split_at(40);
                let filter = filter.trim_end_matches(".git");
                let v = view_id(head, filter);
                if rest == "info/refs" {
                    let extra = if unsafe_caps {
                        " allow-tip-sha1-in-want"
                    } else {
                        ""
                    };
                    let mut b = Vec::new();
                    push_data(&mut b, b"# service=git-upload-pack\n");
                    push_flush(&mut b);
                    push_data(
                        &mut b,
                        format!("{v} HEAD\0{CAPS}{extra} symref=HEAD:refs/heads/_{head}\n")
                            .as_bytes(),
                    );
                    push_data(&mut b, format!("{v} refs/heads/_{head}\n").as_bytes());
                    push_data(&mut b, format!("{v} refs/tags/v1\n").as_bytes());
                    push_flush(&mut b);
                    Response::new(Body::from(b))
                } else {
                    let body = axum::body::to_bytes(req.into_body(), 1 << 20)
                        .await
                        .unwrap();
                    let wants = match pktline::parse_upload_request(&body).unwrap() {
                        UploadRequest::V0 { wants } => wants.join(","),
                        UploadRequest::V2 => "v2".into(),
                    };
                    Response::new(Body::from(format!(
                        "pin={head} filter={filter} wants={wants}"
                    )))
                }
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    fn test_cfg() -> GatewayConfig {
        GatewayConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            state_dir: "/nonexistent".into(),
            public_url: None,
            max_file_bytes: crate::DEFAULT_MAX_FILE_BYTES,
            max_push_bytes: crate::DEFAULT_MAX_PUSH_BYTES,
            limits: Default::default(),
            drain_secs: crate::config::DEFAULT_DRAIN_SECS,
            push_keepalive_secs: crate::config::DEFAULT_PUSH_KEEPALIVE_SECS,
        }
    }

    async fn gateway_with(
        unsafe_caps: bool,
        who: Who,
        public_url: Option<&str>,
    ) -> (Arc<TestApp>, Seen, Arc<AtomicBool>) {
        let mut cfg = test_cfg();
        cfg.public_url = public_url.map(str::to_string);
        gateway_cfg(unsafe_caps, who, cfg, crate::Telemetry::disabled()).await
    }

    async fn gateway_cfg(
        unsafe_caps: bool,
        who: Who,
        cfg: GatewayConfig,
        telemetry: crate::Telemetry,
    ) -> (Arc<TestApp>, Seen, Arc<AtomicBool>) {
        let deny = Arc::new(AtomicBool::new(false));
        let (josh, seen) = fake_josh(unsafe_caps, deny.clone()).await;
        let app = Arc::new(App::new(Gateway {
            cfg,
            tenants: One::default(),
            identity: who,
            policy: AclStore::with_source(Src {
                head: Mutex::new(H1.into()),
                head_reads: AtomicUsize::new(0),
                head_delay_ms: Default::default(),
                head_panic: Default::default(),
            }),
            josh: StaticJosh::new(
                josh,
                None,
                PackMaintenance::new(MaintenanceConfig::default()),
            ),
            http: reqwest::Client::new(),
            telemetry,
        }));
        (app, seen, deny)
    }

    async fn gateway(unsafe_caps: bool) -> (Arc<TestApp>, Seen) {
        let (app, seen, _) = gateway_with(unsafe_caps, Who::default(), None).await;
        (app, seen)
    }

    async fn session(app: &TestApp) -> RepoSession {
        let r = resolution();
        RepoSession {
            josh: app.gw.josh.lease(&r.tenant, JoshOp::Read).await.unwrap(),
            tenant: r.tenant,
            upstream: r.upstream,
        }
    }

    async fn check(app: &TestApp) -> Result<(), PktError> {
        let s = session(app).await;
        app.check_josh(&s).await
    }

    fn set_head(app: &TestApp, h: &str) {
        *app.gw.policy.source().head.lock().unwrap() = h.into();
    }

    async fn filter(app: &TestApp, head: &str, user: &str) -> String {
        let s = session(app).await;
        app.gw
            .policy
            .rules_at(&s, head)
            .await
            .unwrap()
            .compile(user)
            .unwrap()
            .unwrap()
    }

    fn basic(user: &str) -> String {
        basic_with(user, "x")
    }

    fn basic_with(user: &str, secret: &str) -> String {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{secret}"))
        )
    }

    async fn respond(app: &Arc<TestApp>, req: Request<Body>) -> Response<Body> {
        app.handle(req).await
    }

    async fn call(app: &Arc<TestApp>, req: Request<Body>) -> (StatusCode, Vec<u8>) {
        let r = respond(app, req).await;
        let st = r.status();
        (
            st,
            axum::body::to_bytes(r.into_body(), 1 << 20)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    async fn info_refs(app: &Arc<TestApp>, user: &str) -> (StatusCode, Vec<u8>) {
        call(
            app,
            Request::get("/private/depot.git/info/refs?service=git-upload-pack")
                .header("authorization", basic(user))
                .header("git-protocol", "version=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn upload_req(
        app: &Arc<TestApp>,
        user: &str,
        want: &str,
        gzip: bool,
    ) -> (StatusCode, String) {
        let mut b = Vec::new();
        push_data(&mut b, format!("want {want} side-band-64k\n").as_bytes());
        push_flush(&mut b);
        push_data(&mut b, b"done\n");
        let mut req = Request::post("/private/depot.git/git-upload-pack")
            .header("authorization", basic(user))
            .header("content-type", "application/x-git-upload-pack-request");
        if gzip {
            use std::io::Write;
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(&b).unwrap();
            b = e.finish().unwrap();
            req = req.header("content-encoding", "gzip");
        }
        let (st, body) = call(app, req.body(Body::from(b)).unwrap()).await;
        (st, String::from_utf8_lossy(&body).into_owned())
    }

    fn adv_refs(body: &[u8]) -> Vec<String> {
        pktline::parse(body)
            .unwrap()
            .into_iter()
            .filter_map(|p| match p {
                pktline::Pkt::Data(d) => {
                    let s = String::from_utf8_lossy(d).into_owned();
                    let s = s.split('\0').next().unwrap().trim_end().to_string();
                    s.split_once(' ').map(|(_, n)| n.to_string())
                }
                _ => None,
            })
            .collect()
    }

    fn get(uri: &str, authorization: Option<&str>) -> Request<Body> {
        let mut r = Request::get(uri);
        if let Some(a) = authorization {
            r = r.header("authorization", a);
        }
        r.body(Body::empty()).unwrap()
    }

    /// Response status, headers, and body, for byte-for-byte comparison.
    async fn snapshot(r: Response<Body>) -> (StatusCode, Vec<(String, Vec<u8>)>, Vec<u8>) {
        let st = r.status();
        let mut h: Vec<(String, Vec<u8>)> = r
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect();
        h.sort();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20)
            .await
            .unwrap()
            .to_vec();
        (st, h, b)
    }

    #[tokio::test]
    async fn anonymous_gets_401_whatever_the_repo_and_resolve_is_not_called() {
        let (app, _) = gateway(false).await;
        let mine = "/private/depot.git/info/refs?service=git-upload-pack";
        let other = "/autre/depot.git/info/refs?service=git-upload-pack";
        let a = snapshot(respond(&app, get(mine, None)).await).await;
        let b = snapshot(respond(&app, get(other, None)).await).await;
        // Refused token: byte-for-byte identical response.
        let c =
            snapshot(respond(&app, get(other, Some(&basic_with("claire", "refuse")))).await).await;
        let d = snapshot(respond(&app, get(mine, Some("Bearer abc"))).await).await;
        assert_eq!(a.0, StatusCode::UNAUTHORIZED);
        assert_eq!(a, b);
        assert_eq!(a, c);
        assert_eq!(a, d);
        assert!(a
            .1
            .iter()
            .any(|(k, v)| k == "www-authenticate" && v == b"Basic realm=\"git-acl\""));
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
    }

    /// Directory: name comes from (`iss`, `sub`), never solely from the provider's name.
    #[tokio::test]
    async fn directory_names_people_by_issuer_and_subject() {
        let (app, _) = gateway(false).await;
        set_head(&app, HDIR);
        let path = "/private/depot.git/info/refs?service=git-upload-pack";
        let go = |user: &'static str, secret: &'static str| {
            let app = app.clone();
            async move {
                snapshot(respond(&app, get(path, Some(&basic_with(user, secret)))).await).await
            }
        };
        // Right subject regardless of provider-derived name: etienne (super-admin).
        let (status, _, _) = go("et", "oidc:user_e:et@example.test").await;
        assert_eq!(status, StatusCode::OK);
        // Another account whose derived name is "etienne": refused, never gets etienne's rights.
        let (status, _, body) = go("etienne", "oidc:user_x:etienne@example.test").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&body).contains("account not authorized"));
        // Entry without sub: verified email binds claire (@rh), regardless of derived name.
        let (status, _, _) = go("cl", "oidc:user_c:claire@acme.test").await;
        assert_eq!(status, StatusCode::OK);
        // Unlisted in directory: refused with the same opaque 403.
        let (status, _, body) = go("zoe", "oidc:user_z:zoe@example.test").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(String::from_utf8_lossy(&body).contains("account not authorized"));
    }

    #[tokio::test]
    async fn identity_unavailable_is_503_without_challenge() {
        let (app, _) = gateway(false).await;
        let r = respond(
            &app,
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic_with("claire", "outage")),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(r.headers().get(header::WWW_AUTHENTICATE).is_none());
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn unknown_repo_with_credentials_is_a_uniform_404() {
        let (app, seen) = gateway(false).await;
        let (st, body) = call(
            &app,
            get(
                "/autre/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body, format!("{UNKNOWN_REPO}\n").as_bytes());
        let (st, body2) = call(
            &app,
            Request::post("/Private/depot.git/git-receive-pack")
                .header("authorization", basic("etienne"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        assert_eq!(body, body2);
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 2);
        // josh is never called for an unknown repository.
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn malformed_path_or_route_is_404_before_identity() {
        let (app, seen) = gateway(false).await;
        for uri in [
            "/private/depot.git@1111111111111111111111111111111111111111.git/info/refs?service=git-upload-pack",
            "/private/depot.git:/rh.git/info/refs?service=git-upload-pack",
            "/private/%64epot.git/info/refs?service=git-upload-pack",
            "/private/depot.git/info/refs",
            "/private/depot.git/HEAD",
        ] {
            for authz in [None, Some(basic("claire"))] {
                let (st, body) = call(&app, get(uri, authz.as_deref())).await;
                assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
                assert_eq!(body, format!("{NOT_FOUND}\n").as_bytes(), "{uri}");
            }
        }
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn gateway_origin_is_a_public_landing_response() {
        let (app, seen) = gateway(false).await;
        let (st, body) = call(&app, get("/", None)).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(body, format!("{LANDING}\n").as_bytes());
        let (st, body) = call(&app, Request::head("/").body(Body::empty()).unwrap()).await;
        assert_eq!(st, StatusCode::OK);
        // `handle` is below HTTP framing. Hyper suppresses this body on the wire for HEAD while
        // retaining the GET representation's Content-Length.
        assert_eq!(body, format!("{LANDING}\n").as_bytes());
        assert_eq!(app.gw.tenants.resolved.load(Ordering::SeqCst), 0);
        assert!(seen.lock().unwrap().is_empty());

        // Exercise the real HTTP framing too. `handle` returns the representation body for both
        // methods, while hyper must suppress the HEAD bytes and retain GET's Content-Length.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = crate::router(app);
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().build().unwrap();
        let get = client.get(format!("{base}/")).send().await.unwrap();
        assert_eq!(get.status(), reqwest::StatusCode::OK);
        let get_length = get.headers().get("content-length").cloned();
        let expected_length = (LANDING.len() + 1).to_string();
        assert_eq!(
            get_length.as_ref().and_then(|v| v.to_str().ok()),
            Some(expected_length.as_str())
        );
        assert_eq!(
            get.bytes().await.unwrap().as_ref(),
            format!("{LANDING}\n").as_bytes()
        );
        let head = client.head(format!("{base}/")).send().await.unwrap();
        assert_eq!(head.status(), reqwest::StatusCode::OK);
        assert_eq!(head.headers().get("content-length"), get_length.as_ref());
        assert!(head.bytes().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn every_response_is_private() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        for req in [
            get("/ready", None),
            get("/healthz", None),
            get("/", None),
            get("/nope", None),
            get("/private/depot.git/info/refs?service=git-upload-pack", None),
            get(
                "/autre/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
            get(PROTECTED_RESOURCE_PATH, None),
        ] {
            let r = respond(&app, req).await;
            assert_eq!(
                r.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store, private"
            );
            assert_eq!(r.headers().get(header::VARY).unwrap(), "Authorization");
        }
    }

    #[tokio::test]
    async fn protected_resource_without_discovery_is_404() {
        let (app, _) = gateway(false).await;
        let (st, _) = call(&app, get(PROTECTED_RESOURCE_PATH, None)).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn overlong_uri_is_414() {
        let (app, _) = gateway(false).await;
        let uri = format!("/private/depot.git/info/refs?service={}", "a".repeat(9000));
        let (st, _) = call(&app, get(&uri, None)).await;
        assert_eq!(st, StatusCode::URI_TOO_LONG);
    }

    #[tokio::test]
    async fn protected_resource_announces_identity_metadata_at_public_url_only() {
        let meta = ProtectedResourceMetadata {
            resource: String::new(),
            authorization_servers: vec!["https://clerk.acme.test".into()],
            gitfacet_cli_client_id: Some("gfct-cli".into()),
            gitfacet_cli_client_secret: None,
        };
        // Without PUBLIC_URL: never derive an address from the Host header (SEC-13).
        let who = Who {
            discovery: Some(meta.clone()),
        };
        let (unset, _, _) = gateway_with(false, who, None).await;
        let req = Request::get(PROTECTED_RESOURCE_PATH)
            .header("host", "evil.example")
            .body(Body::empty())
            .unwrap();
        let (st, body) = call(&unset, req).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert!(!String::from_utf8_lossy(&body).contains("evil.example"));
        let who = Who {
            discovery: Some(meta),
        };
        let (app, _, _) = gateway_with(false, who, Some("https://git.acme.test")).await;
        let req = Request::get(PROTECTED_RESOURCE_PATH)
            .header("host", "evil.example")
            .body(Body::empty())
            .unwrap();
        let (st, body) = call(&app, req).await;
        assert_eq!(st, StatusCode::OK);
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["resource"], "https://git.acme.test");
        assert!(doc.get("bearer_methods_supported").is_none());
        assert_eq!(doc["authorization_servers"][0], "https://clerk.acme.test");
        assert_eq!(doc["gitfacet_cli_client_id"], "gfct-cli");
        assert!(doc.get("gitfacet_cli_client_secret").is_none());
    }

    #[tokio::test]
    async fn same_commit_for_rules_and_content_and_single_branch() {
        let (app, seen) = gateway(false).await;
        // Before any josh verification: the first request checks it before relaying.
        assert_eq!(app.gw.josh.hardening().load(Ordering::SeqCst), JOSH_UNKNOWN);
        assert_eq!(
            upload_req(&app, "claire", H1, false).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_HARDENED
        );
        assert!(seen.lock().unwrap()[0].contains(acl::ACL_FILTER));

        let (st, body) = info_refs(&app, "claire").await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(
            adv_refs(&body),
            vec!["service=git-upload-pack", "HEAD", "refs/heads/main"]
        );
        let s = String::from_utf8_lossy(&body);
        assert!(
            s.contains("symref=HEAD:refs/heads/main")
                && !s.contains("_1111")
                && !s.contains("tags")
        );
        // Advertisement and rules read at the same commit H1 (claire reads rh/ at H1).
        let f1 = filter(&app, H1, "claire").await;
        let tip1 = view_id(H1, &f1);
        assert!(s.contains(&tip1));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains(&format!("depot.git@{H1}{f1}.git/info/refs"))));

        // main advances (H2 closes rh/ to claire) between advertisement and upload-pack:
        // the request for the advertised tip is served at H1, with H1's rules.
        set_head(&app, H2);
        let (st, out) = upload_req(&app, "claire", &tip1, true).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(out, format!("pin={H1} filter={f1} wants={tip1}"));

        // A request matching no advertisement goes to current tip H2, with H2's rules:
        // never H1's filter on H2's content.
        let f2 = filter(&app, H2, "claire").await;
        assert_ne!(f1, f2);
        let tip2 = view_id(H2, &f2);
        let (st, out) = upload_req(&app, "claire", &tip2, false).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(out, format!("pin={H2} filter={f2} wants={tip2}"));

        // An ID that is not the advertised tip (unfiltered commit, hidden object) is refused:
        // josh would serve any object reachable from its internal refs.
        let (st, _) = upload_req(&app, "claire", H2, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // An advertisement made to claire cannot be used by another identity: keyed by identity.
        let (st, _) = upload_req(&app, "etienne", &tip1, false).await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // Fresh advertisement: follows H2.
        let (_, body) = info_refs(&app, "claire").await;
        assert!(String::from_utf8_lossy(&body).contains(&view_id(H2, &f2)));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .all(|u| u.contains("depot.git@")));
    }

    #[tokio::test]
    async fn invalid_rules_at_head_give_503_to_everyone_then_recover() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        let ready = || async { call(&app, get("/ready", None)).await.0 };
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        set_head(&app, HBAD);
        for who in ["claire", "etienne", "mallory"] {
            assert_eq!(
                info_refs(&app, who).await.0,
                StatusCode::SERVICE_UNAVAILABLE,
                "{who}"
            );
        }
        assert_eq!(
            upload_req(&app, "etienne", HBAD, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.is_empty());
        set_head(&app, H2);
        assert_eq!(ready().await, StatusCode::OK);
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
    }

    /// Gateway whose pushes can reach the body read: private state directory, given limits.
    async fn push_gateway(limits: crate::LimitsConfig, tag: &str) -> Arc<TestApp> {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-admission-{tag}-{}", std::process::id()));
        cfg.limits = limits;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        // The identity's name is resolved at the tip: the tip is known from now on.
        assert_eq!(info_refs(&app, "claire").await.0, StatusCode::OK);
        app
    }

    /// `POST git-receive-pack` with a flush-only body (Git's pre-flight request when
    /// `declared` is set, as Git does).
    fn push_req(user: &str, declared: bool) -> Request<Body> {
        push_req_as(&basic(user), declared)
    }

    fn push_req_as(authorization: &str, declared: bool) -> Request<Body> {
        let mut r = Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", authorization)
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            );
        if declared {
            r = r.header(header::CONTENT_LENGTH, "4");
        }
        r.body(Body::from("0000")).unwrap()
    }

    /// A parsed push command with an empty pack, used by admission tests that must reach the
    /// post-body rate-limit accounting step.
    fn push_command_req(user: &str) -> Request<Body> {
        let mut body = Vec::new();
        push_data(
            &mut body,
            format!("{H1} {H2} refs/heads/main\0report-status\n").as_bytes(),
        );
        push_flush(&mut body);
        Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic(user))
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            )
            .body(Body::from(body))
            .unwrap()
    }

    fn head_reads(app: &TestApp) -> usize {
        app.gw.policy.source().head_reads.load(Ordering::SeqCst)
    }

    /// Git's pre-flight request creates no working directory and starts no git process: with
    /// the push directory replaced by a file, it is still answered, byte for byte as before, while a
    /// push request (which needs that directory for `git init`) fails.
    #[tokio::test]
    async fn preflight_creates_no_work_directory() {
        let app = push_gateway(crate::LimitsConfig::default(), "preflight-nowork").await;
        let pushes = app.gw.cfg.state_dir.join("pushes");
        // Same answer as the pre-flight sent without a declared length (taken through the
        // working directory, with a permit), recorded first.
        let full = |r: Response<Body>| async move {
            let (parts, body) = r.into_parts();
            let body = axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec();
            (parts.status, format!("{:?}", parts.headers), body)
        };
        let reference = full(respond(&app, push_req("claire", false)).await).await;
        assert_eq!(reference.0, StatusCode::OK);
        std::fs::remove_dir_all(&pushes).unwrap();
        std::fs::write(&pushes, b"").unwrap();
        let preflight = full(respond(&app, push_req("claire", true)).await).await;
        assert_eq!(preflight, reference);
        assert!(pushes.is_file());
        // Control: a push request does need the directory, and fails without it.
        assert_eq!(
            call(&app, push_req("claire", false)).await.0,
            StatusCode::BAD_GATEWAY
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn extra_push_is_refused_before_any_read() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "permit",
        )
        .await;
        let held = app.limits.try_push().unwrap();
        let reads = head_reads(&app);
        let r = respond(&app, push_req("claire", false)).await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r.headers()[header::RETRY_AFTER], "15");
        // Refused without reading the tip (nor the rules: same tip, already in memory).
        assert_eq!(head_reads(&app), reads);
        drop(held);
        // The saturated attempt did not consume the one-minute quota. The next request can
        // therefore reach the body path instead of being turned into a 429.
        let r = respond(&app, push_req("claire", false)).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(head_reads(&app), reads);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn malformed_push_does_not_consume_rate_limit() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "rate-malformed",
        )
        .await;
        let malformed = Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic("claire"))
            .header(header::CONTENT_ENCODING, "br")
            .body(Body::from("not-a-push"))
            .unwrap();
        assert_eq!(call(&app, malformed).await.0, StatusCode::BAD_REQUEST);
        // The malformed body was rejected before command validation and must not burn the one
        // allowed push. The next validly framed request reaches processing instead of 429.
        assert_ne!(
            call(&app, push_command_req("claire")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// A push of `main` by etienne whose processing fails after the tip read (the fake josh
    /// serves no pack): `502 git-acl: Git server unavailable` when answered as a whole.
    fn failing_push(caps: &str) -> Request<Body> {
        let mut b = Vec::new();
        push_data(
            &mut b,
            format!("{H1} {H2} refs/heads/main\0{caps}\n").as_bytes(),
        );
        push_flush(&mut b);
        b.extend_from_slice(b"PACK not a pack");
        Request::post("/private/depot.git/git-receive-pack")
            .header("authorization", basic("etienne"))
            .header(
                header::CONTENT_TYPE,
                "application/x-git-receive-pack-request",
            )
            .body(Body::from(b))
            .unwrap()
    }

    /// Body chunks of a response with their arrival time (seconds since `t0`).
    async fn chunks(r: Response<Body>, t0: Instant) -> Vec<(f64, Vec<u8>)> {
        use http_body_util::BodyExt;
        let mut body = r.into_body();
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(data) = frame.unwrap().into_data() {
                out.push((t0.elapsed().as_secs_f64(), data.to_vec()));
            }
        }
        out
    }

    async fn keepalive_gateway(tag: &str, keepalive_secs: u64) -> Arc<TestApp> {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-keepalive-{tag}-{}", std::process::id()));
        cfg.push_keepalive_secs = keepalive_secs;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        app
    }

    /// #85: a push processed for longer than the keepalive interval gets Git's keepalive packet
    /// at once and then every interval, and an error decided afterwards becomes a failed Git
    /// status with the same fixed message. Without `side-band-64k`, with the keepalive disabled,
    /// or when the push is fast, the error keeps its whole HTTP response, byte for byte.
    #[tokio::test]
    async fn slow_push_gets_keepalives_then_its_error_in_the_git_status() {
        let app = keepalive_gateway("slow", 1).await;
        let whole = |r: Response<Body>| async move {
            let (parts, body) = r.into_parts();
            let body = axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec();
            (parts.status, format!("{:?}", parts.headers), body)
        };
        // Fast push: the whole 502 response, as before.
        let fast = whole(respond(&app, failing_push("report-status side-band-64k")).await).await;
        assert_eq!(fast.0, StatusCode::BAD_GATEWAY);
        assert_eq!(fast.2, b"git-acl: Git server unavailable\n");
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2500, Ordering::SeqCst);
        // Slow push without side-band-64k: same whole response, nothing before it.
        let plain = whole(respond(&app, failing_push("report-status")).await).await;
        assert_eq!(plain, fast);
        // Slow push with side-band-64k: 200, keepalives, then the error as `ng`.
        let t0 = Instant::now();
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(t0.elapsed() < Duration::from_millis(1500), "started late");
        assert!(r.extensions().get::<telemetry::Deferred>().is_none());
        let got = chunks(r, t0).await;
        let (last, keepalives) = got.split_last().unwrap();
        assert!(keepalives.len() >= 2, "{got:?}");
        for (i, (at, data)) in keepalives.iter().enumerate() {
            assert_eq!(data.as_slice(), crate::push::KEEPALIVE);
            // First when the interval has passed since the body was read, then every interval.
            let due = 1.0 + i as f64;
            assert!(
                *at >= due - 0.05 && *at < due + 0.5,
                "keepalive {i} at {at}s"
            );
        }
        let mut expected = Vec::new();
        let mut status = Vec::new();
        push_data(&mut status, b"unpack ok\n");
        push_data(
            &mut status,
            b"ng refs/heads/main git-acl: Git server unavailable\n",
        );
        push_flush(&mut status);
        let mut band1 = vec![1u8];
        band1.extend_from_slice(&status);
        push_data(&mut expected, &band1);
        push_flush(&mut expected);
        assert_eq!(last.1, expected, "{:?}", String::from_utf8_lossy(&last.1));
        // Keepalive disabled (0): the whole response again.
        let off = keepalive_gateway("off", 0).await;
        off.gw
            .policy
            .source()
            .head_delay_ms
            .store(1500, Ordering::SeqCst);
        let r = whole(respond(&off, failing_push("report-status side-band-64k")).await).await;
        assert_eq!(r, fast);
        for a in [&app, &off] {
            let _ = std::fs::remove_dir_all(&a.gw.cfg.state_dir);
        }
    }

    /// The push permit is held until the result is known, also when the response started
    /// before: a second push is refused meanwhile, and admitted once the first one ended.
    #[tokio::test]
    async fn streamed_push_holds_its_permit_until_the_result() {
        let mut cfg = test_cfg();
        cfg.state_dir =
            std::env::temp_dir().join(format!("git-acl-keepalive-permit-{}", std::process::id()));
        cfg.push_keepalive_secs = 1;
        cfg.limits.max_concurrent_pushes = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2000, Ordering::SeqCst);
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), 0);
        let second = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
        let got = chunks(r, Instant::now()).await;
        assert!(got.len() >= 2);
        assert_eq!(app.limits.available_pushes(), 1);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// A client gone after the response started (body dropped): the processing is stopped and
    /// the permit released, as when a handler was dropped before.
    #[tokio::test]
    async fn dropped_stream_stops_the_processing() {
        let app = keepalive_gateway("dropped", 1).await;
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(30_000, Ordering::SeqCst);
        let before = app.limits.available_pushes();
        let r = respond(&app, failing_push("report-status side-band-64k")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), before - 1);
        let pushes = app.gw.cfg.state_dir.join("pushes");
        let count = || std::fs::read_dir(&pushes).map(|d| d.count()).unwrap_or(0);
        assert_eq!(
            count(),
            1,
            "the processing works in its temporary repository"
        );
        drop(r);
        for _ in 0..50 {
            if app.limits.available_pushes() == before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(app.limits.available_pushes(), before);
        // Its temporary repository is gone too: the processing was dropped, not left running.
        assert_eq!(count(), 0, "{pushes:?}");
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// What a push without keepalive did when its client left (#85, basis of the keepalive's
    /// cancellation): hyper drops the handler of a closed connection, so the processing stops
    /// and its push permit comes back long before the processing would have ended.
    #[tokio::test(flavor = "multi_thread")]
    async fn whole_push_is_cancelled_when_its_client_leaves() {
        use tokio::io::AsyncWriteExt;
        let app = keepalive_gateway("whole-gone", 0).await;
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(5_000, Ordering::SeqCst);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (parts, body) = failing_push("report-status side-band-64k").into_parts();
        let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let mut req = format!("POST {} HTTP/1.1\r\nhost: {addr}\r\n", parts.uri);
        for (k, v) in &parts.headers {
            req.push_str(&format!("{k}: {}\r\n", v.to_str().unwrap()));
        }
        req.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
        let before = app.limits.available_pushes();
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        c.write_all(&body).await.unwrap();
        // The handler holds the permit while it waits on the tip read (5 s).
        let mut held = false;
        for _ in 0..100 {
            if app.limits.available_pushes() < before {
                held = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(held);
        let t = Instant::now();
        drop(c);
        while app.limits.available_pushes() < before && t.elapsed() < Duration::from_secs(4) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(app.limits.available_pushes(), before);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    /// Request body that never ends (a client that stalls).
    struct Stalled;
    impl futures_core::Stream for Stalled {
        type Item = Result<axum::body::Bytes, std::io::Error>;
        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn ready_is_outside_the_connection_limit() {
        use tower::ServiceExt;
        let mut cfg = test_cfg();
        cfg.limits.max_connections = 1;
        let (app, _, _) =
            gateway_cfg(false, Who::default(), cfg, crate::Telemetry::disabled()).await;
        check(&app).await.unwrap();
        let router = crate::router(app.clone());
        // The only in-flight slot is held by a fetch whose body never arrives.
        let stalled = Request::post("/private/depot.git/git-upload-pack")
            .header("authorization", basic("claire"))
            .body(Body::from_stream(Stalled))
            .unwrap();
        let held = tokio::spawn(router.clone().oneshot(stalled));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let read = get(
            "/private/depot.git/info/refs?service=git-upload-pack",
            Some(&basic("claire")),
        );
        let blocked =
            tokio::time::timeout(Duration::from_millis(300), router.clone().oneshot(read));
        assert!(blocked.await.is_err(), "the slot should be taken");
        for path in ["/ready", "/healthz"] {
            let r = tokio::time::timeout(
                Duration::from_secs(2),
                router.clone().oneshot(get(path, None)),
            )
            .await
            .expect(path)
            .unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{path}");
        }
        held.abort();
    }

    #[tokio::test]
    async fn unknown_identity_never_takes_a_push_slot() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 2,
                ..Default::default()
            },
            "unknown",
        )
        .await;
        let reads = head_reads(&app);
        // Absent from `.org/users.yaml` (rules in memory): same 403 as for a read, refused
        // before the limit and the permit, without any read.
        for declared in [true, false, true, false] {
            let zoe = basic_with("zoe", "oidc:user_z:zoe@gmail.com");
            let (status, body) = call(&app, push_req_as(&zoe, declared)).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(String::from_utf8_lossy(&body).trim_end(), ACCESS_DENIED);
            assert_eq!(app.limits.available_pushes(), 1);
        }
        // Refused by the directory, not by the permit: 403 even while the permit is taken.
        let held = app.limits.try_push().unwrap();
        let zoe = basic_with("zoe", "oidc:user_z:zoe@gmail.com");
        assert_eq!(
            call(&app, push_req_as(&zoe, false)).await.0,
            StatusCode::FORBIDDEN
        );
        drop(held);
        assert_eq!(head_reads(&app), reads);
        // Members are unaffected: claire's limit and the permit are intact.
        for _ in 0..2 {
            assert_eq!(
                call(&app, push_req("claire", false)).await.0,
                StatusCode::OK
            );
        }
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn preflight_takes_no_push_slot() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                ..Default::default()
            },
            "preflight",
        )
        .await;
        let held = app.limits.try_push().unwrap();
        // Git's pre-flight request only checks access: answered while the permit is taken.
        assert_eq!(call(&app, push_req("claire", true)).await.0, StatusCode::OK);
        assert_eq!(app.limits.available_pushes(), 0);
        // Declaring 4 bytes cannot carry a push: a longer body or another content is refused.
        for body in ["0000000000", "0006a\n"] {
            let r = Request::post("/private/depot.git/git-receive-pack")
                .header("authorization", basic("claire"))
                .header(header::CONTENT_LENGTH, "4")
                .body(Body::from(body))
                .unwrap();
            assert_eq!(call(&app, r).await.0, StatusCode::BAD_REQUEST, "{body:?}");
        }
        // A push request still needs the permit.
        assert_eq!(
            call(&app, push_req("claire", false)).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        drop(held);
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn rate_limit_is_checked_before_the_permit() {
        let app = push_gateway(
            crate::LimitsConfig {
                max_concurrent_pushes: 1,
                pushes_per_minute: 1,
                ..Default::default()
            },
            "rate",
        )
        .await;
        const ADV: &str = "/private/depot.git/info/refs?service=git-receive-pack";
        let advertise = |user: &str| get(ADV, Some(&basic(user)));
        // Advertisements and pre-flight requests are not counted.
        for _ in 0..3 {
            assert_ne!(
                call(&app, advertise("claire")).await.0,
                StatusCode::TOO_MANY_REQUESTS
            );
            assert_eq!(call(&app, push_req("claire", true)).await.0, StatusCode::OK);
        }
        assert_ne!(
            call(&app, push_command_req("claire")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        // Limit reached: refused at once, the permit stays free for others.
        for _ in 0..2 {
            let r = respond(&app, push_command_req("claire")).await;
            assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
            let wait: u64 = r.headers()[header::RETRY_AFTER]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!((1..=60).contains(&wait), "{wait}");
        }
        // Same refusal line as before admission moved. Git prints the body of a refused
        // advertisement (first request of the next push), not that of a refused POST.
        for req in [push_command_req("claire"), advertise("claire")] {
            let (status, body) = call(&app, req).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
            let body = String::from_utf8_lossy(&body);
            assert!(body.contains(": rate-limit: "), "{body}");
        }
        assert!(app.limits.try_push().is_some());
        // Per identity: etienne is not limited by claire's pushes.
        assert_ne!(
            call(&app, push_command_req("etienne")).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        let _ = std::fs::remove_dir_all(&app.gw.cfg.state_dir);
    }

    #[tokio::test]
    async fn ready_answers_from_memory_while_josh_is_slow() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        let ready = || async { call(&app, get("/ready", None)).await.0 };
        assert_eq!(ready().await, StatusCode::OK);
        // The last success is recent: answered without a new tip read.
        let reads = head_reads(&app);
        for _ in 0..20 {
            assert_eq!(ready().await, StatusCode::OK);
        }
        assert_eq!(head_reads(&app), reads);
    }

    /// At most READY_MAX_PROBES probes wait for a refresh. Further probes use the last known
    /// state, so a public flood cannot make a healthy instance fail its host check.
    #[tokio::test]
    async fn ready_probes_are_bounded() {
        let (app, _) = gateway(false).await;
        check(&app).await.unwrap();
        assert_eq!(call(&app, get("/ready", None)).await.0, StatusCode::OK);
        let held = app
            .readiness
            .probes
            .try_acquire_many(readiness::READY_MAX_PROBES as u32)
            .unwrap();
        let started = Instant::now();
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
        assert!(started.elapsed() < Duration::from_millis(100));
        drop(held);

        // Without a cached success, saturation still fails fast and remains status-only.
        let (cold, _) = gateway(false).await;
        let cold_held = cold
            .readiness
            .probes
            .try_acquire_many(readiness::READY_MAX_PROBES as u32)
            .unwrap();
        let (status, body) = call(&cold, get("/ready", None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body.is_empty());
        drop(cold_held);
        let (status, body) = call(&app, get("/ready", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn unhardened_josh_is_refused() {
        // First request without prior check: verified inline, refused.
        let (fresh, _) = gateway(true).await;
        assert_eq!(
            info_refs(&fresh, "etienne").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            fresh.gw.josh.hardening().load(Ordering::SeqCst),
            JOSH_UNSAFE
        );

        let (app, _) = gateway(true).await;
        assert!(matches!(check(&app).await, Err(PktError::NotHardened(_))));
        assert_eq!(
            info_refs(&app, "etienne").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            upload_req(&app, "etienne", H1, false).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            call(&app, get("/ready", None)).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[tokio::test]
    async fn upstream_read_denial_is_502_and_tenants_are_told() {
        let (app, _, deny) = gateway_with(false, Who::default(), None).await;
        check(&app).await.unwrap();
        deny.store(true, Ordering::SeqCst);
        let r = respond(
            &app,
            get(
                "/private/depot.git/info/refs?service=git-upload-pack",
                Some(&basic("claire")),
            ),
        )
        .await;
        assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
        assert!(r.headers().get(header::WWW_AUTHENTICATE).is_none());
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("SECRET"));
        assert_eq!(app.gw.tenants.denied.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn v2_command_is_refused() {
        let (app, seen) = gateway(false).await;
        check(&app).await.unwrap();
        let n = seen.lock().unwrap().len();
        let mut b = Vec::new();
        push_data(&mut b, b"command=ls-refs\n");
        b.extend_from_slice(b"0001");
        push_data(&mut b, b"ref-prefix refs/tags/\n");
        push_flush(&mut b);
        let (st, _) = call(
            &app,
            Request::post("/private/depot.git/git-upload-pack")
                .header("authorization", basic("etienne"))
                .header("git-protocol", "version=2")
                .body(Body::from(b))
                .unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(seen.lock().unwrap().len(), n);
    }

    #[tokio::test]
    async fn announced_table_is_per_repo_identity_and_bounded_in_time() {
        let (app, _) = gateway(false).await;
        let s = session(&app).await;
        app.remember(&s, "claire", "aa", H1);
        assert_eq!(app.announced_head(&s, "claire", "aa").as_deref(), Some(H1));
        assert_eq!(app.announced_head(&s, "bob", "aa"), None);
        // Another repository (another workspace): nothing.
        let other = RepoSession {
            tenant: TenantContext {
                id: "other".into(),
                repo: REPO.into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
            josh: app
                .gw
                .josh
                .lease(&resolution().tenant, JoshOp::Read)
                .await
                .unwrap(),
        };
        assert_eq!(app.announced_head(&other, "claire", "aa"), None);
        app.announced.lock().unwrap().insert(
            (s.cache_key(), "claire".into(), "old".into()),
            (
                H1.into(),
                Instant::now() - ANNOUNCE_RETENTION - Duration::from_secs(1),
            ),
        );
        assert_eq!(app.announced_head(&s, "claire", "old"), None);
    }

    // ---- Telemetry privacy canary.

    /// Captures every field of every `tracing` event emitted by the telemetry module.
    #[derive(Clone, Default)]
    #[cfg(feature = "telemetry")]
    struct TelemetryLogs(Arc<Mutex<String>>);

    #[cfg(feature = "telemetry")]
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TelemetryLogs {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct V<'a>(&'a mut String);
            impl tracing::field::Visit for V<'_> {
                fn record_debug(&mut self, f: &tracing::field::Field, v: &dyn std::fmt::Debug) {
                    self.0.push_str(&format!("{}={v:?} ", f.name()));
                }
            }
            if event
                .metadata()
                .target()
                .starts_with("gitacl_gateway::telemetry")
            {
                event.record(&mut V(&mut self.0.lock().unwrap()));
            }
        }
    }

    /// Gateway with in-memory OpenTelemetry exporters, served over real HTTP.
    #[cfg(feature = "telemetry")]
    async fn traced_gateway(
        state_dir: &std::path::Path,
        max_connections: Option<usize>,
    ) -> (
        String,
        Arc<TestApp>,
        opentelemetry_sdk::trace::InMemorySpanExporter,
        opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) {
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state_dir.to_path_buf();
        cfg.prepare_state_dir().unwrap();
        if let Some(max) = max_connections {
            cfg.limits.max_connections = max;
        }
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        set_head(&app, HCANARY);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (base, app, spans, metrics)
    }

    #[cfg(feature = "telemetry")]
    fn private_state_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gitacl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Everything a test can see of exported telemetry, as text.
    #[cfg(feature = "telemetry")]
    fn exported(
        app: &TestApp,
        spans: &opentelemetry_sdk::trace::InMemorySpanExporter,
        metrics: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) -> (String, String) {
        app.gw.telemetry.flush();
        (
            format!("{:?}", spans.get_finished_spans().unwrap()),
            format!("{:?}", metrics.get_finished_metrics().unwrap()),
        )
    }

    /// `Authorization` value for `user`/`secret` (both with `MARK` replaced by the marker).
    /// Records every encoded form of the credential in `forms`: the exact header value and its
    /// base64 text, which do not contain the marker themselves.
    #[cfg(feature = "telemetry")]
    fn marked_credential(user: &str, secret: &str, forms: &mut Vec<String>) -> String {
        let (user, secret) = (user.replace("MARK", CANARY), secret.replace("MARK", CANARY));
        let header = basic_with(&user, &secret);
        let b64 = header["Basic ".len()..].to_string();
        forms.extend([header.clone(), b64]);
        header
    }

    /// Drives real requests whose path, query string, Basic credentials, identity fields
    /// (subject, issuer, e-mail, name), ref name, file names and response content all carry a
    /// marker, and checks that no exported span, metric, resource, or telemetry log field
    /// contains the marker or an encoded form of a credential.
    #[tokio::test]
    #[cfg(feature = "telemetry")]
    async fn telemetry_canary_never_leaves_the_process() {
        let logs = TelemetryLogs::default();
        let _log_guard =
            crate::telemetry::capture_logs(tracing_subscriber::layer::SubscriberExt::with(
                tracing_subscriber::Registry::default(),
                logs.clone(),
            ));
        let state = private_state_dir("canary");
        let (base, app, spans, metrics) = traced_gateway(&state, None).await;
        let http = reqwest::Client::new();
        let mark = |s: &str| s.replace("MARK", CANARY);
        let mut forms = Vec::new();
        let auth =
            |user: &str, forms: &mut Vec<String>| marked_credential(user, "MARK_token", forms);

        // Unknown repository whose path carries the marker.
        let r = http
            .get(format!(
                "{base}{}",
                mark("/MARK_org/MARK_repo.git/info/refs?service=git-upload-pack&MARK_q=1")
            ))
            .header("authorization", auth("claire", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        // Account absent from the directory, named after the marker.
        let r = http
            .get(format!(
                "{base}/private/depot.git/info/refs?service=git-upload-pack&{}=1",
                mark("MARK_q")
            ))
            .header("authorization", auth("MARK_user", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        // OIDC-like identities: subject, e-mail, issuer and name all carry the marker.
        for secret in [
            "oidc:MARK_sub:MARK@example.com",
            "oidc-iss:MARK.example:MARK_sub2:MARK_2@example.com",
        ] {
            let r = http
                .get(format!(
                    "{base}/private/depot.git/info/refs?service=git-upload-pack"
                ))
                .header(
                    "authorization",
                    marked_credential("MARK_person", secret, &mut forms),
                )
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 403);
        }
        // Advertisement of a view whose filter names the marked folder.
        let r = http
            .get(format!(
                "{base}/private/depot.git/info/refs?service=git-upload-pack&{}=1",
                mark("MARK_q")
            ))
            .header("authorization", auth("claire", &mut forms))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let adv = r.bytes().await.unwrap();
        let tip = String::from_utf8_lossy(
            &pktline::parse(&adv)
                .unwrap()
                .iter()
                .find_map(|p| match p {
                    pktline::Pkt::Data(d) if d.ends_with(b"refs/heads/main\n") => {
                        Some(d[..40].to_vec())
                    }
                    _ => None,
                })
                .unwrap(),
        )
        .into_owned();
        // Upload-pack: the (fake) josh echoes the filter, so the streamed body carries the marker.
        let mut b = Vec::new();
        push_data(&mut b, format!("want {tip} side-band-64k\n").as_bytes());
        push_flush(&mut b);
        push_data(&mut b, b"done\n");
        let r = http
            .post(format!(
                "{base}/private/depot.git/git-upload-pack?{}",
                mark("MARK_q")
            ))
            .header("authorization", auth("claire", &mut forms))
            .header("content-type", "application/x-git-upload-pack-request")
            .body(b)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let echoed = String::from_utf8_lossy(&r.bytes().await.unwrap()).into_owned();
        assert!(echoed.contains(CANARY), "{echoed}");
        // Push to a branch named after the marker, with a marked commit message in the pack.
        let mut b = Vec::new();
        push_data(
            &mut b,
            mark(&format!(
                "{H1} {H2} refs/heads/MARK_branch\0report-status side-band-64k\n"
            ))
            .as_bytes(),
        );
        push_flush(&mut b);
        b.extend_from_slice(mark("PACK MARK_commit_message").as_bytes());
        let r = http
            .post(format!("{base}/private/depot.git/git-receive-pack"))
            .header("authorization", auth("etienne", &mut forms))
            .header("content-type", "application/x-git-receive-pack-request")
            .body(b)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.bytes().await.unwrap();
        // Probes.
        for p in ["/ready", "/healthz"] {
            http.get(format!("{base}{p}")).send().await.unwrap();
        }
        // Let the server finish ending the streamed responses.
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The telemetry module logs nothing on the paths above: a setting carrying the marker is
        // refused, on this thread, with a telemetry log line, so the log check below is shown to
        // see that module's lines (same capture, same filter).
        let refused = crate::Telemetry::from_lookup(|name| {
            (name == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| mark("https://MARK.example/?MARK_q=1"))
        });
        assert!(!refused.is_enabled());

        let (spans_txt, metrics_txt) = exported(&app, &spans, &metrics);
        let logs_txt = logs.0.lock().unwrap().clone();
        assert!(
            logs_txt.contains("telemetry export disabled"),
            "the telemetry log capture saw no line: {logs_txt:?}"
        );
        // The test sees real telemetry: not a vacuous pass.
        for expected in [
            "gateway.request",
            "gateway.queue",
            "gateway.authenticate",
            "directory.person",
            "acl.filter",
            "josh.upload",
            "response.stream",
            "push.receive",
            "\"receive_pack\"",
            "\"private/depot\"",
            "\"completed\"",
        ] {
            assert!(spans_txt.contains(expected), "span output lacks {expected}");
        }
        assert!(metrics_txt.contains("gitfacet.gateway.requests"));
        // `/ready`, outside the concurrency limit, is still counted.
        assert!(
            metrics_txt.contains("\"probe\""),
            "/ready not counted: {metrics_txt}"
        );
        for (what, txt) in [
            ("spans", &spans_txt),
            ("metrics", &metrics_txt),
            ("telemetry logs", &logs_txt),
        ] {
            assert!(
                !txt.contains(CANARY),
                "{what} contain the canary marker: {txt}"
            );
            for form in &forms {
                assert!(
                    !txt.contains(form.as_str()),
                    "{what} contain an encoded credential ({form}): {txt}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// Waiting for a slot of the concurrency limit is measured (`gateway.queue`) and is part of
    /// the request's duration; what clients get is unchanged.
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn queue_wait_is_part_of_the_request() {
        let state = private_state_dir("queue");
        let (base, app, spans, _) = traced_gateway(&state, Some(1)).await;
        let http = reqwest::Client::new();
        let url = format!("{base}/private/depot.git/info/refs?service=git-upload-pack");
        // Holds the only slot for 400 ms (slow identity check).
        let first = tokio::spawn(
            http.get(&url)
                .header("authorization", basic_with("claire", "slow"))
                .send(),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = http
            .get(&url)
            .header("authorization", basic_with("claire", "x"))
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), 200);
        second.bytes().await.unwrap();
        let first = first.await.unwrap().unwrap();
        assert_eq!(first.status(), 200);
        first.bytes().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let took = |name: &str| -> Vec<Duration> {
            let mut d: Vec<Duration> = finished
                .iter()
                .filter(|s| s.name == name)
                .map(|s| s.end_time.duration_since(s.start_time).unwrap())
                .collect();
            d.sort();
            d
        };
        let queued = took("gateway.queue");
        assert_eq!(queued.len(), 2, "{queued:?}");
        // The second request waited for the first one's slot (about 300 ms).
        assert!(queued[0] < Duration::from_millis(100), "{queued:?}");
        assert!(queued[1] >= Duration::from_millis(200), "{queued:?}");
        // Both requests last at least that long: the wait is inside the request span.
        let requests = took("gateway.request");
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0] >= Duration::from_millis(200), "{requests:?}");
        let _ = std::fs::remove_dir_all(&state);
    }

    /// #85: a push answered with keepalive packets is measured to its last byte. `push.receive`
    /// ends with the response and `push.run` is recorded from the processing task; an error
    /// reported in the Git status keeps the outcome of its HTTP status (`error`) on the phase
    /// and on the request, whose status class stays the real one (`2xx`).
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn streamed_push_telemetry_keeps_its_outcome() {
        let state = private_state_dir("keepalive-telemetry");
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state.clone();
        cfg.push_keepalive_secs = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let http = reqwest::Client::new();
        let send = |caps: &'static str| {
            let (parts, body) = failing_push(caps).into_parts();
            let http = http.clone();
            let base = base.clone();
            async move {
                let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
                let r = http
                    .post(format!("{base}{}", parts.uri))
                    .headers(parts.headers)
                    .body(body)
                    .send()
                    .await
                    .unwrap();
                let st = r.status();
                (st, r.bytes().await.unwrap())
            }
        };
        let (st, _) = send("report-status side-band-64k").await;
        assert_eq!(st, 502);
        app.gw
            .policy
            .source()
            .head_delay_ms
            .store(2200, Ordering::SeqCst);
        let (st, body) = send("report-status side-band-64k").await;
        assert_eq!(st, 200);
        assert!(body.starts_with(crate::push::KEEPALIVE));
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let attr = |s: &opentelemetry_sdk::trace::SpanData, k: &str| {
            s.attributes
                .iter()
                .find(|a| a.key.as_str() == k)
                .map(|a| a.value.to_string())
        };
        let pushes: Vec<_> = finished
            .iter()
            .filter(|s| {
                s.name == "gateway.request"
                    && attr(s, "operation").as_deref() == Some("receive_pack")
            })
            .collect();
        assert_eq!(pushes.len(), 2);
        let (fast, slow) = (pushes[0], pushes[1]);
        assert_eq!(attr(fast, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(fast, "http.status_class").as_deref(), Some("5xx"));
        assert_eq!(attr(slow, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(slow, "http.status_class").as_deref(), Some("2xx"));
        assert_eq!(attr(slow, "stream.end").as_deref(), Some("completed"));
        let phases =
            |name: &str, parent: &opentelemetry_sdk::trace::SpanData| -> Vec<(String, Duration)> {
                finished
                    .iter()
                    .filter(|s| s.name == name && s.parent_span_id == parent.span_context.span_id())
                    .map(|s| {
                        (
                            attr(s, "outcome").unwrap_or_default(),
                            s.end_time.duration_since(s.start_time).unwrap(),
                        )
                    })
                    .collect()
            };
        for (req, min) in [(fast, Duration::ZERO), (slow, Duration::from_millis(2200))] {
            let receive = phases("push.receive", req);
            assert_eq!(receive.len(), 1, "{receive:?}");
            assert_eq!(receive[0].0, "error");
            assert!(receive[0].1 >= min, "{receive:?}");
            let run = phases("push.run", req);
            assert_eq!(run.len(), 1, "{run:?}");
            assert_eq!(run[0].0, "error");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// #85: a streamed push whose processing panics is counted as a failure, never as a
    /// success: `error` on `push.run`, on `push.receive` and on the request (status class
    /// `2xx`), and the client gets "push outcome unknown". Its log lines are checked by
    /// `push::tests::detached_task_panic_is_logged_and_releases_its_permit` (this runtime has
    /// several threads, so the per-thread log capture would not see them here).
    #[tokio::test(flavor = "multi_thread")]
    #[cfg(feature = "telemetry")]
    async fn streamed_push_panic_is_counted_as_an_error() {
        let state = private_state_dir("keepalive-panic");
        let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
        let metrics = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let telemetry = crate::Telemetry::with_exporters(spans.clone(), metrics.clone());
        let mut cfg = test_cfg();
        cfg.state_dir = state.clone();
        cfg.push_keepalive_secs = 1;
        cfg.prepare_state_dir().unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), cfg, telemetry).await;
        check(&app).await.unwrap();
        assert_eq!(info_refs(&app, "etienne").await.0, StatusCode::OK);
        let src = app.gw.policy.source();
        src.head_delay_ms.store(1200, Ordering::SeqCst);
        src.head_panic.store(true, Ordering::SeqCst);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (parts, body) = failing_push("report-status side-band-64k").into_parts();
        let body = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        let r = reqwest::Client::new()
            .post(format!("{base}{}", parts.uri))
            .headers(parts.headers)
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let body = r.bytes().await.unwrap();
        assert!(body.starts_with(crate::push::KEEPALIVE));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("push outcome unknown"), "{text}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.gw.telemetry.flush();
        let finished = spans.get_finished_spans().unwrap();
        let attr = |s: &opentelemetry_sdk::trace::SpanData, k: &str| {
            s.attributes
                .iter()
                .find(|a| a.key.as_str() == k)
                .map(|a| a.value.to_string())
        };
        let push = finished
            .iter()
            .find(|s| {
                s.name == "gateway.request"
                    && attr(s, "operation").as_deref() == Some("receive_pack")
            })
            .expect("push request span");
        assert_eq!(attr(push, "outcome").as_deref(), Some("error"));
        assert_eq!(attr(push, "http.status_class").as_deref(), Some("2xx"));
        for phase in ["push.receive", "push.run"] {
            let got: Vec<_> = finished
                .iter()
                .filter(|s| s.name == phase && s.parent_span_id == push.span_context.span_id())
                .map(|s| attr(s, "outcome").unwrap_or_default())
                .collect();
            assert_eq!(got, vec!["error".to_string()], "{phase}");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    // ---- End-to-end example and overhead measurement (manual: `--ignored`, see
    // docs/observability.md). Both export real OTLP/HTTP protobuf to a receiver on 127.0.0.1.

    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
    #[cfg(feature = "telemetry")]
    use opentelemetry_proto::tonic::common::v1::{any_value, KeyValue as PbKeyValue};

    #[derive(Default)]
    #[cfg(feature = "telemetry")]
    struct Received {
        traces: Vec<ExportTraceServiceRequest>,
        metrics: Vec<ExportMetricsServiceRequest>,
        authorized: usize,
        posts: usize,
        bytes: usize,
    }

    /// Minimal OTLP/HTTP receiver: decodes every export with the OTLP protobuf schema.
    #[cfg(feature = "telemetry")]
    async fn otlp_receiver() -> (String, Arc<Mutex<Received>>) {
        let got: Arc<Mutex<Received>> = Arc::default();
        let g = got.clone();
        let app = axum::Router::new().fallback(move |req: Request<Body>| {
            let got = g.clone();
            async move {
                let path = req.uri().path().to_string();
                let authorized = req.headers().get("authorization").is_some();
                let body = axum::body::to_bytes(req.into_body(), 64 << 20)
                    .await
                    .unwrap();
                let mut r = got.lock().unwrap();
                r.posts += 1;
                r.bytes += body.len();
                r.authorized += usize::from(authorized);
                match path.as_str() {
                    "/v1/traces" => r
                        .traces
                        .push(prost::Message::decode(body.as_ref()).expect("OTLP traces")),
                    "/v1/metrics" => r
                        .metrics
                        .push(prost::Message::decode(body.as_ref()).expect("OTLP metrics")),
                    _ => panic!("unexpected OTLP path"),
                }
                StatusCode::OK
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://{addr}"), got)
    }

    #[cfg(feature = "telemetry")]
    fn pb_attrs(attrs: &[PbKeyValue]) -> String {
        attrs
            .iter()
            .map(|kv| {
                let v = match kv.value.as_ref().and_then(|v| v.value.as_ref()) {
                    Some(any_value::Value::StringValue(s)) => s.clone(),
                    Some(any_value::Value::IntValue(i)) => i.to_string(),
                    Some(any_value::Value::BoolValue(b)) => b.to_string(),
                    Some(any_value::Value::DoubleValue(d)) => d.to_string(),
                    other => format!("{other:?}"),
                };
                format!("{}={v}", kv.key)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[cfg(feature = "telemetry")]
    async fn gateway_exporting_to(endpoint: &str) -> (String, Arc<TestApp>) {
        let telemetry = crate::telemetry::build_otlp(endpoint, 1.0).unwrap();
        let (app, _, _) = gateway_cfg(false, Who::default(), test_cfg(), telemetry).await;
        check(&app).await.unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(app.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        (base, app)
    }

    /// `git ls-remote` against the gateway, exported over OTLP/HTTP to a local receiver; prints
    /// what the receiver decoded.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "manual: prints an example export"]
    #[cfg(feature = "telemetry")]
    async fn telemetry_example_ls_remote() {
        let (endpoint, got) = otlp_receiver().await;
        // SAFETY of the test: run alone (`--exact`); the exporter reads it at build time.
        std::env::set_var(
            "OTEL_EXPORTER_OTLP_HEADERS",
            "authorization=Basic%20dGVzdA==",
        );
        let (base, app) = gateway_exporting_to(&endpoint).await;
        std::env::remove_var("OTEL_EXPORTER_OTLP_HEADERS");
        let url = base.replace("http://", "http://claire:x@") + "/private/depot.git";
        let home = private_state_dir("lsremote-home");
        std::fs::create_dir_all(&home).unwrap();
        let out = tokio::process::Command::new("git")
            .args(["ls-remote", &url])
            .env("HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .await
            .unwrap();
        println!(
            "git ls-remote exit={} stdout:\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout)
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        app.gw.telemetry.shutdown().await;
        let r = got.lock().unwrap();
        println!(
            "receiver: {} POSTs, {} bytes, {} with an authorization header",
            r.posts, r.bytes, r.authorized
        );
        for req in &r.traces {
            for rs in &req.resource_spans {
                if let Some(res) = &rs.resource {
                    println!("resource: {}", pb_attrs(&res.attributes));
                }
                for ss in &rs.scope_spans {
                    for sp in &ss.spans {
                        let ms = (sp.end_time_unix_nano - sp.start_time_unix_nano) as f64 / 1e6;
                        println!(
                            "span {:<20} {:>8.3} ms parent={} {}",
                            sp.name,
                            ms,
                            !sp.parent_span_id.is_empty(),
                            pb_attrs(&sp.attributes)
                        );
                    }
                }
            }
        }
        #[cfg(feature = "telemetry")]
        use opentelemetry_proto::tonic::metrics::v1::metric::Data;
        for req in &r.metrics {
            for rm in &req.resource_metrics {
                for sm in &rm.scope_metrics {
                    for m in &sm.metrics {
                        match &m.data {
                            Some(Data::Sum(s)) => {
                                for p in &s.data_points {
                                    println!(
                                        "metric {} {} value={:?}",
                                        m.name,
                                        pb_attrs(&p.attributes),
                                        p.value
                                    );
                                }
                            }
                            Some(Data::Histogram(h)) => {
                                for p in &h.data_points {
                                    println!(
                                        "metric {} {} count={} sum={:?}",
                                        m.name,
                                        pb_attrs(&p.attributes),
                                        p.count,
                                        p.sum
                                    );
                                }
                            }
                            other => println!("metric {} {other:?}", m.name),
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&home);
        assert!(out.status.success());
        assert!(!r.traces.is_empty() && !r.metrics.is_empty());
    }

    /// Mean and percentiles of `n` sequential `info/refs` requests.
    #[cfg(feature = "telemetry")]
    async fn measure(base: &str, n: usize) -> (f64, f64, f64) {
        let http = reqwest::Client::new();
        let url = format!("{base}/private/depot.git/info/refs?service=git-upload-pack");
        let mut times = Vec::with_capacity(n);
        for _ in 0..n {
            let t = Instant::now();
            let r = http
                .get(&url)
                .header("authorization", basic("claire"))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            r.bytes().await.unwrap();
            times.push(t.elapsed().as_secs_f64() * 1e6);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mean = times.iter().sum::<f64>() / n as f64;
        (mean, times[n / 2], times[n * 99 / 100])
    }

    /// Overhead of telemetry: same request loop with export off, then on (to 127.0.0.1).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "manual: overhead measurement, run with --release"]
    #[cfg(feature = "telemetry")]
    async fn telemetry_overhead() {
        const N: usize = 5000;
        // Cost of the instrumentation calls when no request trace is installed.
        let t = Instant::now();
        for _ in 0..1_000_000 {
            crate::telemetry::timed(Phase::Filter, async {}, |_| PhaseOutcome::Ok).await;
            gitacl_core::observe::record(
                gitacl_core::observe::Probe::Rules(gitacl_core::observe::CacheUse::Hit),
                Instant::now(),
            );
        }
        println!(
            "disabled: one timed() + one observe::record() = {:.1} ns",
            t.elapsed().as_nanos() as f64 / 1e6
        );
        let (off, _, _) = gateway_with(false, Who::default(), None).await;
        check(&off).await.unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let off_base = format!("http://{}", l.local_addr().unwrap());
        let router = crate::router(off.clone());
        tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
        let (endpoint, got) = otlp_receiver().await;
        let (on_base, on) = gateway_exporting_to(&endpoint).await;
        // Warm-up, then alternate rounds to spread machine noise over both.
        measure(&off_base, 500).await;
        measure(&on_base, 500).await;
        for round in 0..3 {
            let a = measure(&off_base, N).await;
            let b = measure(&on_base, N).await;
            println!(
                "round {round}: off mean {:.0} µs p50 {:.0} p99 {:.0} | on mean {:.0} µs p50 {:.0} p99 {:.0}",
                a.0, a.1, a.2, b.0, b.1, b.2
            );
        }
        on.gw.telemetry.shutdown().await;
        let r = got.lock().unwrap();
        let spans: usize = r
            .traces
            .iter()
            .flat_map(|t| &t.resource_spans)
            .flat_map(|rs| &rs.scope_spans)
            .map(|ss| ss.spans.len())
            .sum();
        println!(
            "receiver: {} POSTs, {} bytes, {spans} spans",
            r.posts, r.bytes
        );
    }
}
