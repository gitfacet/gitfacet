//! Exercise the installed command with real Smart HTTP Git fetches. Only the
//! gateway's replay decision and identity provider are simulated.
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    Arc, Mutex,
};
use std::thread;
use std::time::Duration;

pub fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn commit(root: &Path, path: &str, data: &str) -> String {
    fs::write(root.join(path), data).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", data]);
    git(root, &["rev-parse", "HEAD"])
}

#[derive(Default)]
pub struct Gateway {
    pub checks: Mutex<Vec<Value>>,
    pub status: AtomicUsize,
    pub deny: AtomicBool,
    pub race: AtomicBool,
    pub pause: AtomicBool,
    stop: AtomicBool,
    pub fetches: AtomicUsize,
    pub redirects: AtomicUsize,
    pub fetch_status: AtomicUsize,
}

fn token(origin: &str, exp: u64) -> String {
    format!(
        "h.{}.s",
        URL_SAFE_NO_PAD
            .encode(json!({"exp":exp,"email":"user@test","iss":origin,"aud":"test"}).to_string())
    )
}

fn credentials(root: &Path, origin: &str, exp: u64) {
    let config = json!({"hosts":{origin:{"active":"user","profiles":{"user":{
        "issuer":origin,"client_id":"test","token_endpoint":format!("{origin}/token"),
        "email":"user@test","id_token":token(origin, exp),"refresh_token":"initial"
    }}}}});
    let path = root.join("hosts.json");
    fs::write(&path, config.to_string()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

impl Gateway {
    fn serve(&self, root: &Path, origin: &str, mut stream: TcpStream) {
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap();
        let target = parts.next().unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut headers = std::collections::HashMap::new();
        loop {
            let mut field = String::new();
            reader.read_line(&mut field).unwrap();
            if field.trim().is_empty() {
                break;
            }
            let (k, v) = field.split_once(':').unwrap();
            headers.insert(k.to_lowercase(), v.trim().to_owned());
        }
        let len = headers
            .get("content-length")
            .map(|v| v.parse().unwrap())
            .unwrap_or(0);
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        if path == "/token" {
            assert_eq!(method, "POST");
            assert!(String::from_utf8(body)
                .unwrap()
                .contains("refresh_token=initial"));
            let text =
                json!({"id_token":token(origin,4102444800),"refresh_token":"rotated"}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",text.len()).unwrap();
            return;
        }
        if path == "/upstream.git/gitfacet/replay-check" {
            assert_eq!(method, "POST");
            assert_eq!(
                headers["authorization"],
                format!(
                    "Basic {}",
                    STANDARD.encode(format!("user@test:{}", token(origin, 4102444800)))
                )
            );
            let input: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(input["version"], 1);
            let freshness_only = input["paths"].as_array().unwrap().is_empty();
            let count = {
                let mut requests = self.checks.lock().unwrap();
                requests.push(input);
                requests.len()
            };
            if count == 2 {
                if self.race.load(SeqCst) {
                    git(
                        &root.join("client"),
                        &["update-ref", "refs/remotes/origin/main", "HEAD"],
                    );
                }
                while self.pause.load(SeqCst) && !self.stop.load(SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            let status = self.status.load(SeqCst).max(200);
            let text = if status == 200 {
                json!({"eligible":freshness_only || !self.deny.load(SeqCst)}).to_string()
            } else {
                "sensitive diagnostic".into()
            };
            let _=write!(stream,"HTTP/1.1 {status} Response\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",text.len());
            return;
        }
        assert!(!target.contains("receive-pack"), "sync attempted a push");
        if method == "GET" {
            if path == "/redirect.git/info/refs" {
                self.redirects.fetch_add(1, SeqCst);
                write!(stream, "HTTP/1.1 302 Found\r\nLocation: {origin}/upstream.git/info/refs?{query}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
                return;
            }
            if !headers.contains_key("authorization") {
                stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"gitfacet\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                return;
            }
            assert_eq!(
                headers["authorization"],
                format!(
                    "Basic {}",
                    STANDARD.encode(format!("user@test:{}", token(origin, 4102444800)))
                )
            );
            self.fetches.fetch_add(1, SeqCst);
            let status = self.fetch_status.load(SeqCst);
            if status != 0 {
                write!(
                    stream,
                    "HTTP/1.1 {status} Response\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                )
                .unwrap();
                return;
            }
        }
        let mut cmd = Command::new("git");
        cmd.arg("http-backend")
            .env("GIT_PROJECT_ROOT", root)
            .env("GIT_HTTP_EXPORT_ALL", "1")
            .env("REQUEST_METHOD", method)
            .env("PATH_INFO", path)
            .env("QUERY_STRING", query)
            .env("CONTENT_LENGTH", len.to_string())
            .env(
                "CONTENT_TYPE",
                headers
                    .get("content-type")
                    .map(String::as_str)
                    .unwrap_or(""),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        child.stdin.take().unwrap().write_all(&body).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n")
            .unwrap();
        stream.write_all(&output.stdout).unwrap();
    }
}

pub struct Fixture {
    pub root: PathBuf,
    pub seed: PathBuf,
    pub client: PathBuf,
    pub old: String,
    pub gateway: Arc<Gateway>,
    server: Option<thread::JoinHandle<()>>,
    addr: std::net::SocketAddr,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop_gateway();
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "gfct-recovery-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, SeqCst)
        ));
        fs::create_dir(&root).unwrap();
        let seed = root.join("seed");
        let client = root.join("client");
        git(&root, &["init", "-b", "main", "seed"]);
        let identity = |dir: &Path| {
            git(dir, &["config", "user.name", "Test Author"]);
            git(dir, &["config", "user.email", "user@test"]);
        };
        identity(&seed);
        fs::write(seed.join("second"), "another\n").unwrap();
        let old = commit(&seed, "file", "base");
        git(&root, &["clone", "--bare", "seed", "upstream.git"]);
        git(&root, &["clone", "--no-local", "upstream.git", "client"]);
        identity(&client);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let origin = format!("http://{addr}");
        credentials(&root, &origin, 1);
        git(
            &client,
            &[
                "config",
                "credential.helper",
                &format!("!'{}' auth git-credential", env!("CARGO_BIN_EXE_gfct")),
            ],
        );
        git(
            &client,
            &[
                "remote",
                "set-url",
                "origin",
                &format!("{origin}/upstream.git"),
            ],
        );
        let gateway = Arc::new(Gateway::default());
        let server = {
            let root = root.clone();
            let gateway = gateway.clone();
            thread::spawn(move || {
                for conn in listener.incoming() {
                    if gateway.stop.load(SeqCst) {
                        break;
                    }
                    gateway.serve(&root, &origin, conn.unwrap());
                }
            })
        };
        Self {
            root,
            seed,
            client,
            old,
            gateway,
            server: Some(server),
            addr,
        }
    }
    pub fn stop_gateway(&mut self) {
        if let Some(server) = self.server.take() {
            self.gateway.stop.store(true, SeqCst);
            let _ = TcpStream::connect(self.addr);
            let result = server.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }

    pub fn publish(&self) -> String {
        git(
            &self.seed,
            &["push", "--force", "../upstream.git", "HEAD:main"],
        );
        git(&self.seed, &["rev-parse", "HEAD"])
    }
    pub fn rewrite(&self) -> String {
        git(&self.seed, &["checkout", "--orphan", "replacement"]);
        commit(&self.seed, "remote", "replacement root");
        self.publish()
    }
    pub fn local(&self) -> String {
        commit(&self.client, "file", "local edit")
    }
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
        cmd.current_dir(&self.client)
            .env("GF_CONFIG_DIR", &self.root)
            .env("GF_PROFILE", "user")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("NO_PROXY", "127.0.0.1")
            .args(["sync", "--json"]);
        cmd
    }
    pub fn run(&self, purge: bool, exit: i32, status: &str) -> Value {
        let mut cmd = self.command();
        if purge {
            cmd.arg("--purge-local");
        }
        cmd.arg("--current");
        let output = cmd.output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(text.lines().count(), 1);
        assert_eq!(output.status.code(), Some(exit), "{text}");
        let result: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result.as_object().unwrap().len(), 10);
        assert_eq!(result["version"], 1);
        assert_eq!(result["status"], status, "{text}");
        assert_eq!(result["exit"], exit);
        assert_eq!(
            result["action"],
            [
                "none",
                "inspect_local",
                "check_setup",
                "save_work",
                "review_local",
                "verify_base",
                "check_access",
                "retry_later",
                "inspect_local",
                "inspect_retention"
            ][exit as usize]
        );
        assert!(
            !text.contains("local edit")
                && !text.contains("sensitive diagnostic")
                && !text.contains("user@test")
        );
        result
    }
    pub fn assert_clean(&self, head: &str) {
        assert_eq!(git(&self.client, &["rev-parse", "HEAD"]), head);
        assert!(git(&self.client, &["status", "--porcelain"]).is_empty());
        assert_eq!(
            git(&self.client, &["worktree", "list", "--porcelain"])
                .matches("worktree ")
                .count(),
            1
        );
        assert!(git(&self.client, &["for-each-ref", "refs/gitfacet/sync"]).is_empty());
        assert!(!self.client.join(".git/gfct-sync/journal.json").exists());
    }
}
