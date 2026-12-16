//! Tests for `JoshPool` using a fake `josh-proxy` (a Python script that records its arguments
//! and environment, then listens on its port) and a fake disk probe.

use super::*;
use std::io::Write;
use std::sync::atomic::AtomicUsize;

use gitacl_core::MaintenanceConfig;

static SEQ: AtomicUsize = AtomicUsize::new(0);

const FAKE_JOSH: &str = r#"#!/usr/bin/env python3
import json, os, signal, socket, sys
args = sys.argv[1:]
local = args[args.index("--local") + 1]
port = int(args[args.index("--port") + 1])
os.makedirs(local, exist_ok=True)
with open(os.path.join(local, "fake-josh.json"), "w") as f:
    json.dump({"args": args, "env": dict(os.environ), "pid": os.getpid(), "pgid": os.getpgid(0)}, f)
with open(os.path.join(local, "fake-starts"), "a") as f:
    f.write("%d\n" % os.getpid())
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", port))
s.listen(16)
while True:
    c, _ = s.accept()
    c.close()
"#;

/// Writes an executable script (mode 0755) at `path`, from a child process.
///
/// The test process must never hold a writable descriptor on a file that it then executes. Tests
/// run on parallel threads: when another thread starts a process while this one writes the script,
/// the new process inherits the descriptor until its own exec, and executing the script during
/// that window fails with ETXTBSY ("Text file busy"). Written by `cat` in a child shell, the
/// descriptor only ever exists in that short-lived process, which has exited when this returns.
fn write_script(path: &Path, body: &str) {
    let mut child = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(body.as_bytes()).unwrap();
    drop(stdin);
    assert!(
        child.wait().unwrap().success(),
        "writing {}",
        path.display()
    );
}

/// Fake disk: usage = base + step * number of workspace directories.
struct FakeDisk {
    root: PathBuf,
    fixed: Mutex<Option<u8>>,
    base: u8,
    step: u8,
}

impl DiskProbe for FakeDisk {
    fn used_pct(&self, _path: &Path) -> std::io::Result<u8> {
        if let Some(p) = *self.fixed.lock().unwrap() {
            return Ok(p);
        }
        let n = std::fs::read_dir(&self.root)?
            .flatten()
            .filter(|e| valid_tenant_id(&e.file_name().to_string_lossy()))
            .count();
        Ok((self.base as usize + self.step as usize * n).min(100) as u8)
    }
}

struct Fixture {
    /// Keeps the port block reserved for the duration of the test.
    _ports: std::net::UdpSocket,
    root: PathBuf,
    cfg: PoolConfig,
    disk: Arc<FakeDisk>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Block of free ports (first free port found on the system, plus the following ones).
///
/// The block stays below 32768, where Linux's ephemeral port range starts: inside that range, the
/// pool's readiness probe (`connect` to the worker port) can pick the destination port as its own
/// source port and connect to itself before the fake `josh-proxy` listens, so a lease would return
/// before the process has started.
///
/// Several test processes can share a host (CI runners). A block is aligned on 8 ports and reserved
/// by holding the UDP port of its first number, which leaves the TCP ports free: otherwise two
/// processes could pick the same block, and the worker of one would answer the probe of the other.
fn free_base(n: u16) -> (u16, std::net::UdpSocket) {
    assert!(n <= 8, "a block has 8 ports");
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let start = std::process::id() as usize * 37;
    for _ in 0..1_250 {
        let block = (start + NEXT.fetch_add(1, Ordering::SeqCst)) % 1_250;
        let base = 20_000 + 8 * block as u16;
        let Ok(reserved) = std::net::UdpSocket::bind(("0.0.0.0", base)) else {
            continue;
        };
        if (0..n).all(|i| port_free(base + i)) {
            return (base, reserved);
        }
    }
    panic!("no free port block found");
}

fn fixture(max_workers: usize) -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "gitacl-pool-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join("fake-josh-proxy");
    write_script(&bin, FAKE_JOSH);
    let cache = root.join("cache");
    let (base_port, ports) = free_base(8);
    let cfg = PoolConfig {
        max_workers,
        cache_dir: cache.clone(),
        idle: Duration::from_secs(600),
        base_port,
        port_span: 8,
        spawn_timeout: Duration::from_secs(10),
        acquire_timeout: Duration::from_millis(400),
        stop_grace: Duration::from_secs(2),
        proxy_bin: bin,
        remote: "http://upstream.test".into(),
        idle_check: Duration::from_secs(3600),
        disk_check: Duration::from_secs(3600),
        ..PoolConfig::default()
    };
    let disk = Arc::new(FakeDisk {
        root: cache,
        fixed: Mutex::new(Some(10)),
        base: 50,
        step: 10,
    });
    Fixture {
        _ports: ports,
        root,
        cfg,
        disk,
    }
}

impl Fixture {
    fn pool(&self) -> JoshPool {
        JoshPool::new(
            self.cfg.clone(),
            PackMaintenance::new(MaintenanceConfig::default()),
            self.disk.clone(),
        )
        .unwrap()
    }
    fn starts(&self, id: &str) -> usize {
        std::fs::read_to_string(self.cfg.cache_dir.join(id).join("fake-starts"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
    fn info(&self, id: &str) -> serde_like::Info {
        serde_like::read(&self.cfg.cache_dir.join(id).join("fake-josh.json"))
    }
}

/// Minimal reader for the JSON file written by fake josh (without a JSON dependency).
mod serde_like {
    use std::path::Path;

    pub struct Info {
        pub raw: String,
        pub pid: i32,
    }

    pub fn read(p: &Path) -> Info {
        let raw = std::fs::read_to_string(p).unwrap();
        let pid = raw
            .split("\"pid\": ")
            .nth(1)
            .and_then(|s| s.split([',', '}']).next())
            .and_then(|s| s.trim().parse().ok())
            .unwrap();
        Info { raw, pid }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0, simple existence check.
    unsafe { libc::kill(pid, 0) == 0 }
}

async fn wait_dead(pid: i32) -> bool {
    for _ in 0..200 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn tenant(id: &str) -> TenantContext {
    TenantContext {
        id: id.into(),
        repo: "o/r".into(),
        branch: "main".into(),
    }
}

// ------------------------------------------------------------------ configuration

#[test]
fn configuration_defaults_and_errors() {
    let c = PoolConfig::from_lookup(|_| None).unwrap();
    assert_eq!(c, PoolConfig::default());
    assert_eq!(c.max_workers, 1);
    assert_eq!(c.cache_dir, PathBuf::from("/cache/josh"));
    assert_eq!(c.idle_check, Duration::from_secs(30));
    assert_eq!(c.proxy_bin, PathBuf::from("/usr/bin/josh-proxy"));
    assert_eq!(c.remote, "https://github.com");
    assert!(c.require_auth);
    let get = |k: &'static str, v: &'static str| move |n: &str| (n == k).then(|| v.to_string());
    assert!(PoolConfig::from_lookup(get("JOSH_POOL_MAX_WORKERS", "0")).is_err());
    assert!(PoolConfig::from_lookup(get("JOSH_POOL_MAX_WORKERS", "65")).is_err());
    assert_eq!(
        PoolConfig::from_lookup(get("JOSH_POOL_MAX_WORKERS", "4"))
            .unwrap()
            .max_workers,
        4
    );
    assert!(PoolConfig::from_lookup(get("JOSH_POOL_DISK_LOW_PCT", "90")).is_err());
    assert!(PoolConfig::from_lookup(get("JOSH_POOL_CACHE_DIR", "relative")).is_err());
    assert!(PoolConfig::from_lookup(get("JOSH_REMOTE", "file:///x")).is_err());
    let c = PoolConfig::from_lookup(get("JOSH_POOL_IDLE_SECS", "3")).unwrap();
    assert_eq!(c.idle, Duration::from_secs(3));
    assert!(c.idle_check <= Duration::from_secs(2));
}

#[test]
fn command_is_exact_and_environment_has_no_secret() {
    let cfg = PoolConfig {
        cache_dir: PathBuf::from("/cache/josh"),
        remote: "https://github.com".into(),
        ..PoolConfig::default()
    };
    let c = josh_command(&cfg, Path::new("/cache/josh/ws-1"), 18003);
    let std = c.as_std();
    assert_eq!(std.get_program(), "/usr/bin/josh-proxy");
    let args: Vec<String> = std
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        [
            "--local",
            "/cache/josh/ws-1",
            "--remote",
            "https://github.com",
            "--port",
            "18003",
            "--gc",
            "--require-auth"
        ]
    );
    let envs: HashMap<String, Option<String>> = std
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    for k in envs.keys() {
        assert!(
            matches!(
                k.as_str(),
                "PATH" | "HOME" | "RUST_LOG" | "GIT_CONFIG_COUNT"
            ) || k.starts_with("GIT_CONFIG_KEY_")
                || k.starts_with("GIT_CONFIG_VALUE_"),
            "unexpected variable: {k}"
        );
    }
    let get = |k: &str| envs.get(k).cloned().flatten().unwrap_or_default();
    let n: usize = get("GIT_CONFIG_COUNT").parse().unwrap();
    let pairs: Vec<(String, String)> = (0..n)
        .map(|i| {
            (
                get(&format!("GIT_CONFIG_KEY_{i}")),
                get(&format!("GIT_CONFIG_VALUE_{i}")),
            )
        })
        .collect();
    for key in [
        "uploadpack.allowAnySHA1InWant",
        "uploadpack.allowReachableSHA1InWant",
        "uploadpack.allowTipSHA1InWant",
    ] {
        assert!(
            pairs.contains(&(key.to_string(), "false".to_string())),
            "{key}"
        );
    }
}

#[test]
fn command_omits_require_auth_when_disabled() {
    let cfg = PoolConfig {
        cache_dir: PathBuf::from("/cache/josh"),
        remote: "https://github.com".into(),
        require_auth: false,
        ..PoolConfig::default()
    };
    let c = josh_command(&cfg, Path::new("/cache/josh/ws-1"), 18003);
    let args: Vec<String> = c
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        [
            "--local",
            "/cache/josh/ws-1",
            "--remote",
            "https://github.com",
            "--port",
            "18003",
            "--gc",
        ]
    );
}

// ------------------------------------------------------------------ lifecycle

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn spawned_on_first_lease_only_with_clean_environment() {
    let f = fixture(1);
    let pool = f.pool();
    assert_eq!(pool.running(), 0);
    assert!(pool.is_ready().await, "ready with no running process");
    assert_eq!(f.starts("ws-a"), 0);
    let l = pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap();
    let port = l
        .base_url
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .expect("lease URL contains a port");
    assert!((f.cfg.base_port..f.cfg.base_port + f.cfg.port_span).contains(&port));
    assert_eq!(f.starts("ws-a"), 1);
    drop(l);
    let l = pool.lease(&tenant("ws-a"), JoshOp::Write).await.unwrap();
    drop(l);
    assert_eq!(f.starts("ws-a"), 1);
    assert!(f.cfg.cache_dir.join("ws-a").join(LAST_USED_FILE).exists());

    // Actual environment of the spawned process.
    let info = f.info("ws-a");
    assert!(info
        .raw
        .contains("\"GIT_CONFIG_KEY_0\": \"uploadpack.allowAnySHA1InWant\""));
    assert!(info.raw.contains("uploadpack.allowReachableSHA1InWant"));
    assert!(info.raw.contains("uploadpack.allowTipSHA1InWant"));
    if let Some((parent_var, _)) = std::env::vars().find(|(k, _)| {
        !matches!(
            k.as_str(),
            "PATH"
                | "HOME"
                | "RUST_LOG"
                | "GIT_CONFIG_COUNT"
                | "LC_CTYPE"
                | "__CF_USER_TEXT_ENCODING"
        ) && !k.starts_with("GIT_CONFIG_")
            && !k.starts_with("PY")
    }) {
        assert!(
            !info.raw.contains(&format!("\"{parent_var}\":")),
            "parent variable leaked into josh environment: {parent_var}"
        );
    }
    for secret in ["GITACL_UPSTREAM_TOKEN", "GITHUB_TOKEN", "OIDC_"] {
        assert!(!info.raw.contains(secret), "{secret}");
    }
    // Own process group.
    assert!(
        info.raw.contains(&format!("\"pgid\": {}", info.pid)),
        "{}",
        info.raw
    );
    pool.shutdown().await;
    assert!(wait_dead(info.pid).await);
    assert_eq!(pool.running(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_leases_start_once() {
    let f = fixture(1);
    let pool = Arc::new(f.pool());
    let mut tasks = vec![];
    for _ in 0..6 {
        let p = pool.clone();
        tasks.push(tokio::spawn(async move {
            p.lease(&tenant("ws-a"), JoshOp::Read)
                .await
                .map(|l| l.base_url.clone())
        }));
    }
    for t in tasks {
        t.await.unwrap().unwrap();
    }
    assert_eq!(f.starts("ws-a"), 1);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn least_recently_used_idle_worker_is_evicted() {
    let f = fixture(2);
    let pool = f.pool();
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    // LRU ordering uses monotonic `Instant`s. Give the first release a clear margin even on
    // coarse or heavily loaded clocks.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(pool.lease(&tenant("ws-b"), JoshOp::Read).await.unwrap());
    let pid_a = f.info("ws-a").pid;
    let pid_b = f.info("ws-b").pid;
    // Third workspace: the oldest (A) is stopped, B stays running.
    let l = pool.lease(&tenant("ws-c"), JoshOp::Read).await.unwrap();
    assert!(wait_dead(pid_a).await);
    assert!(alive(pid_b));
    assert_eq!(pool.running(), 2);
    // Directory for A is preserved.
    assert!(f.cfg.cache_dir.join("ws-a").is_dir());
    drop(l);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_busy_gives_busy_after_timeout() {
    let f = fixture(1);
    let pool = f.pool();
    let held = pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap();
    let t0 = Instant::now();
    let r = pool.lease(&tenant("ws-b"), JoshOp::Read).await;
    assert!(matches!(r, Err(JoshError::Busy)), "{r:?}");
    assert!(t0.elapsed() >= f.cfg.acquire_timeout);
    // The process holding a lease is not stopped.
    assert!(alive(f.info("ws-a").pid));
    // Released while waiting: the request succeeds.
    let p = Arc::new(pool);
    let p2 = p.clone();
    let waiter = tokio::spawn(async move { p2.lease(&tenant("ws-b"), JoshOp::Read).await.is_ok() });
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(held);
    assert!(waiter.await.unwrap());
    p.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_workers_stop_but_not_leased_ones_and_directory_stays() {
    let mut f = fixture(2);
    f.cfg.idle = Duration::from_millis(200);
    let pool = f.pool();
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    let held = pool.lease(&tenant("ws-b"), JoshOp::Read).await.unwrap();
    let (pid_a, pid_b) = (f.info("ws-a").pid, f.info("ws-b").pid);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pool.stop_idle().await, 1);
    assert!(wait_dead(pid_a).await);
    assert!(alive(pid_b), "leased process was stopped");
    assert!(
        f.cfg.cache_dir.join("ws-a").is_dir(),
        "directory was deleted"
    );
    assert_eq!(pool.running(), 1);
    drop(held);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(pool.stop_idle().await, 1);
    assert_eq!(pool.running(), 0);
    // Restart from the preserved directory.
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    assert_eq!(f.starts("ws-a"), 2);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_loop_runs_by_itself() {
    let mut f = fixture(1);
    f.cfg.idle = Duration::from_millis(200);
    f.cfg.idle_check = Duration::from_millis(100);
    let pool = f.pool();
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    let pid = f.info("ws-a").pid;
    assert!(wait_dead(pid).await);
    for _ in 0..200 {
        if pool.running() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(pool.running(), 0);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crashed_worker_is_restarted() {
    let f = fixture(1);
    let pool = f.pool();
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    let pid = f.info("ws-a").pid;
    signal_group(pid, libc::SIGKILL);
    assert!(wait_dead(pid).await);
    // `wait_dead` observes the OS process state, while the pool removes the worker from its
    // state when the asynchronous child reaper runs. Wait for that handoff instead of relying on
    // a fixed delay that can be too short under CPU contention.
    for _ in 0..200 {
        if pool.running() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(pool.running(), 0, "dead worker was not reaped");
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    assert_eq!(f.starts("ws-a"), 2);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_port_is_skipped() {
    let f = fixture(2);
    let squat = std::net::TcpListener::bind(("0.0.0.0", f.cfg.base_port)).unwrap();
    let pool = f.pool();
    let l = pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap();
    let port = l
        .base_url
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .expect("lease URL contains a port");
    assert_ne!(port, f.cfg.base_port, "the squatted port was allocated");
    assert!((f.cfg.base_port + 1..f.cfg.base_port + f.cfg.port_span).contains(&port));
    drop(l);
    drop(squat);
    pool.shutdown().await;
}

/// A connection accepted by the check's socket would pass for a ready `josh-proxy`.
#[test]
fn port_check_socket_refuses_connections() {
    let f = fixture(1);
    let port = f.cfg.base_port;
    let _socket = bind_without_listening(port).unwrap();
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    assert!(std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invalid_workspace_id_is_refused() {
    let f = fixture(1);
    let pool = f.pool();
    for bad in ["", "../x", "A", "-a", "a/b", ".trash-a"] {
        assert!(
            matches!(
                pool.lease(&tenant(bad), JoshOp::Read).await,
                Err(JoshError::Unavailable(_))
            ),
            "{bad}"
        );
    }
    assert_eq!(pool.running(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_binary_is_not_ready_and_lease_fails() {
    let mut f = fixture(1);
    f.cfg.proxy_bin = f.root.join("missing");
    let pool = f.pool();
    assert!(!pool.is_ready().await);
    assert!(matches!(
        pool.lease(&tenant("ws-a"), JoshOp::Read).await,
        Err(JoshError::Unavailable(_))
    ));
    assert_eq!(pool.running(), 0);
}

// ------------------------------------------------------------------ disk

fn make_ws(f: &Fixture, id: &str, age_secs: u64) {
    let d = f.cfg.cache_dir.join(id);
    std::fs::create_dir_all(d.join("overlay")).unwrap();
    let m = d.join(LAST_USED_FILE);
    std::fs::write(&m, b"0").unwrap();
    let t = SystemTime::now() - Duration::from_secs(age_secs);
    std::fs::File::options()
        .write(true)
        .open(&m)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disk_cleanup_oldest_first_until_low_threshold_never_in_use() {
    let mut f = fixture(2);
    f.cfg.disk_high_pct = 80;
    f.cfg.disk_low_pct = 75;
    f.cfg.disk_critical_pct = 99;
    let pool = f.pool();
    // ws-old (oldest) is currently in use: never deleted.
    make_ws(&f, "ws-old", 5000);
    make_ws(&f, "ws-1", 4000);
    make_ws(&f, "ws-2", 3000);
    make_ws(&f, "ws-3", 2000);
    make_ws(&f, "ws-4", 1000);
    let held = pool.lease(&tenant("ws-old"), JoshOp::Read).await.unwrap();
    // 5 directories → 100%; under 75% at most 2 may remain.
    *f.disk.fixed.lock().unwrap() = None;
    assert_eq!(f.disk.used_pct(&f.cfg.cache_dir).unwrap(), 100);
    let removed = pool.cleanup_disk().await;
    assert_eq!(removed, vec!["ws-1", "ws-2", "ws-3"]);
    assert!(f.cfg.cache_dir.join("ws-old").is_dir());
    assert!(f.cfg.cache_dir.join("ws-4").is_dir());
    let trash: Vec<_> = std::fs::read_dir(&f.cfg.cache_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(TRASH_PREFIX))
        .collect();
    assert!(trash.is_empty(), "trash was not emptied");
    drop(held);
    // Below high threshold: nothing to do.
    assert!(pool.cleanup_disk().await.is_empty());
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disk_cleanup_stops_idle_worker_before_deleting() {
    let mut f = fixture(1);
    f.cfg.disk_high_pct = 60;
    f.cfg.disk_low_pct = 55;
    let pool = f.pool();
    drop(pool.lease(&tenant("ws-a"), JoshOp::Read).await.unwrap());
    let pid = f.info("ws-a").pid;
    *f.disk.fixed.lock().unwrap() = None;
    assert_eq!(pool.cleanup_disk().await, vec!["ws-a"]);
    assert!(wait_dead(pid).await);
    assert!(!f.cfg.cache_dir.join("ws-a").exists());
    assert_eq!(pool.running(), 0);
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn critical_disk_refuses_new_workspace_only() {
    let f = fixture(2);
    make_ws(&f, "ws-known", 10);
    let pool = f.pool();
    *f.disk.fixed.lock().unwrap() = Some(96);
    assert!(matches!(
        pool.lease(&tenant("ws-new"), JoshOp::Read).await,
        Err(JoshError::Unavailable(_))
    ));
    assert!(!f.cfg.cache_dir.join("ws-new").exists());
    assert!(pool.lease(&tenant("ws-known"), JoshOp::Read).await.is_ok());
    assert!(!pool.is_ready().await);
    pool.shutdown().await;
}

#[tokio::test]
async fn startup_removes_trash_and_keeps_invalid_names() {
    let f = fixture(1);
    std::fs::create_dir_all(f.cfg.cache_dir.join(".trash-ws-a-123/overlay")).unwrap();
    std::fs::create_dir_all(f.cfg.cache_dir.join("Invalid Name")).unwrap();
    std::fs::create_dir_all(f.cfg.cache_dir.join("ws-ok")).unwrap();
    let pool = f.pool();
    assert!(!f.cfg.cache_dir.join(".trash-ws-a-123").exists());
    assert!(f.cfg.cache_dir.join("Invalid Name").exists());
    assert!(f.cfg.cache_dir.join("ws-ok").exists());
    assert_eq!(pool.name(), "pool");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn write_lease_holds_maintenance_and_triggers_maintain() {
    // Fake git: records each repack invocation.
    let f = fixture(1);
    let git = f.root.join("fake-git");
    let log = f.root.join("git.log");
    write_script(
        &git,
        &format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
    );
    let m = PackMaintenance::new(MaintenanceConfig {
        soft_packs: 2,
        hard_packs: 28,
        git_bin: git,
        ..MaintenanceConfig::default()
    });
    let pool = JoshPool::new(f.cfg.clone(), m.clone(), f.disk.clone()).unwrap();
    let l = pool.lease(&tenant("ws-a"), JoshOp::Write).await.unwrap();
    let packs = f.cfg.cache_dir.join("ws-a/overlay/objects/pack");
    std::fs::create_dir_all(&packs).unwrap();
    for i in 0..3 {
        std::fs::write(packs.join(format!("p{i}.pack")), b"").unwrap();
    }
    // An active push (Write lease) blocks exclusivity.
    let blocked = tokio::time::timeout(Duration::from_millis(200), m.exclusive("ws-a")).await;
    assert!(blocked.is_err());
    drop(l);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut calls = String::new();
    while Instant::now() < deadline {
        calls = std::fs::read_to_string(&log).unwrap_or_default();
        if calls.contains("repack") && calls.contains("--cruft") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        calls.contains("repack") && calls.contains("--cruft"),
        "{calls}"
    );
    pool.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn evicted_port_is_not_reused_at_once() {
    // A stopped josh leaves its port in TIME_WAIT for a minute: the next one takes the
    // following port in the range, rotating.
    let f = fixture(1);
    let pool = f.pool();
    let mut seen = Vec::new();
    for id in ["ws-a", "ws-b", "ws-a"] {
        let l = pool.lease(&tenant(id), JoshOp::Read).await.unwrap();
        seen.push(l.base_url.clone());
        drop(l);
    }
    let ports: Vec<u16> = seen
        .iter()
        .map(|url| {
            url.rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok())
                .expect("lease URL contains a port")
        })
        .collect();
    assert_eq!(ports.len(), 3);
    assert!(ports
        .iter()
        .all(|p| (f.cfg.base_port..f.cfg.base_port + f.cfg.port_span).contains(p)));
    assert!(ports[0] != ports[1] && ports[1] != ports[2] && ports[0] != ports[2]);
    pool.shutdown().await;
}
