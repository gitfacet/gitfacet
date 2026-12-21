//! `gfct auth login` with client credentials against a mock gateway and token endpoint:
//! detection from flags and environment, where the secret is kept, renewal by the credential
//! helper, `whoami`, and `logout`.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::json;

const CLIENT_ID: &str = "gfc_0123456789abcdef0123456789abcdef";
const SECRET: &str = "gfcs_good-secret";

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "gfct-cc-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn machine_jwt(n: usize, exp: i64) -> String {
    let payload = URL_SAFE_NO_PAD.encode(
        json!({"sub":"mch_1","n":n,"exp":exp})
            .to_string()
            .as_bytes(),
    );
    format!("h.{payload}.s")
}

/// Gateway discovery plus a token endpoint. The first token expires in 60 s (inside the renewal
/// margin), later ones in an hour. Counts successful exchanges.
struct Mock {
    origin: String,
    exchanges: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(s) = self.server.take() {
            let _ = s.join();
        }
    }
}

fn start(advertise_endpoint: bool) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let exchanges = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (o, ex, st) = (origin.clone(), exchanges.clone(), stop.clone());
    let server = thread::spawn(move || {
        let expected = format!("Basic {}", STANDARD.encode(format!("{CLIENT_ID}:{SECRET}")));
        while !st.load(Ordering::Relaxed) {
            let mut stream = match listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("accept: {e}"),
            };
            stream.set_nonblocking(false).unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            let req = String::from_utf8_lossy(&bytes).into_owned();
            let path = req
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let auth = req
                .lines()
                .find_map(|l| {
                    l.strip_prefix("authorization: ")
                        .or_else(|| l.strip_prefix("Authorization: "))
                })
                .unwrap_or_default()
                .trim()
                .to_string();
            let (status, body) = match path.as_str() {
                "/.well-known/oauth-protected-resource" => {
                    let mut d = json!({"resource": o, "authorization_servers": ["https://idp.example.test"]});
                    if advertise_endpoint {
                        d["gitfacet_token_endpoint"] = format!("{o}/api/oauth/token").into();
                    }
                    ("200 OK", d)
                }
                "/api/oauth/token" if auth == expected => {
                    let n = ex.fetch_add(1, Ordering::SeqCst) + 1;
                    let ttl = if n == 1 { 60 } else { 3600 };
                    (
                        "200 OK",
                        json!({"access_token": machine_jwt(n, now() + ttl), "token_type": "Bearer", "expires_in": ttl}),
                    )
                }
                "/api/oauth/token" => ("401 Unauthorized", json!({"error": "invalid_client"})),
                _ => ("404 Not Found", json!({"error": "not_found"})),
            };
            let body = body.to_string();
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    Mock {
        origin,
        exchanges,
        stop,
        server: Some(server),
    }
}

fn gfct(dir: &Path, args: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
    cmd.args(args)
        .env("GF_CONFIG_DIR", dir)
        .env("GIT_CONFIG_GLOBAL", dir.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GITFACET_CLIENT_ID")
        .env_remove("GITFACET_CLIENT_SECRET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            input.write_all(s.as_bytes()).unwrap();
        }
    }
    child.wait_with_output().unwrap()
}

fn login(m: &Mock, dir: &Path, extra: &[&str], env: &[(&str, &str)]) -> Output {
    let mut args = vec!["auth", "login", "--url", &m.origin, "--skip-git-config"];
    args.extend_from_slice(extra);
    gfct(dir, &args, env, None)
}

fn stored_profile(dir: &Path, origin: &str) -> serde_json::Value {
    let st: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap();
    let entry = &st["hosts"][origin];
    let active = entry["active"].as_str().unwrap().to_string();
    entry["profiles"][&active].clone()
}

fn password(m: &Mock, dir: &Path, env: &[(&str, &str)]) -> Option<String> {
    let host = m.origin.trim_start_matches("http://");
    let out = gfct(
        dir,
        &["auth", "git-credential", "get"],
        env,
        Some(&format!("protocol=http\nhost={host}\n\n")),
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("password=").map(str::to_string))
}

const ENV: &[(&str, &str)] = &[
    ("GITFACET_CLIENT_ID", CLIENT_ID),
    ("GITFACET_CLIENT_SECRET", SECRET),
];

#[test]
fn environment_sign_in_never_stores_the_secret_and_renews_from_the_environment() {
    let m = start(true);
    let dir = temp_dir("env");
    let out = login(&m, &dir, &[], ENV);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains(CLIENT_ID) && err.contains("GITFACET_CLIENT_ID"),
        "{err}"
    );
    assert!(!err.contains(SECRET));
    assert!(!std::fs::read_to_string(dir.join("hosts.json"))
        .unwrap()
        .contains(SECRET));
    let p = stored_profile(&dir, &m.origin);
    assert_eq!(p["client_id"], CLIENT_ID);
    assert_eq!(p["client_credentials"], true);
    assert!(p.get("client_secret").is_none());
    assert_eq!(m.exchanges.load(Ordering::SeqCst), 1);

    // The first token expires within the margin: the helper exchanges again with the variable.
    let pw = password(&m, &dir, ENV).expect("a password");
    assert_eq!(m.exchanges.load(Ordering::SeqCst), 2);
    assert_eq!(
        pw,
        stored_profile(&dir, &m.origin)["id_token"]
            .as_str()
            .unwrap()
    );
    // Fresh now: no exchange.
    assert_eq!(password(&m, &dir, ENV).as_deref(), Some(pw.as_str()));
    assert_eq!(m.exchanges.load(Ordering::SeqCst), 2);

    let who = gfct(&dir, &["auth", "whoami", "--json"], &[], None);
    let who: serde_json::Value = serde_json::from_slice(&who.stdout).unwrap();
    assert_eq!(who["hosts"][0]["mode"], "client_credentials");
    assert_eq!(who["hosts"][0]["client_id"], CLIENT_ID);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn environment_secret_is_needed_to_renew_when_none_was_stored() {
    let m = start(true);
    let dir = temp_dir("env-gone");
    assert!(login(&m, &dir, &[], ENV).status.success());
    // Token about to expire, no variable, nothing stored: no password, a clear message.
    let host = m.origin.trim_start_matches("http://");
    let out = gfct(
        &dir,
        &["auth", "git-credential", "get"],
        &[],
        Some(&format!("protocol=http\nhost={host}\n\n")),
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains("password="));
    assert!(String::from_utf8_lossy(&out.stderr).contains("GITFACET_CLIENT_SECRET"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn flag_secret_is_stored_with_a_warning_and_logout_removes_it() {
    let m = start(true);
    let dir = temp_dir("flag");
    let out = login(
        &m,
        &dir,
        &["--client-id", CLIENT_ID, "--client-secret", SECRET],
        &[],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("warning") && err.contains("shell history"),
        "{err}"
    );
    assert!(err.contains("--client-id"), "{err}");
    let p = stored_profile(&dir, &m.origin);
    assert_eq!(p["client_secret"], SECRET);
    // Renewal works without the variables.
    assert!(password(&m, &dir, &[]).is_some());
    assert_eq!(m.exchanges.load(Ordering::SeqCst), 2);
    let out = gfct(
        &dir,
        &["auth", "logout", "--url", &m.origin, "--skip-git-config"],
        &[],
        None,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let left = std::fs::read_to_string(dir.join("hosts.json")).unwrap_or_default();
    assert!(!left.contains(SECRET), "{left}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn half_given_credentials_wrong_secret_or_no_endpoint_fail_without_storing() {
    let m = start(true);
    let dir = temp_dir("fail");
    let out = login(&m, &dir, &[], &[("GITFACET_CLIENT_ID", CLIENT_ID)]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("GITFACET_CLIENT_SECRET"));
    let out = login(
        &m,
        &dir,
        &[],
        &[
            ("GITFACET_CLIENT_ID", CLIENT_ID),
            ("GITFACET_CLIENT_SECRET", "gfcs_wrong"),
        ],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("refused"));
    assert!(!dir.join("hosts.json").exists());

    let bare = start(false);
    let out = login(&bare, &dir, &[], ENV);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("gitfacet_token_endpoint"));
    assert!(!dir.join("hosts.json").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn login_and_logout_manage_domain_scoped_git_config_end_to_end() {
    let m = start(true);
    let dir = temp_dir("git-config");
    let global_git = dir.join("gitconfig");

    let out = gfct(&dir, &["auth", "login", "--url", &m.origin], ENV, None);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains(&format!("✓ git uses gfct for {} credentials", m.origin)),
        "{err}"
    );
    assert!(
        err.contains(&format!(
            "✓ git enables pull.rebase and rebase.autoStash for {} repositories",
            m.origin
        )),
        "{err}"
    );

    let include_key = format!("includeIf.hasconfig:remote.*.url:{}/**.path", m.origin);
    let get_include = Command::new("git")
        .args(["config", "--global", "--get-all", &include_key])
        .env("GIT_CONFIG_GLOBAL", &global_git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(get_include.status.success());
    let managed_path = PathBuf::from(String::from_utf8(get_include.stdout).unwrap().trim());
    assert!(managed_path.starts_with(dir.join("git")));
    assert!(managed_path.is_file());

    let matching_repo = dir.join("repo-gateway");
    std::fs::create_dir_all(&matching_repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&matching_repo)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "remote",
            "add",
            "origin",
            &format!("{}/acme/brain.git", m.origin),
        ])
        .current_dir(&matching_repo)
        .status()
        .unwrap()
        .success());

    let other_repo = dir.join("repo-github");
    std::fs::create_dir_all(&other_repo).unwrap();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(&other_repo)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args([
            "remote",
            "add",
            "origin",
            "https://github.com/acme/brain.git",
        ])
        .current_dir(&other_repo)
        .status()
        .unwrap()
        .success());

    let get = |repo: &Path, key: &str| {
        let out = Command::new("git")
            .args(["config", "--get", key])
            .current_dir(repo)
            .env("GIT_CONFIG_GLOBAL", &global_git)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    };
    assert_eq!(get(&matching_repo, "pull.rebase").as_deref(), Some("true"));
    assert_eq!(
        get(&matching_repo, "rebase.autoStash").as_deref(),
        Some("true")
    );
    assert_eq!(
        get(&matching_repo, "alias.sync").as_deref(),
        Some("!gfct sync")
    );
    let mut paths = vec![std::path::Path::new(env!("CARGO_BIN_EXE_gfct"))
        .parent()
        .unwrap()
        .to_path_buf()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let alias = Command::new("git")
        .args(["sync", "--all", "--help"])
        .current_dir(&matching_repo)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("GIT_CONFIG_GLOBAL", &global_git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        alias.status.success(),
        "{}",
        String::from_utf8_lossy(&alias.stderr)
    );
    assert!(String::from_utf8_lossy(&alias.stdout).contains("gfct sync"));
    assert_eq!(get(&other_repo, "alias.sync"), None);
    assert_eq!(get(&other_repo, "pull.rebase"), None);
    assert_eq!(get(&other_repo, "rebase.autoStash"), None);

    let out = gfct(&dir, &["auth", "logout", "--url", &m.origin], &[], None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!managed_path.exists());
    assert_eq!(get(&matching_repo, "alias.sync"), None);
    assert_eq!(get(&matching_repo, "pull.rebase"), None);
    assert_eq!(get(&matching_repo, "rebase.autoStash"), None);

    let get_include_after = Command::new("git")
        .args(["config", "--global", "--get-all", &include_key])
        .env("GIT_CONFIG_GLOBAL", &global_git)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!get_include_after.status.success());

    let _ = std::fs::remove_dir_all(dir);
}
