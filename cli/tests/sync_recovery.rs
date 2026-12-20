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
use std::time::{Duration, Instant};

fn git(root: &Path, args: &[&str]) -> String {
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

fn commit(root: &Path, path: &str, data: &str) -> String {
    fs::write(root.join(path), data).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", data]);
    git(root, &["rev-parse", "HEAD"])
}

#[derive(Default)]
struct Gateway {
    checks: Mutex<Vec<Value>>,
    status: AtomicUsize,
    deny: AtomicBool,
    race: AtomicBool,
    pause: AtomicBool,
    stop: AtomicBool,
    fetches: AtomicUsize,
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
                json!({"eligible":!self.deny.load(SeqCst)}).to_string()
            } else {
                "sensitive diagnostic".into()
            };
            let _=write!(stream,"HTTP/1.1 {status} Response\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",text.len());
            return;
        }
        assert!(!target.contains("receive-pack"), "sync attempted a push");
        if method == "GET" {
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

struct Fixture {
    root: PathBuf,
    seed: PathBuf,
    client: PathBuf,
    old: String,
    gateway: Arc<Gateway>,
    server: Option<thread::JoinHandle<()>>,
    addr: std::net::SocketAddr,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.gateway.stop.store(true, SeqCst);
        let _ = TcpStream::connect(self.addr);
        let result = self.server.take().unwrap().join();
        let _ = fs::remove_dir_all(&self.root);
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

impl Fixture {
    fn new() -> Self {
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
    fn publish(&self) -> String {
        git(
            &self.seed,
            &["push", "--force", "../upstream.git", "HEAD:main"],
        );
        git(&self.seed, &["rev-parse", "HEAD"])
    }
    fn rewrite(&self) -> String {
        git(&self.seed, &["checkout", "--orphan", "replacement"]);
        commit(&self.seed, "remote", "replacement root");
        self.publish()
    }
    fn local(&self) -> String {
        commit(&self.client, "file", "local edit")
    }
    fn command(&self) -> Command {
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
    fn run(&self, purge: bool, exit: i32, status: &str) -> Value {
        let mut cmd = self.command();
        if purge {
            cmd.arg("--purge-local");
        }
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
    fn assert_clean(&self, head: &str) {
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

#[test]
fn fast_forward_then_ordinary_divergence() {
    let f = Fixture::new();
    commit(&f.seed, "remote", "first");
    let new = f.publish();
    assert_eq!(
        f.run(false, 0, "fast_forwarded")["transition"],
        "fast_forward"
    );
    f.assert_clean(&new);
    f.local();
    commit(&f.seed, "remote", "second");
    let new = f.publish();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "fast_forward");
    assert_eq!(result["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
}

#[test]
fn forced_rewrite_installs_two_verified_commits_once_with_rotated_token() {
    let f = Fixture::new();
    f.local();
    let head = commit(&f.client, "second", "two");
    let new = f.rewrite();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(result["new_remote"], new);
    assert_eq!(result["replayed"], 2);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD~2"]), new);
    assert_eq!(
        git(&f.client, &["log", "-2", "--format=%s"]),
        "two\nlocal edit"
    );
    assert_eq!(
        git(
            &f.client,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/gitfacet/backup"
            ]
        ),
        head
    );
    assert_eq!(git(&f.client, &["show", "HEAD:second"]), "two");
    let installed = git(&f.client, &["rev-parse", "HEAD"]);
    f.assert_clean(&installed);
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 4);
    assert!(fs::read_to_string(f.root.join("hosts.json"))
        .unwrap()
        .contains("rotated"));
    assert_eq!(f.run(false, 0, "ahead")["replayed"], 0);
    f.assert_clean(&installed);
}

#[test]
fn rename_source_and_destination_checked_and_quarantine_is_durable() {
    let f = Fixture::new();
    git(&f.client, &["mv", "file", "renamed"]);
    git(&f.client, &["commit", "-m", "rename"]);
    let head = git(&f.client, &["rev-parse", "HEAD"]);
    git(&f.seed, &["checkout", "--orphan", "replacement"]);
    commit(&f.seed, "renamed", "independent");
    let new = f.publish();
    f.gateway.deny.store(true, SeqCst);
    let result = f.run(true, 4, "quarantined");
    assert_eq!(result["purge"], "skipped");
    assert_eq!(
        f.gateway.checks.lock().unwrap()[0]["paths"],
        json!(["file", "renamed"])
    );
    let reference = result["quarantine_ref"].as_str().unwrap();
    let id = reference.strip_prefix("refs/gitfacet/quarantine/").unwrap();
    assert_eq!(id.len(), 64);
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
    let path = f.client.join(format!(".git/gitfacet/quarantine/{id}.json"));
    let manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(manifest["commits"], json!([head]));
    assert_eq!(manifest["new_remote"], new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    f.assert_clean(&head);
    assert_eq!(f.run(false, 4, "quarantined")["quarantine_ref"], reference);
    assert_eq!(f.gateway.fetches.load(SeqCst), 1);
    git(&f.client, &["reset", "--hard", &new]);
    f.gateway.deny.store(false, SeqCst);
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
}

#[test]
fn http_errors_never_quarantine_or_install() {
    for (status, exit, expected) in [
        (409, 7, "retry_later"),
        (401, 6, "access_unavailable"),
        (403, 6, "access_unavailable"),
        (503, 7, "retry_later"),
        (404, 2, "unsupported"),
    ] {
        let f = Fixture::new();
        let head = f.local();
        f.rewrite();
        f.gateway.status.store(status, SeqCst);
        let result = f.run(true, exit, expected);
        assert!(result["quarantine_ref"].is_null());
        assert_eq!(result["purge"], "skipped");
        assert_eq!(result["replayed"], 0);
        f.assert_clean(&head);
        assert!(git(&f.client, &["for-each-ref", "refs/gitfacet"]).is_empty());
        assert_eq!(f.gateway.checks.lock().unwrap().len(), 1);
    }
}

#[test]
fn concurrent_fetch_during_final_check_cannot_install() {
    let f = Fixture::new();
    let head = f.local();
    f.rewrite();
    f.gateway.race.store(true, SeqCst);
    let result = f.run(false, 7, "retry_later");
    assert_eq!(result["replayed"], 0);
    assert_eq!(git(&f.client, &["rev-parse", "origin/main"]), head);
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 2);
    f.assert_clean(&head);
}

#[test]
fn hidden_path_preserves_whole_series_without_sending_missing_name() {
    let f = Fixture::new();
    let first = f.local();
    let head = commit(&f.client, "second", "sensitive");
    git(&f.seed, &["checkout", "--orphan", "replacement"]);
    git(&f.seed, &["rm", "-f", "second"]);
    commit(&f.seed, "remote", "replacement");
    f.publish();
    let result = f.run(false, 4, "quarantined");
    let reference = result["quarantine_ref"].as_str().unwrap();
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
    assert_eq!(
        git(&f.client, &["rev-parse", &format!("{reference}^")]),
        first
    );
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 0);
    f.assert_clean(&head);
}

#[test]
fn protecting_work_must_succeed_before_reporting_quarantine() {
    for path in ["refs/gitfacet/quarantine", "gitfacet/quarantine"] {
        let f = Fixture::new();
        let head = f.local();
        f.rewrite();
        f.gateway.deny.store(true, SeqCst);
        let obstruction = f.client.join(".git").join(path);
        fs::create_dir_all(obstruction.parent().unwrap()).unwrap();
        if path.starts_with("refs/") {
            git(&f.client, &["update-ref", path, &head]);
        } else {
            fs::write(obstruction, "occupied").unwrap();
        }
        let result = f.run(false, 1, "error");
        assert!(result["quarantine_ref"].is_null());
        assert_eq!(git(&f.client, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
    }
}

#[test]
fn killed_replay_releases_lock_and_resumes_with_original_snapshot() {
    let f = Fixture::new();
    f.local();
    let new = f.rewrite();
    f.gateway.pause.store(true, SeqCst);
    let mut child = f.command().stdout(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    while f.gateway.checks.lock().unwrap().len() < 2 {
        assert!(
            Instant::now() < deadline && child.try_wait().unwrap().is_none(),
            "replay did not reach final preflight"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let dir = f.client.join(".git/gfct-sync");
    assert!(dir.join("replay").is_dir());
    assert!(dir.join("journal.json").is_file());
    f.run(false, 7, "retry_later");
    child.kill().unwrap();
    child.wait().unwrap();
    f.gateway.pause.store(false, SeqCst);
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    f.assert_clean(&git(&f.client, &["rev-parse", "HEAD"]));
}

#[test]
fn pending_install_keeps_pins_and_intervening_edits() {
    let f = Fixture::new();
    let head = f.local();
    f.rewrite();
    f.run(false, 0, "rebased");
    let candidate = git(&f.client, &["rev-parse", "HEAD"]);
    let dir = f.client.join(".git/gfct-sync");
    let path = fs::read_dir(dir.join("completed"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    record["phase"] = json!("files_installed");
    fs::write(dir.join("journal.json"), record.to_string()).unwrap();
    git(&f.client, &["update-ref", "refs/gitfacet/sync/head", &head]);
    git(
        &f.client,
        &["update-ref", "refs/gitfacet/sync/candidate", &candidate],
    );
    git(&f.client, &["update-ref", "refs/heads/main", &head]);
    fs::write(f.client.join("file"), "intervening edit").unwrap();
    assert_eq!(f.run(true, 8, "recovery_required")["purge"], "skipped");
    assert_eq!(
        fs::read_to_string(f.client.join("file")).unwrap(),
        "intervening edit"
    );
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/gitfacet/sync/head"]),
        head
    );
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/gitfacet/sync/candidate"]),
        candidate
    );
    assert!(dir.join("journal.json").exists());
}

#[test]
fn purge_refuses_other_worktrees_and_shared_stores() {
    let mut f = Fixture::new();
    let linked = f.root.join("linked");
    git(
        &f.client,
        &[
            "worktree",
            "add",
            "-b",
            "other",
            linked.to_str().unwrap(),
            "origin/main",
        ],
    );
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    let primary = std::mem::replace(&mut f.client, linked.clone());
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    f.client = primary;
    git(&f.client, &["worktree", "remove", linked.to_str().unwrap()]);
    fs::write(
        f.client.join(".git/objects/info/alternates"),
        format!("{}\n", f.root.join("upstream.git/objects").display()),
    )
    .unwrap();
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
}

#[test]
fn purge_releases_completed_backup_and_prunes_retired_history_only() {
    let f = Fixture::new();
    let head = f.local();
    let new = f.rewrite();
    f.run(false, 0, "rebased");
    git(&f.client, &["branch", "user-owned", &new]);
    assert_eq!(
        git(
            &f.client,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/gitfacet/backup"
            ]
        ),
        head
    );
    assert_eq!(f.run(true, 0, "ahead")["purge"], "completed");
    assert!(git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).is_empty());
    assert_eq!(git(&f.client, &["rev-parse", "user-owned"]), new);
    for obsolete in [head, f.old.clone()] {
        assert!(
            !Command::new("git")
                .current_dir(&f.client)
                .args(["cat-file", "-e", &obsolete])
                .output()
                .unwrap()
                .status
                .success(),
            "{obsolete} survived purge"
        );
    }
}

#[test]
fn purge_preserves_unverified_pins() {
    let f = Fixture::new();
    let reference = "refs/gitfacet/backup/user-owned";
    git(&f.client, &["update-ref", reference, &f.old]);
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    assert_eq!(git(&f.client, &["rev-parse", reference]), f.old);
}

#[test]
fn setup_dirty_and_missing_base_have_distinct_actions() {
    let f = Fixture::new();
    fs::write(f.client.join("untracked"), "keep").unwrap();
    f.run(false, 3, "dirty");
    fs::remove_file(f.client.join("untracked")).unwrap();
    git(&f.client, &["switch", "--detach"]);
    f.run(false, 2, "unsupported");
    git(&f.client, &["switch", "main"]);
    git(&f.client, &["update-ref", "-d", "refs/remotes/origin/main"]);
    f.run(false, 5, "base_unknown");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
}

#[test]
fn retry_after_stale_tip_recovers_first_fetch_old_oid() {
    let f = Fixture::new();
    f.local();
    f.rewrite();
    f.gateway.status.store(409, SeqCst);
    f.run(false, 7, "retry_later");
    f.gateway.status.store(200, SeqCst);
    commit(&f.seed, "remote", "continued");
    let new = f.publish();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
}

#[test]
fn rewind_with_no_local_work_realigns_and_purges_in_one_run() {
    let f = Fixture::new();
    commit(&f.seed, "retired", "retired");
    let remote = f.publish();
    f.run(false, 0, "fast_forwarded");
    git(&f.seed, &["reset", "--hard", &f.old]);
    f.publish();
    let result = f.run(true, 0, "realigned");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["purge"], "completed");
    assert_eq!(result["replayed"], 0);
    f.assert_clean(&f.old);
    assert!(!Command::new("git")
        .current_dir(&f.client)
        .args(["cat-file", "-e", &remote])
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn conflicts_and_empty_replacements_pause_the_original_series() {
    for content in ["conflicting edit", "local edit"] {
        let f = Fixture::new();
        let head = f.local();
        git(&f.seed, &["checkout", "--orphan", "replacement"]);
        commit(&f.seed, "file", content);
        f.publish();
        let result = f.run(false, 4, "quarantined");
        let reference = result["quarantine_ref"].as_str().unwrap();
        assert_eq!(git(&f.client, &["rev-parse", reference]), head);
        f.assert_clean(&head);
    }
}

#[test]
fn ignored_checkout_collision_preserves_local_bytes() {
    let f = Fixture::new();
    fs::write(f.client.join(".git/info/exclude"), "remote\n").unwrap();
    fs::write(f.client.join("remote"), "keep ignored bytes").unwrap();
    commit(&f.seed, "remote", "new remote file");
    f.publish();
    f.run(false, 3, "dirty");
    assert_eq!(
        fs::read_to_string(f.client.join("remote")).unwrap(),
        "keep ignored bytes"
    );
    f.assert_clean(&f.old);
}

#[test]
fn legacy_lock_file_and_untouched_before_fetch_snapshot_are_recoverable() {
    let f = Fixture::new();
    let dir = f.client.join(".git");
    fs::write(dir.join("gfct-sync.lock"), "").unwrap();
    fs::create_dir(dir.join("gfct-sync")).unwrap();
    fs::write(
        dir.join("gfct-sync/journal.json"),
        json!({"phase":"before_fetch","head":f.old,"tracking":f.old,"branch":"main"}).to_string(),
    )
    .unwrap();
    let new = f.rewrite();
    f.run(false, 0, "realigned");
    f.assert_clean(&new);
}
