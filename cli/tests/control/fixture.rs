//! A mock HTTP server on loopback, a private configuration directory and the real `gfct` binary, for
//! the control-plane commands.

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

pub const EMAIL: &str = "ada@acme.test";

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn temp_dir() -> PathBuf {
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
pub fn jwt(aud: &str, exp: i64, tag: &str) -> String {
    token(
        json!({ "sub": "user_1", "aud": [aud], "exp": exp, "email": EMAIL }),
        tag,
    )
}

pub fn token(claims: Value, tag: &str) -> String {
    format!(
        "h.{}.{tag}",
        URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes())
    )
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub authorization: String,
    pub body: String,
}

impl Request {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }

    pub fn form(&self, key: &str) -> Option<String> {
        url::form_urlencoded::parse(self.body.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }
}

pub struct Answer {
    pub status: u16,
    pub headers: String,
    /// A string is sent as it is, as a CSV file.
    pub body: Value,
}

pub fn answer(status: u16, body: Value) -> Answer {
    Answer {
        status,
        headers: String::new(),
        body,
    }
}

pub struct Mock {
    pub origin: String,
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
    pub fn start(mut reply: impl FnMut(&str, &Request) -> Answer + Send + 'static) -> Self {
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
                let (kind, body) = match a.body {
                    Value::String(csv) => ("text/csv; charset=utf-8", csv),
                    json => ("application/json", json.to_string()),
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} X\r\nContent-Type: {kind}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    pub fn take(&self) -> Vec<Request> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    /// The only request received since the last call.
    pub fn one(&self) -> Request {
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

pub fn gfct_env(dir: &Path, args: &[&str], env: &[(&str, &str)], stdin: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
    cmd.args(args)
        .env("GF_CONFIG_DIR", dir)
        .env("GIT_CONFIG_GLOBAL", dir.join("gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GF_API_URL")
        .env_remove("GF_PROFILE")
        .env_remove("GF_WORKSPACE")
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

pub fn gfct(dir: &Path, args: &[&str]) -> Output {
    gfct_env(dir, args, &[], "")
}

pub fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

pub fn ok(out: Output) -> String {
    assert!(out.status.success(), "{}{}", stdout(&out), stderr(&out));
    stdout(&out)
}

/// Standard error of a command that must fail.
pub fn refused(out: Output) -> String {
    assert!(!out.status.success(), "{}", stdout(&out));
    assert_eq!(stdout(&out), "");
    stderr(&out)
}

pub fn hosts(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("hosts.json")).unwrap()).unwrap()
}

pub fn write_hosts(dir: &Path, hosts: Value) {
    let path = dir.join("hosts.json");
    std::fs::write(&path, json!({ "hosts": hosts }).to_string()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
