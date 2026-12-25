//! Control-plane commands against a mock gateway and a mock web app: sign-up and sign-in by emailed
//! code, `gfct workspace`, `invitation` and `admin`, the token exchange, and the guardrails (https,
//! no redirect, private store, no token printed or sent to another origin).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};

const EMAIL: &str = "ada@acme.test";
const NEWCOMER: &str = "new@acme.test";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "gfct-control-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// A token whose signature part is recognizable in any output.
fn jwt(aud: &str, exp: i64, tag: &str) -> String {
    token(
        json!({ "sub": "user_1", "aud": [aud], "exp": exp, "email": EMAIL }),
        tag,
    )
}

/// The identity token `web` issues for Git.
fn git_jwt(web: &str, tag: &str) -> String {
    let iss = format!("{web}/api/auth");
    token(
        json!({ "iss": iss, "sub": "user_1", "aud": "gfct", "exp": now() + 3600, "email": EMAIL }),
        tag,
    )
}

fn token(claims: Value, tag: &str) -> String {
    format!(
        "h.{}.{tag}",
        URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes())
    )
}

#[derive(Clone, Debug)]
struct Request {
    method: String,
    path: String,
    authorization: String,
    body: String,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    fn form(&self, key: &str) -> Option<String> {
        url::form_urlencoded::parse(self.body.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }
}

struct Answer {
    status: u16,
    headers: String,
    body: Value,
}

fn answer(status: u16, body: Value) -> Answer {
    Answer {
        status,
        headers: String::new(),
        body,
    }
}

struct Mock {
    origin: String,
    requests: Arc<Mutex<Vec<Request>>>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

impl Mock {
    fn start(mut reply: impl FnMut(&str, &Request) -> Answer + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (o, log, st) = (origin.clone(), requests.clone(), stop.clone());
        let server = thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                };
                stream.set_nonblocking(false).unwrap();
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                log.lock().unwrap().push(request.clone());
                let a = reply(&o, &request);
                let body = a.body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} X\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    a.status,
                    a.headers,
                    body.len()
                );
            }
        });
        Self {
            origin,
            requests,
            stop,
            server: Some(server),
        }
    }

    /// Requests received since the last call.
    fn take(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    /// The only request received since the last call.
    fn one(&self) -> Request {
        let mut requests = self.take();
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests.remove(0)
    }
}

fn read_request(stream: &mut impl Read) -> Option<Request> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match stream.read(&mut chunk).ok()? {
            0 => return None,
            n => bytes.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    };
    let length: usize = header("content-length").map_or(0, |v| v.parse().unwrap());
    while bytes.len() < head_end + length {
        match stream.read(&mut chunk).ok()? {
            0 => return None,
            n => bytes.extend_from_slice(&chunk[..n]),
        }
    }
    let mut first = head.split_whitespace();
    Some(Request {
        method: first.next()?.into(),
        path: first.next()?.into(),
        authorization: header("authorization").unwrap_or_default(),
        body: String::from_utf8_lossy(&bytes[head_end..]).into_owned(),
    })
}

/// The web app. Refresh tokens work once (`rt-1`, then `rt-2`...). An API route only answers to a
/// token this server made, and to an `onboarding` one like the real app: it can create or join a
/// workspace, and gets an `api` one in exchange.
struct Web {
    /// Lifetime of the API tokens.
    ttl: i64,
    /// Replaces their audience.
    aud: Option<&'static str>,
    /// Whether a refresh also returns an ID token.
    id_token: bool,
}

const WEB: Web = Web {
    ttl: 3600,
    aud: None,
    id_token: true,
};

impl Web {
    fn start(self) -> Mock {
        let mut made = HashMap::new();
        let mut renewals = 1;
        Mock::start(move |origin, r| {
            let resource = format!("{origin}/api/v1");
            let mut api_token = |tag: String, scope: &'static str| {
                let token = jwt(self.aud.unwrap_or(&resource), now() + self.ttl, &tag);
                made.insert(format!("Bearer {token}"), scope);
                token
            };
            match (r.method.as_str(), r.path.as_str()) {
                ("POST", "/api/auth/oauth2/token") => {
                    if r.form("refresh_token") != Some(format!("rt-{renewals}")) {
                        return answer(400, json!({ "error": "invalid_grant" }));
                    }
                    if r.form("resource").is_some_and(|asked| asked != resource) {
                        return answer(400, json!({ "error": "invalid_target" }));
                    }
                    renewals += 1;
                    let mut body = json!({
                        "access_token": api_token(format!("secret-api-{renewals}"), "api"),
                        "refresh_token": format!("rt-{renewals}"),
                    });
                    if self.id_token {
                        body["id_token"] =
                            json!(git_jwt(origin, &format!("secret-git-{renewals}")));
                    }
                    answer(200, body)
                }
                ("POST", "/api/v1/auth/otp/start") => match r.json()["email"].as_str() {
                    Some(EMAIL | NEWCOMER) => {
                        answer(200, json!({ "sent": true, "expires_in": 600 }))
                    }
                    Some("busy@acme.test") => Answer {
                        headers: "Retry-After: 42\r\n".into(),
                        ..answer(429, json!({ "error": "slow_down" }))
                    },
                    _ => answer(
                        403,
                        json!({ "error": "invite_only", "message": "GitFacet is invite-only." }),
                    ),
                },
                ("POST", "/api/v1/auth/otp/verify") => {
                    let body = r.json();
                    if body["code"] != "123456" {
                        return answer(
                            400,
                            json!({ "error": "invalid_code", "message": "The code is wrong or has expired." }),
                        );
                    }
                    let scope = if body["email"] == NEWCOMER {
                        "onboarding"
                    } else {
                        "api"
                    };
                    answer(
                        200,
                        json!({
                            "access_token": api_token("secret-otp".into(), scope),
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "expires_at": "2027-01-01T01:00:00.000Z",
                            "scope": scope,
                            "user": { "id": "user_1", "email": body["email"], "name": "Ada" },
                        }),
                    )
                }
                (_, path) if !path.starts_with("/api/v1/") => {
                    answer(404, json!({ "error": "not_found" }))
                }
                (method, path) => {
                    let path = &path["/api/v1".len()..];
                    let Some(&scope) = made.get(&r.authorization) else {
                        return answer(401, json!({ "error": "unauthorized" }));
                    };
                    if scope == "onboarding" && (method == "PATCH" || path.starts_with("/admin")) {
                        return answer(403, json!({ "error": "insufficient_scope" }));
                    }
                    let mut a = control_plane(method, path);
                    if scope == "onboarding" && !a.body["workspace"].is_null() {
                        let token = jwt(&resource, now() + 3600, "secret-upgraded");
                        made.insert(format!("Bearer {token}"), "api");
                        a.body["auth"] = json!({
                            "access_token": token, "token_type": "Bearer", "expires_in": 3600,
                            "expires_at": "2027-01-01T02:00:00.000Z", "scope": "api",
                        });
                    }
                    a
                }
            }
        })
    }
}

fn web() -> Mock {
    WEB.start()
}

fn control_plane(method: &str, path: &str) -> Answer {
    let workspace = json!({ "id": "org_1", "slug": "acme", "name": "Acme", "role": "org:admin", "owner": true });
    let enrollment = json!({
        "id": "-pabc", "email": NEWCOMER, "note": null, "status": "pending", "expires_at": "2027-01-08T00:00:00.000Z",
    });
    let link = "https://app.acme.test/sign-up?enrollment=-pabc";
    match (method, path) {
        ("GET", "/workspaces") => answer(
            200,
            json!({ "workspaces": [workspace, { "id": "org_2", "slug": "beta", "name": "Be\u{1b}[31mta", "role": "org:member", "owner": false }] }),
        ),
        ("POST", "/workspaces") => answer(201, json!({ "workspace": workspace })),
        ("GET", "/workspaces/handle-available?slug=acme") => {
            answer(200, json!({ "available": true }))
        }
        ("GET", "/workspaces/handle-available?slug=a%26b") => answer(
            200,
            json!({ "available": false, "reason": "invalid_characters" }),
        ),
        ("PATCH", "/workspaces/acme") => answer(200, json!({ "workspace": workspace })),
        ("PATCH", "/workspaces/beta") => answer(403, json!({ "error": "not_admin" })),
        ("GET", "/invitations") => answer(
            200,
            json!({ "invitations": [{
                "id": "-inv1", "organization_id": "org_2", "workspace_slug": "beta", "workspace_name": "Beta",
                "role": "org:member", "expires_at": "2027-01-02T00:00:00.000Z",
            }] }),
        ),
        ("POST", "/invitations/-inv1/accept") => {
            answer(200, json!({ "workspace": workspace, "joined": true }))
        }
        ("POST", "/invitations/-inv1/reject") => answer(200, json!({ "rejected": true })),
        ("GET", "/admin/enrollments") => answer(200, json!({ "enrollments": [enrollment] })),
        ("POST", "/admin/enrollments") => answer(
            201,
            json!({ "enrollment": enrollment, "link": link, "emailed": false }),
        ),
        ("POST", "/admin/enrollments/-pabc/resend") => answer(
            200,
            json!({ "enrollment": enrollment, "link": link, "emailed": true }),
        ),
        ("DELETE", "/admin/enrollments/-pabc") => answer(200, json!({ "revoked": true })),
        ("GET", "/admin/workspaces") => answer(
            200,
            json!({ "workspaces": [{ "id": "org_1", "slug": "acme", "name": "Acme", "members": 3, "owners": [EMAIL] }] }),
        ),
        _ => answer(404, json!({ "error": "not_found" })),
    }
}

/// A gateway whose people sign in on `web`.
fn gateway(web: &Mock) -> Mock {
    let issuer = format!("{}/api/auth", web.origin);
    Mock::start(move |origin, r| match r.path.as_str() {
        "/.well-known/oauth-protected-resource" => answer(
            200,
            json!({ "resource": origin, "authorization_servers": [issuer] }),
        ),
        _ => answer(404, json!({})),
    })
}

fn gfct_env(dir: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
    cmd.args(args)
        .env("GF_CONFIG_DIR", dir)
        .env("GIT_CONFIG_GLOBAL", dir.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GF_API_URL")
        .env_remove("GF_PROFILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().unwrap();
    // A command that fails early closes its input.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    // Whatever the command and its outcome. `git-credential` is the one that hands out a token.
    if !args.contains(&"git-credential") {
        for text in [stdout(&out), stderr(&out)] {
            assert!(
                !text.contains("secret-"),
                "token printed by {args:?}: {text}"
            );
            assert!(!text.contains("rt-"), "token printed by {args:?}: {text}");
        }
    }
    out
}

fn gfct(dir: &Path, args: &[&str]) -> Output {
    gfct_env(dir, args, &[], "")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn ok(out: Output) -> String {
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    stdout(&out)
}

/// Standard error of a command that must fail.
fn refused(out: Output) -> String {
    assert!(!out.status.success(), "{}", stdout(&out));
    assert_eq!(stdout(&out), "");
    stderr(&out)
}

fn hosts(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap()
}

fn write_hosts(dir: &Path, hosts: Value) {
    let path = dir.join("hosts.json");
    std::fs::write(&path, json!({ "hosts": hosts }).to_string()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// A profile signed in to Git with a browser.
fn browser_profile(web: &Mock) -> Value {
    json!({
        "issuer": format!("{}/api/auth", web.origin),
        "client_id": "gfct",
        "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin),
        "email": EMAIL,
        "id_token": git_jwt(&web.origin, "secret-git-1"),
        "refresh_token": "rt-1",
    })
}

fn signed_in(gateway: &str, web: &Mock) -> PathBuf {
    let dir = temp_dir();
    write_hosts(
        &dir,
        json!({ gateway: { "active": "work", "profiles": { "work": browser_profile(web) } } }),
    );
    dir
}

fn git_password(dir: &Path, gateway: &str) -> Option<String> {
    let host = gateway.trim_start_matches("http://");
    let input = format!("protocol=http\nhost={host}\n\n");
    let out = gfct_env(dir, &["auth", "git-credential", "get"], &[], &input);
    stdout(&out)
        .lines()
        .find_map(|l| l.strip_prefix("password=").map(str::to_string))
}

#[test]
fn signup_by_code_stores_a_private_token_that_the_next_commands_use() {
    let web = web();
    let gw = gateway(&web);
    let dir = temp_dir();
    let args = [
        "auth",
        "signup",
        "--url",
        &gw.origin,
        "--email",
        NEWCOMER,
        "--name",
        "Ada",
        "--code-stdin",
        "--yes",
    ];
    let out = ok(gfct_env(&dir, &args, &[], "123456\n"));
    assert!(out.contains(NEWCOMER) && out.contains(&web.origin), "{out}");
    assert!(out.contains("no workspace yet"), "{out}");
    assert!(out.contains("lasts an hour"), "{out}");

    let calls = web.take();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0].path, "/api/v1/auth/otp/start");
    assert_eq!(
        calls[0].json(),
        json!({ "email": NEWCOMER, "mode": "signup", "name": "Ada" })
    );
    assert_eq!(calls[1].path, "/api/v1/auth/otp/verify");
    assert_eq!(
        calls[1].json(),
        json!({ "email": NEWCOMER, "code": "123456", "name": "Ada" })
    );

    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.join("hosts.json")), 0o600);
    let entry = &hosts(&dir)["hosts"][&gw.origin];
    assert_eq!(entry["active"], NEWCOMER);
    let profile = &entry["profiles"][NEWCOMER];
    assert_eq!(profile["api_url"], web.origin);
    assert!(profile["api_token"]
        .as_str()
        .unwrap()
        .ends_with("secret-otp"));
    assert!(profile.get("refresh_token").is_none_or(Value::is_null));

    ok(gfct(&dir, &["workspace", "list"]));
    assert_eq!(
        web.one().authorization,
        format!("Bearer {}", profile["api_token"].as_str().unwrap())
    );

    // Not a Git credential.
    assert_eq!(git_password(&dir, &gw.origin), None);
    let who = ok(gfct(&dir, &["auth", "whoami"]));
    assert!(who.contains("email_code"), "{who}");
    ok(gfct(&dir, &["auth", "logout", "--url", &gw.origin]));
    assert!(!std::fs::read_to_string(dir.join("hosts.json"))
        .unwrap()
        .contains("secret-otp"));
}

#[test]
fn login_by_code_works_with_the_web_address_and_in_json() {
    let web = web();
    let dir = temp_dir();
    // The web app publishes no gateway document: the address typed is the API's, nothing to confirm.
    let args = [
        "auth",
        "login",
        "--otp",
        "--url",
        &web.origin,
        "--email",
        EMAIL,
        "--code-stdin",
        "--profile",
        "ops",
        "--json",
    ];
    let out: Value = serde_json::from_str(&ok(gfct_env(&dir, &args, &[], "123456"))).unwrap();
    assert_eq!(
        out,
        json!({
            "gateway": web.origin, "api_url": web.origin, "profile": "ops", "scope": "api",
            "expires_at": "2027-01-01T01:00:00.000Z",
            "user": { "id": "user_1", "email": EMAIL, "name": "Ada" },
        })
    );
    assert_eq!(
        web.take()[1].json(),
        json!({ "email": EMAIL, "mode": "signin" })
    );
    ok(gfct(&dir, &["workspace", "list", "--profile", "ops"]));
}

#[test]
fn login_by_code_keeps_the_git_credentials_of_the_same_person() {
    let web = web();
    let gw = gateway(&web);
    let dir = signed_in(&gw.origin, &web);
    let args = [
        "auth",
        "login",
        "--otp",
        "--url",
        &gw.origin,
        "--email",
        EMAIL,
        "--code-stdin",
    ];
    ok(gfct_env(&dir, &args, &[], "123456\n"));
    let entry = &hosts(&dir)["hosts"][&gw.origin];
    assert_eq!(entry["active"], "work");
    assert_eq!(entry["profiles"].as_object().unwrap().len(), 1);
    assert_eq!(entry["profiles"]["work"]["refresh_token"], "rt-1");
    assert!(git_password(&dir, &gw.origin)
        .unwrap()
        .ends_with("secret-git-1"));

    // Someone else gets their own profile.
    let args = [
        "auth",
        "login",
        "--otp",
        "--url",
        &gw.origin,
        "--email",
        NEWCOMER,
        "--code-stdin",
    ];
    ok(gfct_env(&dir, &args, &[], "123456\n"));
    let entry = &hosts(&dir)["hosts"][&gw.origin];
    assert_eq!(entry["active"], NEWCOMER);
    assert_eq!(entry["profiles"]["work"]["refresh_token"], "rt-1");
    assert!(entry["profiles"][NEWCOMER]
        .get("refresh_token")
        .is_none_or(Value::is_null));
}

#[test]
fn a_code_that_cannot_be_used_leaves_nothing_behind() {
    let web = web();
    let gw = gateway(&web);
    let dir = temp_dir();
    let base = ["auth", "signup", "--url", &gw.origin];
    let run =
        |extra: &[&str], stdin: &str| gfct_env(&dir, &[&base[..], extra].concat(), &[], stdin);

    let err = refused(run(&["--email", EMAIL, "--yes"], "123456\n"));
    assert!(err.contains("--code-stdin"), "{err}");
    assert!(gw.take().is_empty());
    let err = refused(run(&["--email", EMAIL, "--code-stdin"], "123456\n"));
    assert!(err.contains("--yes"), "{err}");
    assert!(web.take().is_empty());

    let err = refused(run(
        &["--email", "who@acme.test", "--code-stdin", "--yes"],
        "",
    ));
    assert!(err.contains("invite-only"), "{err}");
    let err = refused(run(
        &["--email", "busy@acme.test", "--code-stdin", "--yes"],
        "",
    ));
    assert!(err.contains("42 s"), "{err}");
    let out = run(
        &["--email", EMAIL, "--code-stdin", "--yes", "--json"],
        "000000\n",
    );
    assert!(!out.status.success());
    let body: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(body["error"], "invalid_code");
    assert!(!dir.join("hosts.json").exists() || !hosts(&dir).to_string().contains(&gw.origin));
}

#[test]
fn a_refresh_token_is_exchanged_once_and_its_replacement_is_saved() {
    let web = web();
    let dir = signed_in("http://127.0.0.1:9", &web);
    ok(gfct(&dir, &["workspace", "list"]));
    let calls = web.take();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert_eq!(calls[0].path, "/api/auth/oauth2/token");
    assert_eq!(
        calls[0].form("resource"),
        Some(format!("{}/api/v1", web.origin))
    );
    assert_eq!(calls[0].form("client_id").as_deref(), Some("gfct"));
    let profile = &hosts(&dir)["hosts"]["http://127.0.0.1:9"]["profiles"]["work"];
    assert_eq!(profile["refresh_token"], "rt-2");
    assert!(profile["id_token"]
        .as_str()
        .unwrap()
        .ends_with("secret-git-2"));
    assert_eq!(
        calls[1].authorization,
        format!("Bearer {}", profile["api_token"].as_str().unwrap())
    );

    ok(gfct(&dir, &["workspace", "list"]));
    assert_eq!(web.one().path, "/api/v1/workspaces");
}

#[test]
fn a_token_about_to_expire_is_renewed() {
    let web = Web { ttl: 60, ..WEB }.start();
    let dir = signed_in("http://127.0.0.1:9", &web);
    for _ in 0..2 {
        ok(gfct(&dir, &["workspace", "list"]));
        assert_eq!(web.take().len(), 2);
    }
}

#[test]
fn a_token_for_another_audience_is_not_used_but_the_refresh_token_is_kept() {
    let web = Web {
        aud: Some("https://git.acme.test"),
        ..WEB
    }
    .start();
    let dir = signed_in("http://127.0.0.1:9", &web);
    let err = refused(gfct(&dir, &["workspace", "list"]));
    assert!(err.contains("did not return a token for"), "{err}");
    assert_eq!(web.one().path, "/api/auth/oauth2/token");
    let profile = &hosts(&dir)["hosts"]["http://127.0.0.1:9"]["profiles"]["work"];
    assert_eq!(profile["refresh_token"], "rt-2");
    assert!(profile.get("api_token").is_none_or(Value::is_null));
}

#[test]
fn a_renewal_without_an_identity_token_keeps_the_git_one() {
    let web = Web {
        id_token: false,
        ..WEB
    }
    .start();
    let gw = "http://127.0.0.1:9";
    let dir = signed_in(gw, &web);
    ok(gfct(&dir, &["workspace", "list"]));
    let profile = &hosts(&dir)["hosts"][gw]["profiles"]["work"];
    assert_eq!(profile["refresh_token"], "rt-2");
    assert!(profile["api_token"]
        .as_str()
        .unwrap()
        .ends_with("secret-api-2"));
    assert!(profile["id_token"]
        .as_str()
        .unwrap()
        .ends_with("secret-git-1"));
    assert!(git_password(&dir, gw).unwrap().ends_with("secret-git-1"));
}

#[test]
fn a_first_workspace_upgrades_the_sign_in_without_printing_the_token() {
    for (args, status) in [
        (
            &["workspace", "create", "--name", "Acme", "--slug", "acme"][..],
            "Created",
        ),
        (&["invitation", "accept", "-inv1"][..], "Joined"),
    ] {
        for json in [true, false] {
            let web = web();
            let dir = temp_dir();
            let login = [
                "auth",
                "signup",
                "--url",
                &web.origin,
                "--email",
                NEWCOMER,
                "--code-stdin",
            ];
            ok(gfct_env(&dir, &login, &[], "123456\n"));
            // Git credentials of the same profile must survive.
            let mut stored = hosts(&dir)["hosts"].take();
            stored[&web.origin]["profiles"][NEWCOMER]["id_token"] =
                json!(git_jwt(&web.origin, "secret-git-1"));
            stored[&web.origin]["profiles"][NEWCOMER]["refresh_token"] = json!("rt-1");
            write_hosts(&dir, stored);
            let update = ["workspace", "update", "acme", "--name", "Acme"];
            refused(gfct(&dir, &update));

            // `gfct_env` checks that neither output holds a token.
            let extra: &[&str] = if json { &["--json"] } else { &[] };
            let run = gfct(&dir, &[args, extra].concat());
            assert_eq!(stderr(&run), "");
            let out = ok(run);
            if json {
                let body: Value = serde_json::from_str(&out).unwrap();
                assert_eq!(body["workspace"]["slug"], "acme");
                assert!(body.get("auth").is_none(), "{body}");
            } else {
                assert!(out.starts_with(status), "{out}");
            }

            let path = dir.join("hosts.json");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let profile = &hosts(&dir)["hosts"][&web.origin]["profiles"][NEWCOMER];
            let token = profile["api_token"].as_str().unwrap();
            assert!(token.ends_with("secret-upgraded"));
            assert!(profile["api_token_exp"].as_i64().unwrap() > now() + 3000);
            assert_eq!(profile["refresh_token"], "rt-1");
            assert!(profile["id_token"]
                .as_str()
                .unwrap()
                .ends_with("secret-git-1"));

            web.take();
            ok(gfct(&dir, &update));
            assert_eq!(web.one().authorization, format!("Bearer {token}"));
        }
    }
}

#[test]
fn an_upgrade_for_another_audience_is_dropped_and_the_result_still_shown() {
    let web = Mock::start(|_, _| {
        let token = jwt("https://git.acme.test", now() + 3600, "secret-foreign");
        answer(
            201,
            json!({ "workspace": { "slug": "acme" }, "auth": { "access_token": token } }),
        )
    });
    let dir = temp_dir();
    let resource = format!("{}/api/v1", web.origin);
    let mut profile = browser_profile(&web);
    profile["api_url"] = json!(web.origin);
    profile["api_token"] = json!(jwt(&resource, now() + 900, "secret-otp"));
    profile["api_token_exp"] = json!(now() + 900);
    write_hosts(
        &dir,
        json!({ &web.origin: { "active": "a", "profiles": { "a": profile } } }),
    );
    let args = [
        "workspace",
        "create",
        "--name",
        "Acme",
        "--slug",
        "acme",
        "--json",
    ];
    let out = gfct(&dir, &args);
    assert!(stderr(&out).contains("sign in again"), "{}", stderr(&out));
    let body: Value = serde_json::from_str(&ok(out)).unwrap();
    assert_eq!(body, json!({ "workspace": { "slug": "acme" } }));
    let stored = &hosts(&dir)["hosts"][&web.origin]["profiles"]["a"]["api_token"];
    assert!(stored.as_str().unwrap().ends_with("secret-otp"));
}

#[test]
fn an_expired_code_sign_in_says_how_to_sign_in_again() {
    let web = web();
    let dir = temp_dir();
    let resource = format!("{}/api/v1", web.origin);
    write_hosts(
        &dir,
        json!({ &web.origin: { "active": "a", "profiles": { "a": {
            "issuer": format!("{}/api/auth", web.origin), "client_id": "gfct",
            "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin), "email": EMAIL,
            "api_url": web.origin, "api_token": jwt(&resource, now() - 1, "secret-otp"), "api_token_exp": now() - 1,
        } } } }),
    );
    let err = refused(gfct(&dir, &["workspace", "list"]));
    assert!(err.contains("expired"), "{err}");
    assert!(
        err.contains(&format!(
            "gfct auth login --otp --url {} --email {EMAIL}",
            web.origin
        )),
        "{err}"
    );
    assert!(web.take().is_empty());
}

#[test]
fn workspace_commands() {
    let web = web();
    let dir = signed_in("http://127.0.0.1:9", &web);
    // Terminal sequences in a name are dropped.
    assert_eq!(
        ok(gfct(&dir, &["workspace", "list"])),
        "acme  Acme  owner\nbeta  Be[31mta  member\n"
    );
    web.take();

    let out = ok(gfct(&dir, &["workspace", "check-handle", "acme"]));
    assert_eq!(out, "acme is available.\n");
    let out = ok(gfct(&dir, &["workspace", "check-handle", "a&b"]));
    assert_eq!(out, "a&b is not available (invalid characters).\n");
    web.take();

    let args = ["workspace", "create", "--name", "Acme", "--slug", "acme"];
    assert_eq!(ok(gfct(&dir, &args)), "Created acme  Acme\n");
    let call = web.one();
    assert_eq!(
        (call.method.as_str(), call.path.as_str()),
        ("POST", "/api/v1/workspaces")
    );
    assert_eq!(call.json(), json!({ "name": "Acme", "slug": "acme" }));

    let args = [
        "workspace",
        "update",
        "acme",
        "--new-slug",
        "acme-2",
        "--json",
    ];
    let out: Value = serde_json::from_str(&ok(gfct(&dir, &args))).unwrap();
    assert_eq!(out["workspace"]["id"], "org_1");
    let call = web.one();
    assert_eq!(
        (call.method.as_str(), call.path.as_str()),
        ("PATCH", "/api/v1/workspaces/acme")
    );
    assert_eq!(call.json(), json!({ "slug": "acme-2" }));

    let err = refused(gfct(&dir, &["workspace", "update", "beta", "--name", "B"]));
    assert!(err.contains("admin"), "{err}");
    web.take();
    // A name cannot reach another route.
    refused(gfct(
        &dir,
        &["workspace", "update", "../invitations", "--name", "B"],
    ));
    assert_eq!(web.one().path, "/api/v1/workspaces/..%2Finvitations");
    refused(gfct(&dir, &["workspace", "update", "acme"]));
    assert!(web.take().is_empty());
}

#[test]
fn invitation_commands() {
    let web = web();
    let dir = signed_in("http://127.0.0.1:9", &web);
    assert_eq!(
        ok(gfct(&dir, &["invitation", "list"])),
        "-inv1  beta  Beta  as member  expires 2027-01-02\n"
    );
    let out = ok(gfct(&dir, &["invitation", "accept", "-inv1"]));
    assert_eq!(out, "Joined acme  Acme as owner\n");
    ok(gfct(&dir, &["invitation", "reject", "-inv1"]));

    let out = gfct(&dir, &["invitation", "accept", "nope", "--json"]);
    assert!(!out.status.success());
    let body: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(body["error"], "not_found");
}

#[test]
fn admin_commands() {
    let web = web();
    let dir = signed_in("http://127.0.0.1:9", &web);
    assert_eq!(
        ok(gfct(&dir, &["admin", "enrollment", "list"])),
        format!("-pabc  {NEWCOMER}  pending  expires 2027-01-08  -\n")
    );
    web.take();

    let mut args = vec!["admin", "enrollment", "create", "--email", NEWCOMER];
    ok(gfct(&dir, &args));
    assert_eq!(
        web.one().json(),
        json!({ "email": NEWCOMER, "notify": true })
    );
    args.extend(["--note", "met at the fair", "--no-email"]);
    let out = ok(gfct(&dir, &args));
    assert!(
        out.contains("https://app.acme.test/sign-up?enrollment=-pabc"),
        "{out}"
    );
    assert!(out.contains("No email was sent"), "{out}");
    assert_eq!(
        web.one().json(),
        json!({ "email": NEWCOMER, "note": "met at the fair", "notify": false })
    );

    let out = ok(gfct(&dir, &["admin", "enrollment", "resend", "-pabc"]));
    assert!(!out.contains("No email was sent"), "{out}");
    ok(gfct(&dir, &["admin", "enrollment", "revoke", "-pabc"]));
    let calls = web.take();
    assert_eq!(calls[1].method, "DELETE");

    assert_eq!(
        ok(gfct(&dir, &["admin", "workspace", "list"])),
        format!("acme  Acme  members: 3  owners: {EMAIL}\n")
    );
    let out = ok(gfct(&dir, &["admin", "--json", "workspace", "list"]));
    let body: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(body["workspaces"][0]["members"], 3);
}

#[test]
fn plain_http_is_refused_outside_loopback() {
    let web = web();
    let dir = signed_in("http://127.0.0.1:9", &web);
    let plain = "http://app.example.test";
    for args in [
        vec!["workspace", "list", "--url", plain],
        vec!["workspace", "list", "--api-url", plain],
        vec![
            "auth",
            "signup",
            "--url",
            plain,
            "--email",
            EMAIL,
            "--code-stdin",
        ],
        vec![
            "auth",
            "signup",
            "--url",
            &web.origin,
            "--api-url",
            plain,
            "--email",
            EMAIL,
            "--code-stdin",
        ],
    ] {
        let err = refused(gfct(&dir, &args));
        assert!(err.contains("https required"), "{args:?}: {err}");
    }
    let out = gfct_env(&dir, &["workspace", "list"], &[("GF_API_URL", plain)], "");
    assert!(refused(out).contains("https required"));
    assert!(web.take().is_empty());

    // A gateway cannot send the code there either.
    let gw = Mock::start(move |_, _| {
        answer(
            200,
            json!({ "authorization_servers": [format!("{plain}/api/auth")] }),
        )
    });
    let args = [
        "auth",
        "signup",
        "--url",
        &gw.origin,
        "--email",
        EMAIL,
        "--code-stdin",
        "--yes",
    ];
    refused(gfct_env(&dir, &args, &[], "123456\n"));
}

#[test]
fn redirects_are_refused() {
    let target = web();
    let elsewhere = target.origin.clone();
    let web = Mock::start(move |_, r| Answer {
        headers: format!("Location: {elsewhere}{}\r\n", r.path),
        ..answer(307, json!({}))
    });
    let dir = temp_dir();
    let resource = format!("{}/api/v1", web.origin);
    write_hosts(
        &dir,
        json!({ &web.origin: { "active": "a", "profiles": { "a": {
            "issuer": format!("{}/api/auth", web.origin), "client_id": "gfct",
            "token_endpoint": format!("{}/api/auth/oauth2/token", web.origin),
            "api_url": web.origin, "api_token": jwt(&resource, now() + 900, "secret-otp"), "api_token_exp": now() + 900,
        } } } }),
    );
    let err = refused(gfct(&dir, &["workspace", "list"]));
    assert!(err.contains("redirect"), "{err}");
    let args = [
        "auth",
        "signup",
        "--url",
        &web.origin,
        "--email",
        EMAIL,
        "--code-stdin",
    ];
    let err = refused(gfct_env(&dir, &args, &[], "123456\n"));
    assert!(err.contains("redirect"), "{err}");
    assert!(target.take().is_empty());
}

#[test]
fn a_token_is_never_sent_to_another_origin() {
    let (home, other) = (web(), web());
    let dir = signed_in("http://127.0.0.1:9", &home);
    ok(gfct(&dir, &["workspace", "list"]));
    home.take();
    // The cached token is for `home`; only `home` can say whether it makes one for `other`.
    refused(gfct(
        &dir,
        &["workspace", "list", "--api-url", &other.origin],
    ));
    assert_eq!(home.one().path, "/api/auth/oauth2/token");
    assert!(other.take().is_empty());

    // Signed in by code: nothing to exchange.
    let dir = temp_dir();
    let args = [
        "auth",
        "login",
        "--otp",
        "--url",
        &home.origin,
        "--email",
        EMAIL,
        "--code-stdin",
    ];
    ok(gfct_env(&dir, &args, &[], "123456\n"));
    let env = [("GF_API_URL", other.origin.as_str())];
    refused(gfct_env(&dir, &["workspace", "list"], &env, ""));
    assert!(other.take().is_empty());
}

#[test]
fn the_right_sign_in_is_chosen() {
    let (web_a, web_b) = (web(), web());
    let dir = temp_dir();
    let (gw_a, gw_b) = ("http://127.0.0.1:9", "http://127.0.0.1:10");
    let mut robot = browser_profile(&web_b);
    robot["client_credentials"] = json!(true);
    write_hosts(
        &dir,
        json!({
            gw_a: { "active": "work", "profiles": { "work": browser_profile(&web_a) } },
            gw_b: { "active": "work", "profiles": { "work": browser_profile(&web_b), "robot": robot } },
        }),
    );
    let err = refused(gfct(&dir, &["workspace", "list"]));
    assert!(
        err.contains(gw_a) && err.contains(gw_b) && err.contains("--url"),
        "{err}"
    );
    let err = refused(gfct(
        &dir,
        &["workspace", "list", "--url", "http://127.0.0.1:11"],
    ));
    assert!(err.contains("not signed in"), "{err}");
    assert!(web_a.take().is_empty() && web_b.take().is_empty());

    // By gateway, then by web address.
    ok(gfct(&dir, &["workspace", "list", "--url", gw_a]));
    assert_eq!((web_a.take().len(), web_b.take().len()), (2, 0));
    ok(gfct(&dir, &["workspace", "list", "--url", &web_b.origin]));
    assert_eq!((web_a.take().len(), web_b.take().len()), (0, 2));

    let err = refused(gfct(
        &dir,
        &["workspace", "list", "--url", gw_b, "-p", "robot"],
    ));
    assert!(err.contains("service account"), "{err}");
    let env = [("GF_PROFILE", "nobody")];
    let err = refused(gfct_env(&dir, &["workspace", "list"], &env, ""));
    assert!(err.contains("nobody"), "{err}");
}
