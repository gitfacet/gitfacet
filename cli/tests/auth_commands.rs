use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::json;

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "gfct-auth-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn jwt(issuer: &str, client_id: &str, exp: i64) -> String {
    let payload = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&json!({
            "iss": issuer,
            "aud": client_id,
            "email": "alice@example.test",
            "exp": exp
        }))
        .unwrap(),
    );
    format!("h.{payload}.s")
}

fn run(args: &[&str], config: &Path, global_git_config: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(args)
        .env("GF_CONFIG_DIR", config)
        .env("GIT_CONFIG_GLOBAL", global_git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

#[test]
fn whoami_json_is_complete_and_secret_free() {
    let dir = temp_dir("whoami");
    let git_config = dir.join("gitconfig");
    let id = "raw-id-token";
    let refresh = "raw-refresh-token";
    let secret = "raw-client-secret";
    let store = json!({"hosts": {
        "https://git.example.test": {
            "active": "alice@example.test",
            "profiles": {
                "alice@example.test": {
                    "issuer": "https://idp.example.test",
                    "client_id": "gfct",
                    "client_secret": secret,
                    "token_endpoint": "https://idp.example.test/token",
                    "id_token": id,
                    "refresh_token": refresh,
                    "email": "alice@example.test"
                }
            }
        }
    }});
    std::fs::write(dir.join("hosts.json"), serde_json::to_vec(&store).unwrap()).unwrap();
    let out = run(&["auth", "whoami", "--json"], &dir, &git_config);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["hosts"][0]["gateway"], "https://git.example.test");
    assert_eq!(value["hosts"][0]["email"], "alice@example.test");
    assert_eq!(value["hosts"][0]["refresh_token"], "yes");
    assert!(!text.contains(id));
    assert!(!text.contains(refresh));
    assert!(!text.contains(secret));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn logout_url_is_idempotent_and_removes_git_helper() {
    let dir = temp_dir("logout");
    let git_config = dir.join("gitconfig");
    let store = json!({"hosts": {
        "https://git.example.test": {
            "active": "default",
            "profiles": {
                "default": {
                    "issuer": "https://idp.example.test",
                    "client_id": "gfct",
                    "token_endpoint": "https://idp.example.test/token",
                    "id_token": null
                }
            }
        }
    }});
    std::fs::write(dir.join("hosts.json"), serde_json::to_vec(&store).unwrap()).unwrap();
    let key = "credential.https://git.example.test.helper";
    let status = Command::new("git")
        .args(["config", "--global", "--add", key, "test-helper"])
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let out = run(
        &["auth", "logout", "--url", "https://git.example.test"],
        &dir,
        &git_config,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("✓ Logged out of https://git.example.test (profile default)"));
    let out = run(
        &["auth", "logout", "--url", "https://git.example.test"],
        &dir,
        &git_config,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("not logged in to https://git.example.test; nothing to log out"));
    let check = Command::new("git")
        .args(["config", "--global", "--get-all", key])
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!check.status.success());
    let remaining: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap();
    assert!(remaining["hosts"].as_object().unwrap().is_empty());

    let all_store = json!({"hosts": {
        "https://one.example.test": {
            "active": "default",
            "profiles": {
                "default": {"issuer":"https://idp.example.test","client_id":"gfct","token_endpoint":"https://idp.example.test/token","id_token":null}
            }
        },
        "https://two.example.test": {
            "active": "default",
            "profiles": {
                "default": {"issuer":"https://idp.example.test","client_id":"gfct","token_endpoint":"https://idp.example.test/token","id_token":null}
            }
        }
    }});
    std::fs::write(
        dir.join("hosts.json"),
        serde_json::to_vec(&all_store).unwrap(),
    )
    .unwrap();
    let out = run(
        &["auth", "logout", "--all", "--skip-git-config"],
        &dir,
        &git_config,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("✓ Logged out of https://one.example.test (profile default)"));
    assert!(said.contains("✓ Logged out of https://two.example.test (profile default)"));
    let out = run(
        &["auth", "logout", "--all", "--skip-git-config"],
        &dir,
        &git_config,
    );
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("not logged in to any gateway; nothing to log out"));
    let all_remaining: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap();
    assert!(all_remaining["hosts"].as_object().unwrap().is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.join("hosts.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).unwrap();
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn response(status: &str, body: serde_json::Value) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn device_flow_handles_pending_slow_down_then_success() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let issuer = format!("http://{address}");
    let token = jwt(&issuer, "gfct-device", chrono_like_now() + 3600);
    let server_issuer = issuer.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_stop = stop.clone();
    let server = thread::spawn(move || {
        let mut polls = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut served = 0;
        while !server_stop.load(std::sync::atomic::Ordering::Relaxed)
            && served < 6
            && std::time::Instant::now() < deadline
        {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                Err(e) => panic!("accept failed: {e}"),
            };
            served += 1;
            let request = read_request(&mut stream);
            let path = request.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = match path {
                "/.well-known/oauth-protected-resource" => (
                    "200 OK",
                    json!({"authorization_servers":[server_issuer.clone()],"gitfacet_cli_client_id":"gfct-device"}),
                ),
                "/.well-known/openid-configuration" => (
                    "200 OK",
                    json!({"issuer":server_issuer.clone(),"authorization_endpoint":format!("{server_issuer}/authorize"),"token_endpoint":format!("{server_issuer}/token"),"device_authorization_endpoint":format!("{server_issuer}/device")}),
                ),
                "/device" => (
                    "200 OK",
                    json!({"device_code":"device-secret","user_code":"ABCD-EFGH","verification_uri":format!("{server_issuer}/verify"),"verification_uri_complete":format!("{server_issuer}/verify?code=ABCD-EFGH"),"expires_in":30,"interval":1}),
                ),
                "/token" => {
                    polls += 1;
                    match polls {
                        1 => ("400 Bad Request", json!({"error":"authorization_pending"})),
                        2 => ("400 Bad Request", json!({"error":"slow_down"})),
                        _ => (
                            "200 OK",
                            json!({"id_token":token,"refresh_token":"refresh-secret"}),
                        ),
                    }
                }
                _ => ("404 Not Found", json!({"error":"not_found"})),
            };
            stream.write_all(response(status, body).as_bytes()).unwrap();
        }
    });
    let dir = temp_dir("device");
    let git_config = dir.join("gitconfig");
    let out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args([
            "auth",
            "login",
            "--url",
            &issuer,
            "--device",
            "--yes",
            "--no-browser",
            "--skip-git-config",
        ])
        .env("GF_CONFIG_DIR", &dir)
        .env("GIT_CONFIG_GLOBAL", &git_config)
        .env("GFCT_DEVICE_POLL_INTERVAL_MS", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap();
    let entry = &stored["hosts"][&issuer];
    assert_eq!(entry["active"], "alice@example.test");
    assert!(entry.get("email").is_none());
    assert_eq!(
        entry["profiles"]["alice@example.test"]["email"],
        "alice@example.test"
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("device-secret"));
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

fn chrono_like_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
