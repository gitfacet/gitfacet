//! Tests for `ControlPlaneResolver` against a fake control plane (axum, loopback).

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::Json;

const SECRET: &str = "test-secret-value-0123456789abcdefghijkl";
const WS: &str = "0b7c1d2e-3f40-4a5b-8c6d-7e8f90a1b2c3";
const TOKEN: &str = "ghs_verySecretTestToken42";
const MANAGED_PATH: &str = "acme/workspace";
const STORAGE_REPO: &str = "gitfacet-repos/r-01jabcdef0123456789";

#[derive(Clone)]
struct Fake {
    inner: Arc<Mutex<FakeState>>,
    calls: Arc<AtomicUsize>,
}

struct FakeState {
    status: u16,
    body: serde_json::Value,
    health: u16,
    delay: Duration,
    requests: Vec<(Option<String>, serde_json::Value)>,
    signed_headers: Vec<(Option<String>, Option<String>, Option<String>)>,
}

fn grant_body(repo: &str, expires_at: &str) -> serde_json::Value {
    serde_json::json!({
        "workspace_id": WS,
        "workspace_slug": "acme",
        "repo": repo,
        "branch": "main",
        "token": TOKEN,
        "expires_at": expires_at,
    })
}

fn managed_grant() -> serde_json::Value {
    let mut body = grant_body(MANAGED_PATH, &in_hours(1));
    body["upstream_repo"] = STORAGE_REPO.into();
    body
}

fn rfc3339(unix: i64) -> String {
    // Inverse of days_from_civil (Howard Hinnant), to build expiry timestamps.
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

fn in_hours(h: i64) -> String {
    rfc3339(unix_now() + h * 3600)
}

async fn start(status: u16, body: serde_json::Value) -> (Fake, String) {
    let fake = Fake {
        inner: Arc::new(Mutex::new(FakeState {
            status,
            body,
            health: 200,
            delay: Duration::ZERO,
            requests: vec![],
            signed_headers: vec![],
        })),
        calls: Arc::new(AtomicUsize::new(0)),
    };
    let app =
        axum::Router::new()
            .route(
                "/api/internal/repo-token",
                post(
                    |State(f): State<Fake>,
                     headers: HeaderMap,
                     Json(v): Json<serde_json::Value>| async move {
                        f.calls.fetch_add(1, Ordering::SeqCst);
                        let auth = headers
                            .get("authorization")
                            .and_then(|h| h.to_str().ok())
                            .map(str::to_string);
                        let signed_headers = (
                            headers
                                .get("x-gitfacet-timestamp")
                                .and_then(|h| h.to_str().ok())
                                .map(str::to_string),
                            headers
                                .get("x-gitfacet-nonce")
                                .and_then(|h| h.to_str().ok())
                                .map(str::to_string),
                            headers
                                .get("x-gitfacet-signature")
                                .and_then(|h| h.to_str().ok())
                                .map(str::to_string),
                        );
                        let (status, body, delay) = {
                            let mut s = f.inner.lock().unwrap();
                            s.requests.push((auth, v));
                            s.signed_headers.push(signed_headers);
                            (s.status, s.body.clone(), s.delay)
                        };
                        tokio::time::sleep(delay).await;
                        (StatusCode::from_u16(status).unwrap(), body.to_string())
                    },
                ),
            )
            .route(
                "/api/health",
                get(|State(f): State<Fake>| async move {
                    let s = f.inner.lock().unwrap().health;
                    (StatusCode::from_u16(s).unwrap(), "{\"ok\":true}")
                }),
            )
            .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fake, format!("http://{addr}"))
}

fn cfg(url: &str) -> SaasConfig {
    SaasConfig {
        control_url: url.to_string(),
        secret: Secret::new(SECRET),
        membership_ttl: DEFAULT_MEMBERSHIP_TTL,
        token_ttl: DEFAULT_TOKEN_TTL,
        timeout: Duration::from_millis(1500),
        signing_required: true,
    }
}

fn identity(subject: &str) -> AuthenticatedIdentity {
    identity_with(subject, false)
}

fn identity_with(subject: &str, machine: bool) -> AuthenticatedIdentity {
    AuthenticatedIdentity {
        person: "alice".into(),
        external_subject: subject.into(),
        issuer: None,
        email: None,
        machine,
        secret_id: None,
    }
}

async fn resolve_machine(
    r: &ControlPlaneResolver,
    path: &str,
    subject: &str,
) -> Result<Resolution, TenantError> {
    let p = RepoPath::parse(path).unwrap();
    let target = RequestTarget {
        host: "git.test",
        repo_path: &p,
    };
    r.resolve(&target, &identity_with(subject, true)).await
}

async fn resolve(
    r: &ControlPlaneResolver,
    path: &str,
    subject: &str,
) -> Result<Resolution, TenantError> {
    let p = RepoPath::parse(path).unwrap();
    let target = RequestTarget {
        host: "git.test",
        repo_path: &p,
    };
    r.resolve(&target, &identity(subject)).await
}

fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |n| {
        vars.iter()
            .find(|(k, _)| *k == n)
            .map(|(_, v)| v.to_string())
    }
}

// ------------------------------------------------------------------ configuration

#[test]
fn configuration_defaults_and_bounds() {
    let base = [
        ("GITFACET_CONTROL_URL", "http://web.railway.internal:3000/"),
        ("INTERNAL_API_SECRET", SECRET),
    ];
    let c = SaasConfig::from_lookup(lookup(&base)).unwrap();
    assert_eq!(c.control_url, "http://web.railway.internal:3000");
    assert_eq!(c.membership_ttl, Duration::from_secs(60));
    assert_eq!(c.token_ttl, Duration::from_secs(2700));
    assert_eq!(c.timeout, Duration::from_millis(3000));
    assert_eq!(c.negative_ttl(), Duration::from_secs(10));

    let with = |extra: (&'static str, &'static str)| {
        let mut v = base.to_vec();
        v.push(extra);
        SaasConfig::from_lookup(lookup(&v))
    };
    assert_eq!(
        with(("GITFACET_MEMBERSHIP_TTL_SECS", "2"))
            .unwrap()
            .negative_ttl(),
        Duration::from_secs(2)
    );
    assert!(with(("GITFACET_MEMBERSHIP_TTL_SECS", "0")).is_err());
    assert!(with(("GITFACET_MEMBERSHIP_TTL_SECS", "301")).is_err());
    assert!(with(("GITFACET_TOKEN_TTL_SECS", "59")).is_err());
    assert!(with(("GITFACET_TOKEN_TTL_SECS", "2701")).is_err());
    assert_eq!(
        with(("GITFACET_TOKEN_TTL_SECS", "60")).unwrap().token_ttl,
        Duration::from_secs(60)
    );
    assert!(with(("GITFACET_CONTROL_TIMEOUT_MS", "x")).is_err());
}

#[test]
fn signing_toggle_accepts_trimmed_case_insensitive_values() {
    let base = [
        ("GITFACET_CONTROL_URL", "http://web.railway.internal:3000"),
        ("INTERNAL_API_SECRET", SECRET),
    ];
    for value in ["0", " false ", "OFF"] {
        let mut vars = base.to_vec();
        vars.push(("INTERNAL_API_SIGNING_REQUIRED", value));
        assert!(
            !SaasConfig::from_lookup(lookup(&vars))
                .unwrap()
                .signing_required
        );
    }
    for value in ["1", " true ", "ON"] {
        let mut vars = base.to_vec();
        vars.push(("INTERNAL_API_SIGNING_REQUIRED", value));
        assert!(
            SaasConfig::from_lookup(lookup(&vars))
                .unwrap()
                .signing_required
        );
    }
}

#[test]
fn missing_variables_are_named_and_secret_never_printed() {
    let e = SaasConfig::from_lookup(lookup(&[]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("GITFACET_CONTROL_URL"), "{e}");
    let e = SaasConfig::from_lookup(lookup(&[("GITFACET_CONTROL_URL", "https://web.test")]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("INTERNAL_API_SECRET"), "{e}");
    let short = "too-short-but-secret";
    let e = SaasConfig::from_lookup(lookup(&[
        ("GITFACET_CONTROL_URL", "https://web.test"),
        ("INTERNAL_API_SECRET", short),
    ]))
    .unwrap_err()
    .to_string();
    assert!(e.contains("32") && !e.contains(short), "{e}");
    let c = SaasConfig::from_lookup(lookup(&[
        ("GITFACET_CONTROL_URL", "https://web.test"),
        ("INTERNAL_API_SECRET", SECRET),
    ]))
    .unwrap();
    assert!(!format!("{c:?}").contains(SECRET));
}

#[test]
fn http_refused_outside_allowed_cases() {
    for ok in [
        "https://web.test",
        "https://web.test:8443/",
        "http://web.railway.internal:3000",
        "http://127.0.0.1:3000",
        "http://localhost:3000",
        "http://[::1]:3000",
    ] {
        assert!(check_control_url(ok, false).is_ok(), "{ok}");
    }
    for bad in [
        "http://web.test",
        "http://web.test:3000",
        "http://railway.internal.evil.test",
        "http://127.0.0.2:3000",
        "ftp://web.test",
        "web.test",
        "https://user:pw@web.test",
        "https://web.test/api",
        "https://web.test?x=1",
        "https://",
    ] {
        assert!(check_control_url(bad, false).is_err(), "{bad}");
    }
    assert!(check_control_url("http://control:8080", true).is_ok());
    assert!(check_control_url("ftp://control", true).is_err());
}

// ------------------------------------------------------------------ validation

#[test]
fn repo_and_subject_validation() {
    assert_eq!(
        normalize_repo("Acme/Company-Brain").as_deref(),
        Some("acme/company-brain")
    );
    assert_eq!(normalize_repo("a/b.c_d").as_deref(), Some("a/b.c_d"));
    for bad in [
        "acme",
        "a/b/c",
        "_acme/x",
        "-a/x",
        ".a/x",
        "a.b/x",
        &format!("{}/x", "a".repeat(40)),
    ] {
        assert!(normalize_repo(bad).is_none(), "{bad}");
    }
    assert!(normalize_repo(&format!("{}/x", "a".repeat(39))).is_some());
    assert!(is_user_subject("user_2abcDEF"));
    assert!(is_machine_subject("mch_2abcDEF"));
    assert!(!is_machine_subject("mch_"));
    assert!(!is_machine_subject("user_abc"));
    assert!(!is_machine_subject(&format!("mch_{}", "a".repeat(256))));
    for bad in [
        "user_",
        "alice",
        "user_a-b",
        "USER_x",
        "user_ab\n",
        "org_123",
    ] {
        assert!(!is_user_subject(bad), "{bad}");
    }
}

#[test]
fn rfc3339_parser() {
    assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_rfc3339("2026-12-09T15:04:05Z"), Some(1_796_828_645));
    assert_eq!(
        parse_rfc3339("2026-12-09T15:04:05.123Z"),
        Some(1_796_828_645)
    );
    assert_eq!(
        parse_rfc3339("2026-12-09T16:04:05+01:00"),
        Some(1_796_828_645)
    );
    assert_eq!(
        parse_rfc3339("2026-12-09T14:04:05-01:00"),
        Some(1_796_828_645)
    );
    assert_eq!(parse_rfc3339("2024-02-29T00:00:00Z"), Some(1_709_164_800));
    for bad in [
        "",
        "2026-12-09",
        "2026-12-09T15:04:05",
        "2026-13-09T15:04:05Z",
        "2025-02-29T00:00:00Z",
        "2026-12-09T24:00:00Z",
        "2026-12-09T15:04:05Zx",
        "2026-12-09T15:04:05.Z",
        "2026-12-09T15:04:05+0100",
        "2026/12/09T15:04:05Z",
        "２026-12-09T15:04:05Z",
    ] {
        assert!(parse_rfc3339(bad).is_none(), "{bad}");
    }
    for t in [0, 1_796_828_645, 951_782_400, 4_102_444_799] {
        assert_eq!(parse_rfc3339(&rfc3339(t)), Some(t));
    }
}

#[test]
fn workspace_targets() {
    let t = parse_target("Acme/gh/Acme-Inc/Handbook").unwrap();
    assert_eq!(t.workspace.as_deref(), Some("acme"));
    assert_eq!(t.repo, "acme-inc/handbook");
    assert_eq!(t.key(), "acme/gh/acme-inc/handbook");
    let legacy = parse_target("acme-inc/handbook").unwrap();
    assert_eq!(legacy.workspace, None);
    assert_eq!(legacy.key(), "acme-inc/handbook");
    for bad in [
        "acme/x/o/r",
        "a/gh/o/r",
        "-acme/gh/o/r",
        "ac_me/gh/o/r",
        "acme/gh/_o/r",
        "acme/gh/o",
        "a/b/c",
    ] {
        assert!(parse_target(bad).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn workspace_url_sends_the_workspace_and_checks_the_answer() {
    let (fake, url) = start(200, grant_body("acme-inc/handbook", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let res = resolve(&r, "acme/gh/acme-inc/handbook", "user_2abc")
        .await
        .unwrap();
    assert_eq!(res.tenant.repo, "acme-inc/handbook");
    assert_eq!(
        fake.inner.lock().unwrap().requests[0].1,
        serde_json::json!({"user_id": "user_2abc", "workspace": "acme", "repo": "acme-inc/handbook", "refresh": false})
    );
    // The legacy form is a separate cache entry: it calls web again, without a workspace.
    resolve(&r, "acme-inc/handbook", "user_2abc").await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        fake.inner.lock().unwrap().requests[1].1,
        serde_json::json!({"user_id": "user_2abc", "repo": "acme-inc/handbook", "refresh": false})
    );
    // web answering for another workspace than the one asked is a fault, never a grant.
    let other = resolve(&r, "globex/gh/acme-inc/handbook", "user_2abc").await;
    assert!(matches!(other, Err(TenantError::Unavailable(_))));
}

// ------------------------------------------------------------------ web responses

#[tokio::test]
async fn ok_200_gives_resolution_with_basic_token() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let res = resolve(&r, "Acme/Brain", "user_2abc").await.unwrap();
    assert_eq!(res.tenant.id, WS);
    assert_eq!(res.tenant.repo, "acme/brain");
    assert_eq!(res.tenant.branch, "main");
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{TOKEN}"))
    );
    assert_eq!(
        res.upstream.authorization.as_deref(),
        Some(expected.as_str())
    );
    let s = fake.inner.lock().unwrap();
    let (auth, body) = &s.requests[0];
    assert_eq!(auth.as_deref(), Some(format!("Bearer {SECRET}").as_str()));
    assert_eq!(
        body,
        &serde_json::json!({"user_id": "user_2abc", "repo": "acme/brain", "refresh": false})
    );
}

#[tokio::test]
async fn managed_grant_keeps_membership_on_the_requested_path_and_token_on_the_upstream() {
    let (fake, url) = start(200, managed_grant()).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    for _ in 0..2 {
        let res = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
        assert_eq!(res.tenant.id, WS);
        assert_eq!(res.tenant.repo, STORAGE_REPO);
        assert_eq!(res.tenant.branch, "main");
        assert_eq!(res.upstream.authorization, Some(basic_token(TOKEN)));
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.inner.lock().unwrap().requests[0].1,
        serde_json::json!({"user_id": "user_1", "repo": MANAGED_PATH, "refresh": false})
    );
    assert_eq!(r.cache_sizes(), (1, 1));
    assert!(r.token_life(WS, STORAGE_REPO).is_some());
    let c = r.caches.lock().unwrap();
    assert_eq!(
        c.memberships[&("user_1".into(), MANAGED_PATH.into())].grant,
        Some((WS.into(), STORAGE_REPO.into(), "main".into()))
    );
    assert_eq!(c.last_upstream[MANAGED_PATH].upstream_repo, STORAGE_REPO);
}

#[tokio::test]
async fn managed_grant_must_echo_the_requested_repo() {
    let mut body = managed_grant();
    body["repo"] = STORAGE_REPO.into();
    let (_, url) = start(200, body).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(
        resolve(&r, MANAGED_PATH, "user_1").await,
        Err(TenantError::Unavailable(why)) if why.contains("differs from requested repository")
    ));
    assert_eq!(r.cache_sizes(), (0, 0));
    assert!(r.caches.lock().unwrap().last_upstream.is_empty());
}

#[tokio::test]
async fn invalid_upstream_repo_is_unavailable_without_caching() {
    let (fake, url) = start(200, managed_grant()).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    for raw in [
        "../bad",
        "gitfacet-repos/.hidden",
        "gitfacet-repos/r.git",
        "gitfacet-repos/-bad",
        "gitfacet-repos/..",
        "bad",
        "Upper/Case",
        "",
        &format!("a/{}", "r".repeat(101)),
        &format!("{}/{}", "a".repeat(39), "r".repeat(101)),
    ] {
        fake.inner.lock().unwrap().body["upstream_repo"] = raw.into();
        assert!(
            matches!(
                resolve(&r, MANAGED_PATH, "user_1").await,
                Err(TenantError::Unavailable(why)) if why == "control plane: invalid upstream_repo"
            ),
            "{raw:?}"
        );
        assert_eq!(r.cache_sizes(), (0, 0));
        let c = r.caches.lock().unwrap();
        assert!(c.last_upstream.is_empty());
        assert!(c.refresh.is_empty());
    }
}

#[tokio::test]
async fn omitted_upstream_repo_preserves_the_requested_github_path() {
    let repo = "acme/.github";
    let (fake, url) = start(200, grant_body(repo, &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    for _ in 0..2 {
        let res = resolve(&r, repo, "user_1").await.unwrap();
        assert_eq!(res.tenant.repo, repo);
    }
    assert!(r.token_life(WS, repo).is_some());
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn signed_headers_match_the_typescript_canonical_request() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();

    let s = fake.inner.lock().unwrap();
    let (timestamp, nonce, signature) = s.signed_headers[0].clone();
    let timestamp = timestamp.expect("timestamp header");
    let nonce = nonce.expect("nonce header");
    let signature = signature.expect("signature header");
    let timestamp_value = timestamp.parse::<i64>().expect("numeric timestamp");
    assert!((unix_now() - timestamp_value).abs() <= SIGNATURE_WINDOW);
    assert!(
        nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "{nonce}"
    );
    let body = br#"{"user_id":"user_1","repo":"acme/brain","refresh":false}"#;
    let canonical = format!(
        "POST\n/api/internal/repo-token\n{timestamp}\n{nonce}\n{}",
        hex::encode(Sha256::digest(body))
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(canonical.as_bytes());
    let expected = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    assert_eq!(signature, expected);
}

#[tokio::test]
async fn ok_200_with_invalid_fields_is_unavailable() {
    let mut cases = vec![];
    let mut b = grant_body("acme/brain", &in_hours(1));
    b["workspace_id"] = "../etc".into();
    cases.push(b);
    cases.push(grant_body("acme/other", &in_hours(1)));
    let mut b = grant_body("acme/brain", &in_hours(1));
    b["branch"] = "-x".into();
    cases.push(b);
    let mut b = grant_body("acme/brain", &in_hours(1));
    b["expires_at"] = "tomorrow".into();
    cases.push(b);
    let mut b = grant_body("acme/brain", &in_hours(1));
    b["token"] = "a b\r\nX: y".into();
    cases.push(b);
    cases.push(serde_json::json!({"ok": true}));
    for body in cases {
        let (_fake, url) = start(200, body.clone()).await;
        let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
        assert!(
            matches!(
                resolve(&r, "acme/brain", "user_1").await,
                Err(TenantError::Unavailable(_))
            ),
            "{body}"
        );
        assert_eq!(r.cache_sizes(), (0, 0));
    }
}

#[tokio::test]
async fn forbidden_403_is_unknown_and_cached_negatively() {
    let (fake, url) = start(403, serde_json::json!({"error": "forbidden"})).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    // Negative entry: even if web changes its mind, refused for the TTL.
    {
        let mut s = fake.inner.lock().unwrap();
        s.status = 200;
        s.body = grant_body("acme/brain", &in_hours(1));
    }
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn bad_request_400_is_unknown_without_negative_entry() {
    let (fake, url) = start(
        400,
        serde_json::json!({"error": "invalid_request", "detail": "x"}),
    )
    .await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn unauthorized_401_is_unavailable() {
    let (_fake, url) = start(401, serde_json::json!({"error": "unauthorized"})).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    match resolve(&r, "acme/brain", "user_1").await {
        Err(TenantError::Unavailable(why)) => {
            assert!(why.contains("401") && !why.contains(SECRET), "{why}")
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
}

#[tokio::test]
async fn unavailable_503_timeout_unreadable_and_network_errors() {
    let (_fake, url) = start(503, serde_json::json!({"error": "unavailable"})).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unavailable(_))
    ));

    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    fake.inner.lock().unwrap().delay = Duration::from_millis(800);
    let mut c = cfg(&url);
    c.timeout = Duration::from_millis(200);
    let r = ControlPlaneResolver::new(c).unwrap();
    let t0 = Instant::now();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unavailable(_))
    ));
    // Only one retry on transport error.
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    assert!(t0.elapsed() < Duration::from_millis(1500));

    let (_fake, url) = start(200, serde_json::json!("not an object")).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unavailable(_))
    ));

    // Closed port: network error.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    drop(l);
    let r = ControlPlaneResolver::new(cfg(&format!("http://127.0.0.1:{port}"))).unwrap();
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unavailable(_))
    ));
    assert!(matches!(r.probe().await, Err(TenantError::Unavailable(_))));
}

#[tokio::test]
async fn non_conforming_repo_or_subject_is_unknown_without_network() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    for path in ["acme", "a/b/c", "_x/y", "a/b/c/d", "acme/gh/x"] {
        assert!(
            matches!(resolve(&r, path, "user_1").await, Err(TenantError::Unknown)),
            "{path}"
        );
    }
    for subject in ["alice", "user_", "user_a-b", ""] {
        assert!(
            matches!(
                resolve(&r, "acme/brain", subject).await,
                Err(TenantError::Unknown)
            ),
            "{subject}"
        );
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn machine_subjects_are_checked_against_identity_type() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(resolve_machine(&r, "acme/brain", "mch_agent1")
        .await
        .is_ok());
    assert!(matches!(
        resolve_machine(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert!(matches!(
        resolve(&r, "acme/brain", "mch_agent1").await,
        Err(TenantError::Unknown)
    ));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

// ------------------------------------------------------------------ caches

#[tokio::test]
async fn second_call_within_ttl_has_no_network() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    resolve(&r, "ACME/brain", "user_1").await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    // Different subject: its own membership is verified.
    resolve(&r, "acme/brain", "user_2").await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn expired_membership_calls_again() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let mut c = cfg(&url);
    c.membership_ttl = Duration::from_millis(300);
    let r = ControlPlaneResolver::new(c).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(400)).await;
    // The token is still cached, but membership must be re-verified.
    {
        let mut s = fake.inner.lock().unwrap();
        s.status = 403;
        s.body = serde_json::json!({"error": "forbidden"});
    }
    assert!(matches!(
        resolve(&r, "acme/brain", "user_1").await,
        Err(TenantError::Unknown)
    ));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn upstream_denied_forces_refresh_on_next_call() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let res = resolve(&r, "acme/brain", "user_1").await.unwrap();
    r.upstream_denied(&res.tenant).await;
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    let s = fake.inner.lock().unwrap();
    let refresh: Vec<bool> = s
        .requests
        .iter()
        .map(|(_, b)| b["refresh"].as_bool().unwrap())
        .collect();
    assert_eq!(refresh, vec![false, true]);
}

#[tokio::test]
async fn managed_denial_refreshes_with_warm_and_expired_membership() {
    let (fake, url) = start(200, managed_grant()).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let mut res = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    for expired in [false, true] {
        assert!(r.token_life(WS, STORAGE_REPO).is_some());
        r.upstream_denied(&res.tenant).await;
        assert!(r.token_life(WS, STORAGE_REPO).is_none());
        if expired {
            let mut c = r.caches.lock().unwrap();
            let key = ("user_1".into(), MANAGED_PATH.into());
            c.memberships.get_mut(&key).unwrap().until = Instant::now();
        }
        res = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
        assert_eq!(res.tenant.repo, STORAGE_REPO);
        assert!(r.caches.lock().unwrap().refresh.is_empty());
        resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    }
    let s = fake.inner.lock().unwrap();
    assert_eq!(s.requests.len(), 3);
    for (i, (_, body)) in s.requests.iter().enumerate() {
        assert_eq!(body["repo"], MANAGED_PATH);
        assert_eq!(body["refresh"], i > 0);
    }
}

#[tokio::test]
async fn managed_refresh_clears_the_previous_upstream_after_a_remap() {
    let (fake, url) = start(200, managed_grant()).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let original = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    r.upstream_denied(&original.tenant).await;

    let replacement = "gitfacet-repos/r-02replacement";
    fake.inner.lock().unwrap().body["upstream_repo"] = replacement.into();
    let res = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    assert_eq!(res.tenant.repo, replacement);
    assert_eq!(fake.inner.lock().unwrap().requests[1].1["refresh"], true);
    assert!(r.token_life(WS, STORAGE_REPO).is_none());
    assert!(r.token_life(WS, replacement).is_some());
    let c = r.caches.lock().unwrap();
    assert_eq!(c.last_upstream[MANAGED_PATH].upstream_repo, replacement);
    assert!(c.refresh.is_empty());
}

#[tokio::test]
async fn purge_repo_matches_workspace_and_repository_without_using_branch() {
    let (fake, url) = start(200, managed_grant()).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    r.remember(
        "user_2",
        "acme/other",
        Some((WS.to_string(), "acme/other".to_string(), "main".to_string())),
    );
    r.remember(
        "user_3",
        MANAGED_PATH,
        Some((
            "1c8d2e3f-4a50-4b6c-8d7e-9f0a1b2c3d4e".to_string(),
            STORAGE_REPO.to_string(),
            "main".to_string(),
        )),
    );
    assert_eq!(r.cache_sizes(), (3, 1));
    r.purge_repo(WS, MANAGED_PATH).await.unwrap();
    assert_eq!(r.cache_sizes(), (2, 0));
    let memberships = r.caches.lock().unwrap().memberships.clone();
    assert!(memberships.values().any(|entry| {
        entry
            .grant
            .as_ref()
            .is_some_and(|(workspace, repo, _)| workspace == WS && repo == "acme/other")
    }));
    assert!(memberships.values().any(|entry| {
        entry
            .grant
            .as_ref()
            .is_some_and(|(workspace, repo, _)| workspace != WS && repo == STORAGE_REPO)
    }));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_calls_share_one_request() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    fake.inner.lock().unwrap().delay = Duration::from_millis(200);
    let r = Arc::new(ControlPlaneResolver::new(cfg(&url)).unwrap());
    let mut tasks = vec![];
    for _ in 0..5 {
        let r = r.clone();
        tasks.push(tokio::spawn(async move {
            resolve(&r, "acme/brain", "user_1")
                .await
                .map(|x| x.tenant.id)
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap().unwrap(), WS);
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn delayed_grant_started_before_purge_never_resurrects() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    fake.inner.lock().unwrap().delay = Duration::from_millis(250);
    let resolver = Arc::new(ControlPlaneResolver::new(cfg(&url)).unwrap());
    let pending = {
        let resolver = resolver.clone();
        tokio::spawn(async move { resolve(&resolver, "acme/brain", "user_1").await })
    };
    while fake.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    resolver.purge_tenant(WS).await.unwrap();
    assert!(matches!(
        pending.await.unwrap(),
        Err(TenantError::Unavailable(_))
    ));
    assert_eq!(resolver.cache_sizes(), (0, 0));
    fake.inner.lock().unwrap().delay = Duration::ZERO;
    assert!(resolve(&resolver, "acme/brain", "user_1").await.is_ok());
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn delayed_denial_started_before_purge_does_not_poison_new_generation() {
    let (fake, url) = start(403, serde_json::json!({"error":"forbidden"})).await;
    fake.inner.lock().unwrap().delay = Duration::from_millis(250);
    let resolver = Arc::new(ControlPlaneResolver::new(cfg(&url)).unwrap());
    let pending = {
        let resolver = resolver.clone();
        tokio::spawn(async move { resolve(&resolver, "acme/brain", "user_1").await })
    };
    while fake.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    resolver.purge_tenant(WS).await.unwrap();
    assert!(matches!(
        pending.await.unwrap(),
        Err(TenantError::Unavailable(_))
    ));
    assert_eq!(resolver.cache_sizes(), (0, 0));
    {
        let mut state = fake.inner.lock().unwrap();
        state.status = 200;
        state.body = grant_body("acme/brain", &in_hours(1));
        state.delay = Duration::ZERO;
    }
    assert!(resolve(&resolver, "acme/brain", "user_1").await.is_ok());
    assert_eq!(resolver.cache_sizes(), (1, 1));
}

#[tokio::test]
async fn waiters_before_and_after_purge_are_isolated_by_generation() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    fake.inner.lock().unwrap().delay = Duration::from_millis(250);
    let resolver = Arc::new(ControlPlaneResolver::new(cfg(&url)).unwrap());
    let mut before = Vec::new();
    for _ in 0..3 {
        let resolver = resolver.clone();
        before.push(tokio::spawn(async move {
            resolve(&resolver, "acme/brain", "user_1").await
        }));
    }
    while fake.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    resolver.purge_tenant(WS).await.unwrap();
    fake.inner.lock().unwrap().delay = Duration::ZERO;
    let after = {
        let resolver = resolver.clone();
        tokio::spawn(async move { resolve(&resolver, "acme/brain", "user_1").await })
    };
    assert!(after.await.unwrap().is_ok());
    for waiter in before {
        assert!(matches!(
            waiter.await.unwrap(),
            Err(TenantError::Unavailable(_))
        ));
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    assert_eq!(resolver.cache_sizes(), (1, 1));
}

#[tokio::test]
async fn token_never_cached_more_than_45_minutes() {
    // Far expiry: capped at 45 min.
    let (_f, url) = start(200, grant_body("acme/brain", &in_hours(10))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    let life = r.token_life(WS, "acme/brain").unwrap();
    assert!(
        life <= Duration::from_secs(2700) && life > Duration::from_secs(2690),
        "{life:?}"
    );

    // Expiry in 20 min: 15 min (minus 5 min margin).
    let (_f, url) = start(200, grant_body("acme/brain", &rfc3339(unix_now() + 1200))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    let life = r.token_life(WS, "acme/brain").unwrap();
    assert!(
        life <= Duration::from_secs(900) && life > Duration::from_secs(890),
        "{life:?}"
    );

    // Expiry in 4 min: access returned, token not cached.
    let (fake, url) = start(200, grant_body("acme/brain", &rfc3339(unix_now() + 240))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    assert!(r.token_life(WS, "acme/brain").is_none());
    resolve(&r, "acme/brain", "user_1").await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn debug_never_shows_the_token_or_secret() {
    let (_f, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let res = resolve(&r, "acme/brain", "user_1").await.unwrap();
    let d = format!("{r:?} {:?} {:?}", res.upstream, r.config());
    assert!(!d.contains(TOKEN) && !d.contains(SECRET), "{d}");
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{TOKEN}"));
    assert!(!d.contains(&encoded), "{d}");
}

#[tokio::test]
async fn probe_follows_health() {
    let (fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    assert!(matches!(r.probe().await, Ok(None)));
    fake.inner.lock().unwrap().health = 503;
    assert!(matches!(r.probe().await, Err(TenantError::Unavailable(_))));
    assert_eq!(r.name(), "saas");
}

#[tokio::test]
async fn purge_tenant_evicts_slug_keyed_managed_and_byo_caches() {
    let (_fake, url) = start(200, grant_body("acme/brain", &in_hours(1))).await;
    let r = ControlPlaneResolver::new(cfg(&url)).unwrap();
    let other_ws = "org_999999999999999999999999";

    {
        let mut c = r.caches.lock().unwrap();
        c.tokens.insert(
            (WS.into(), STORAGE_REPO.into()),
            TokenEntry {
                scope: None,
                generation: 0,
                token: UpstreamToken {
                    authorization: Some(Secret::new("Basic tok1")),
                },
                until: Instant::now() + Duration::from_secs(600),
                at: Instant::now(),
            },
        );
        c.tokens.insert(
            (other_ws.into(), "other-org/other-repo".into()),
            TokenEntry {
                scope: None,
                generation: 0,
                token: UpstreamToken {
                    authorization: Some(Secret::new("Basic tok2")),
                },
                until: Instant::now() + Duration::from_secs(600),
                at: Instant::now(),
            },
        );
        c.memberships.insert(
            ("user_1".into(), "ovrsea/workspace".into()),
            Membership {
                scope: None,
                grant: Some((WS.into(), STORAGE_REPO.into(), "main".into())),
                until: Instant::now() + Duration::from_secs(60),
                at: Instant::now(),
            },
        );
        c.memberships.insert(
            ("user_2".into(), "ovrsea/gh/acme/repo".into()),
            Membership {
                scope: None,
                grant: None,
                until: Instant::now() + Duration::from_secs(60),
                at: Instant::now(),
            },
        );
        c.memberships.insert(
            ("user_3".into(), "other/gh/other-org/other-repo".into()),
            Membership {
                scope: None,
                grant: Some((
                    other_ws.into(),
                    "other-org/other-repo".into(),
                    "main".into(),
                )),
                until: Instant::now() + Duration::from_secs(60),
                at: Instant::now(),
            },
        );
        c.last_upstream.insert(
            "ovrsea/workspace".into(),
            LastUpstream {
                workspace_id: WS.into(),
                upstream_repo: STORAGE_REPO.into(),
            },
        );
        c.last_upstream.insert(
            "ovrsea/gh/acme/repo".into(),
            LastUpstream {
                workspace_id: WS.into(),
                upstream_repo: "acme/repo".into(),
            },
        );
        c.last_upstream.insert(
            "other/gh/other-org/other-repo".into(),
            LastUpstream {
                workspace_id: other_ws.into(),
                upstream_repo: "other-org/other-repo".into(),
            },
        );
        c.refresh.insert(STORAGE_REPO.into());
        c.refresh.insert("ovrsea/gh/acme/repo".into());
        c.refresh.insert("other-org/other-repo".into());
    }
    r.inflight.lock().unwrap().insert(
        ("user_1".into(), "ovrsea/workspace".into(), 0),
        Arc::default(),
    );
    r.inflight.lock().unwrap().insert(
        ("user_3".into(), "other/gh/other-org/other-repo".into(), 0),
        Arc::default(),
    );

    r.purge_tenant(WS).await.unwrap();

    let c = r.caches.lock().unwrap();
    assert!(!c.tokens.contains_key(&(WS.into(), STORAGE_REPO.into())));
    assert!(c
        .tokens
        .contains_key(&(other_ws.into(), "other-org/other-repo".into())));
    assert!(!c
        .memberships
        .contains_key(&("user_1".into(), "ovrsea/workspace".into())));
    assert!(!c
        .memberships
        .contains_key(&("user_2".into(), "ovrsea/gh/acme/repo".into())));
    assert!(c
        .memberships
        .contains_key(&("user_3".into(), "other/gh/other-org/other-repo".into())));
    assert!(!c.last_upstream.contains_key("ovrsea/workspace"));
    assert!(!c.last_upstream.contains_key("ovrsea/gh/acme/repo"));
    assert!(c
        .last_upstream
        .contains_key("other/gh/other-org/other-repo"));
    assert!(!c.refresh.contains(STORAGE_REPO));
    assert!(!c.refresh.contains("ovrsea/gh/acme/repo"));
    assert!(c.refresh.contains("other-org/other-repo"));
    drop(c);

    let inflight = r.inflight.lock().unwrap();
    assert!(!inflight.contains_key(&("user_1".into(), "ovrsea/workspace".into(), 0)));
    assert!(inflight.contains_key(&("user_3".into(), "other/gh/other-org/other-repo".into(), 0)));
}

// Generate ephemeral test credentials once. No production secrets or private fixtures on disk.
struct TestKeys {
    pkcs8: String,
    pkcs1: String,
    public: String,
}

fn keys() -> &'static TestKeys {
    use std::io::Write;
    use std::process::{Command, Stdio};
    static KEYS: std::sync::OnceLock<TestKeys> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let openssl = |args: &[&str], input: &str| {
            let mut child = Command::new("openssl")
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap()
        };
        let pkcs8 = openssl(
            &[
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
            ],
            "",
        );
        let pkcs1 = openssl(&["rsa", "-traditional"], &pkcs8);
        let public = openssl(&["rsa", "-pubout"], &pkcs8);
        assert!(pkcs8.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert!(pkcs1.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
        TestKeys {
            pkcs8,
            pkcs1,
            public,
        }
    })
}

fn local_app(api: &str, storage: bool, strict: bool) -> GitHubAppMinter {
    let escaped = keys().pkcs1.replace('\n', "\\n");
    let encoded = base64::engine::general_purpose::STANDARD.encode(&keys().pkcs8);
    let mut vars = vec![
        ("GITHUB_APP_ID", "123"),
        ("GITHUB_APP_PRIVATE_KEY", escaped.as_str()),
        ("GITHUB_API_URL", api),
        ("REQUIRE_LOCAL_GITHUB_TOKEN", if strict { "1" } else { "0" }),
    ];
    if storage {
        vars.extend([
            ("GITHUB_STORAGE_APP_ID", "456"),
            ("GITHUB_STORAGE_APP_PRIVATE_KEY", encoded.as_str()),
        ]);
    }
    GitHubAppMinter::from_lookup(lookup(&vars))
        .unwrap()
        .unwrap()
}

#[test]
fn github_app_configuration_never_downgrades_bad_keys_or_strict_mode() {
    assert!(
        GitHubAppMinter::from_lookup(lookup(&[("GITHUB_APP_ID", "123")]))
            .unwrap()
            .is_none()
    );
    assert!(GitHubAppMinter::from_lookup(lookup(&[("REQUIRE_LOCAL_GITHUB_TOKEN", "1")])).is_err());
    let bad = "private-key-sentinel";
    for (name, value) in [
        ("GITHUB_API_URL", "http://example.test"),
        ("GITHUB_API_URL", "https://user:pass@github.test"),
        ("GITHUB_API_URL", "https://github.test?query"),
        ("GITHUB_APP_ID", "0"),
        ("GITHUB_APP_PRIVATE_KEY", bad),
        ("GITHUB_STORAGE_APP_ID", "42"),
        ("REQUIRE_LOCAL_GITHUB_TOKEN", "yes"),
    ] {
        let vars = [
            (name, value),
            ("GITHUB_APP_ID", "123"),
            ("GITHUB_APP_PRIVATE_KEY", keys().pkcs8.as_str()),
        ];
        let error = GitHubAppMinter::from_lookup(lookup(&vars)).unwrap_err();
        let printed = format!("{error:?} {error}");
        assert!(
            !printed.contains(bad) && !printed.contains("BEGIN") && !printed.contains("user:pass")
        );
    }
    let app = local_app("https://example.test/api/v3", true, true);
    let debug = format!("{app:?}");
    assert!(
        !debug.contains("PRIVATE KEY") && !debug.contains(keys().pkcs8.lines().nth(1).unwrap())
    );
}

const OPAQUE: &str = "gitfacet-repos/r-0123456789abcdefghjkmnpqrs";

#[derive(Clone)]
struct MockApp {
    metadata: Arc<Mutex<serde_json::Value>>,
    reply: Arc<Mutex<(StatusCode, String)>>,
    access: Arc<AtomicUsize>,
    legacy: Arc<AtomicUsize>,
    mints: Arc<AtomicUsize>,
    started: Arc<tokio::sync::Notify>,
    resume: Arc<tokio::sync::Notify>,
}

impl MockApp {
    async fn start(managed: bool, pause: bool) -> (Self, String) {
        let state = Self {
            metadata: Arc::new(Mutex::new(serde_json::json!({
                "workspace_id": WS, "workspace_slug": "acme", "repo": MANAGED_PATH,
                "upstream_repo": if managed { OPAQUE } else { MANAGED_PATH },
                "default_branch": "main",
                "storage_provider": if managed { "managed_github" } else { "byo_github" },
                "installation_id": 7, "github_repo_id": 42
            }))),
            reply: Arc::new(Mutex::new((
                StatusCode::CREATED,
                serde_json::json!({
                    "token": TOKEN, "expires_at": rfc3339(unix_now() + 1200)
                })
                .to_string(),
            ))),
            access: Arc::default(),
            legacy: Arc::default(),
            mints: Arc::default(),
            started: Arc::default(),
            resume: Arc::default(),
        };
        let app = axum::Router::new()
            .route(ACCESS_PATH, post(|State(s): State<Self>, headers: HeaderMap, bytes: axum::body::Bytes| async move {
                s.access.fetch_add(1, Ordering::SeqCst);
                assert!(headers["authorization"] == format!("Bearer {SECRET}"));
                let ts = headers["x-gitfacet-timestamp"].to_str().unwrap();
                let nonce = headers["x-gitfacet-nonce"].to_str().unwrap();
                assert!(headers["x-gitfacet-signature"] == request_signature(SECRET, "POST", ACCESS_PATH, ts, nonce, &bytes));
                let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(body["repo"], MANAGED_PATH);
                assert!(!body.to_string().contains(TOKEN));
                Json(s.metadata.lock().unwrap().clone())
            }))
            .route(TOKEN_PATH, post(|State(s): State<Self>| async move {
                s.legacy.fetch_add(1, Ordering::SeqCst);
                let mut grant = grant_body(MANAGED_PATH, &in_hours(1));
                grant["upstream_repo"] = s.metadata.lock().unwrap()["upstream_repo"].clone();
                Json(grant)
            }))
            .route("/app/installations/7/access_tokens", post(move |State(s): State<Self>, headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
                let jwt = headers["authorization"].to_str().unwrap().strip_prefix("Bearer ").unwrap();
                let key = DecodingKey::from_rsa_pem(keys().public.as_bytes()).unwrap();
                let claims = decode::<serde_json::Value>(jwt, &key, &Validation::new(Algorithm::RS256)).unwrap().claims;
                assert_eq!(claims["iss"], if managed { "456" } else { "123" });
                let iat = claims["iat"].as_i64().unwrap();
                assert!((unix_now() - iat - 60).abs() <= 5);
                assert_eq!(claims["exp"], iat + 600);
                assert_eq!(body, serde_json::json!({
                    "repository_ids": [42],
                    "permissions": {"contents": "write", "metadata": "read"}
                }));
                let (status, reply) = s.reply.lock().unwrap().clone();
                if s.mints.fetch_add(1, Ordering::SeqCst) == 0 && pause {
                    s.started.notify_one();
                    s.resume.notified().await;
                }
                (status, [("location", TOKEN_PATH)], reply)
            }))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (state, format!("http://{addr}"))
    }

    fn assert_calls(&self, access: usize, legacy: usize, mints: usize) {
        assert_eq!(self.access.load(Ordering::SeqCst), access);
        assert_eq!(self.legacy.load(Ordering::SeqCst), legacy);
        assert_eq!(self.mints.load(Ordering::SeqCst), mints);
    }
}

fn local_resolver(url: &str, storage: bool, strict: bool) -> ControlPlaneResolver {
    let mut config = cfg(url);
    config.signing_required = false; // The new route must always be signed.
    ControlPlaneResolver::with_github_app(config, Some(local_app(url, storage, strict))).unwrap()
}

#[tokio::test]
async fn metadata_only_mints_once_across_authorized_members_and_machines() {
    for managed in [false, true] {
        let (mock, url) = MockApp::start(managed, false).await;
        let r = local_resolver(&url, true, true);
        let (human, machine) = tokio::join!(
            resolve(&r, MANAGED_PATH, "user_1"),
            resolve_machine(&r, MANAGED_PATH, "mch_robot")
        );
        let upstream = if managed { OPAQUE } else { MANAGED_PATH };
        for result in [human, machine, resolve(&r, MANAGED_PATH, "user_1").await] {
            let access = result.unwrap();
            assert_eq!(access.tenant.repo, upstream);
            assert!(access.upstream.authorization == Some(basic_token(TOKEN)));
            let debug = format!("{r:?} {:?}", access.upstream);
            assert!(!debug.contains(TOKEN) && !debug.contains(&basic_token(TOKEN)));
        }
        let life = r.token_life(WS, upstream).unwrap();
        assert!(life > Duration::from_secs(880) && life <= Duration::from_secs(900));
        mock.assert_calls(2, 0, 1);
        let grant = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
        r.upstream_denied(&grant.tenant).await;
        resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
        mock.assert_calls(3, 0, 2);
    }
}

#[tokio::test]
async fn local_mint_interrupted_by_either_purge_is_never_admitted() {
    for tenant in [true, false] {
        let (mock, url) = MockApp::start(false, true).await;
        let r = Arc::new(local_resolver(&url, false, false));
        let pending = {
            let r = r.clone();
            tokio::spawn(async move { resolve(&r, MANAGED_PATH, "user_1").await })
        };
        tokio::time::timeout(Duration::from_secs(5), mock.started.notified())
            .await
            .unwrap();
        if tenant {
            r.purge_tenant(WS).await.unwrap();
        } else {
            r.purge_repo(WS, MANAGED_PATH).await.unwrap();
        }
        mock.resume.notify_one();
        assert!(matches!(
            pending.await.unwrap(),
            Err(TenantError::Unavailable(_))
        ));
        assert_eq!(r.cache_sizes(), (0, 0));
        resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
        mock.assert_calls(2, 0, 2);
    }
}

#[tokio::test]
async fn legacy_only_without_primary_or_for_missing_storage_in_dual_mode() {
    let (mock, url) = MockApp::start(true, false).await;
    let no_key = GitHubAppMinter::from_lookup(lookup(&[("GITHUB_APP_ID", "123")])).unwrap();
    let legacy = ControlPlaneResolver::with_github_app(cfg(&url), no_key).unwrap();
    resolve(&legacy, MANAGED_PATH, "user_1").await.unwrap();
    mock.assert_calls(0, 1, 0);
    let dual = local_resolver(&url, false, false);
    resolve(&dual, MANAGED_PATH, "user_1").await.unwrap();
    mock.assert_calls(1, 2, 0);
    let strict = local_resolver(&url, false, true);
    assert!(matches!(
        resolve(&strict, MANAGED_PATH, "user_1").await,
        Err(TenantError::Unavailable(_))
    ));
    assert_eq!(strict.cache_sizes(), (0, 0));
    mock.assert_calls(2, 2, 0);
}

#[tokio::test]
async fn metadata_rejects_bad_bindings_and_all_credential_fields_before_mint() {
    let (mock, url) = MockApp::start(false, false).await;
    let r = local_resolver(&url, false, false);
    let base = mock.metadata.lock().unwrap().clone();
    let cases = [
        ("workspace_id", "../bad".into()),
        ("workspace_slug", "other".into()),
        ("repo", "acme/other".into()),
        ("upstream_repo", "other/repo".into()),
        ("default_branch", "..".into()),
        ("storage_provider", "unknown".into()),
        ("storage_provider", "managed_github".into()),
        ("installation_id", 0.into()),
        ("github_repo_id", (-1).into()),
        ("github_repo_id", 9_007_199_254_740_992_u64.into()),
        ("token", TOKEN.into()),
        ("github_token", TOKEN.into()),
        ("expires_at", in_hours(1).into()),
    ];
    let count = cases.len();
    for (field, value) in cases {
        let mut metadata = base.clone();
        metadata[field] = value;
        *mock.metadata.lock().unwrap() = metadata;
        assert!(
            matches!(resolve(&r, "acme/gh/acme/workspace", "user_1").await,
            Err(TenantError::Unavailable(why)) if !why.contains(TOKEN)),
            "{field}"
        );
    }
    mock.assert_calls(count, 0, 0);
    assert_eq!(r.cache_sizes(), (0, 0));
}

#[tokio::test]
async fn github_errors_and_expiry_fail_closed_without_leaking_or_downgrading() {
    let (mock, url) = MockApp::start(false, false).await;
    let r = local_resolver(&url, false, false);
    let reply = |token: &str, expiry: &str| {
        serde_json::json!({"token":token, "expires_at":expiry}).to_string()
    };
    let cases = [
        (201, reply("", &in_hours(1))),
        (201, reply("bad token", &in_hours(1))),
        (201, reply(TOKEN, "not a timestamp")),
        (201, reply(TOKEN, &rfc3339(unix_now() + 300))),
        (201, reply(TOKEN, &in_hours(-1))),
        (201, " ".repeat(65536) + &reply(TOKEN, &in_hours(1))),
        (201, TOKEN.into()),
        (307, TOKEN.into()),
        (401, TOKEN.into()),
        (500, TOKEN.into()),
    ];
    let count = cases.len();
    for (code, body) in cases {
        *mock.reply.lock().unwrap() = (StatusCode::from_u16(code).unwrap(), body);
        let response = resolve(&r, MANAGED_PATH, "user_1").await;
        assert!(
            matches!(response, Err(TenantError::Unavailable(why)) if !why.contains(TOKEN) && !why.contains("PRIVATE KEY"))
        );
        assert_eq!(r.cache_sizes(), (0, 0));
    }
    *mock.reply.lock().unwrap() = (StatusCode::FORBIDDEN, TOKEN.into());
    assert!(matches!(
        resolve(&r, MANAGED_PATH, "user_1").await,
        Err(TenantError::Unknown)
    ));
    mock.assert_calls(count + 1, 0, count + 1);
}

#[tokio::test]
async fn old_mint_cannot_block_or_overwrite_a_post_purge_token() {
    let (mock, url) = MockApp::start(false, true).await;
    let r = Arc::new(local_resolver(&url, false, false));
    let pending = {
        let r = r.clone();
        tokio::spawn(async move { resolve(&r, MANAGED_PATH, "user_1").await })
    };
    tokio::time::timeout(Duration::from_secs(5), mock.started.notified())
        .await
        .unwrap();
    r.purge_repo(WS, MANAGED_PATH).await.unwrap();
    mock.reply.lock().unwrap().1 =
        serde_json::json!({"token":"fresh","expires_at":in_hours(1)}).to_string();
    let fresh = tokio::time::timeout(Duration::from_secs(2), resolve(&r, MANAGED_PATH, "user_1"))
        .await
        .unwrap()
        .unwrap();
    assert!(fresh.upstream.authorization == Some(basic_token("fresh")));
    mock.resume.notify_one();
    assert!(matches!(
        pending.await.unwrap(),
        Err(TenantError::Unavailable(_))
    ));
    let cached = resolve(&r, MANAGED_PATH, "user_1").await.unwrap();
    assert!(cached.upstream.authorization == fresh.upstream.authorization);
    let caches = r.caches.lock().unwrap();
    let header = caches.tokens[&(WS.to_string(), MANAGED_PATH.to_string())]
        .token
        .authorization
        .as_ref()
        .unwrap();
    assert_eq!(format!("{header} {header:?}"), "*** ***");
    mock.assert_calls(2, 0, 2);
}
