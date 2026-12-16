//! Module `josh-pool`: one `josh-proxy` process per active workspace (plan §3.2).
//! Implements [`JoshRuntime`] under the name `pool`.
//!
//! - Spawn: `<JOSH_PROXY_BIN> --local <cache_dir>/<workspace_id> --remote <JOSH_REMOTE>
//!   --port <port> --gc` (plus `--require-auth` when `require_auth` is enabled, true by default),
//!   with environment cleared and rebuilt (`PATH`, `HOME`, `RUST_LOG`, and Git hardening settings),
//!   in its own process group.
//! - Process phases: `Starting → Ready → Stopping → (free slot)`.
//! - Ports: each spawn takes the next free port in `JOSH_POOL_BASE_PORT .. + PORT_SPAN`,
//!   rotating around the range. `josh-proxy` listens without `SO_REUSEADDR`: a stopped josh's
//!   port stays unusable for a minute (connections in `TIME_WAIT`), so it must not be reused
//!   immediately.
//! - At most `JOSH_POOL_MAX_WORKERS` processes; beyond that, the least recently used idle worker
//!   is stopped; if all are busy, waits and then returns [`JoshError::Busy`].
//! - Idle shutdown (`JOSH_POOL_IDLE_SECS`): the directory remains on disk.
//! - Disk cleanup (`JOSH_POOL_DISK_*_PCT` thresholds), measured via [`DiskProbe`].
//! - Pack maintenance via [`PackMaintenance`]: each lease takes a guard
//!   ([`PackMaintenance::enter`]) whose drop triggers [`PackMaintenance::maintain`].

use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use gitacl_core::{
    valid_tenant_id, JoshError, JoshLease, JoshOp, JoshRuntime, PackMaintenance, TenantContext,
    JOSH_UNKNOWN, JOSH_UNSAFE,
};
use tokio::process::Command;
use tokio::sync::watch;

/// Last-used timestamp file inside each workspace directory.
pub const LAST_USED_FILE: &str = ".gitfacet-last-used";
/// Prefix for directories currently being deleted.
pub const TRASH_PREFIX: &str = ".trash-";
/// Maximum interval for the idle-shutdown task.
pub const IDLE_CHECK: Duration = Duration::from_secs(30);
/// Interval for the disk cleanup task.
pub const DISK_CHECK: Duration = Duration::from_secs(60);
/// Port range size for josh-proxy instances (starting at `JOSH_POOL_BASE_PORT`).
pub const PORT_SPAN: u16 = 64;
/// Cooldown duration for a slot when no port in the range is free.
pub const BLOCKED_SLOT: Duration = Duration::from_secs(60);
/// Fallback `PATH` of the josh image if the gateway has none.
pub const DEFAULT_PATH: &str =
    "/opt/git-install/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Git hardening settings passed to each josh-proxy (same values as `dist/entrypoint.sh`).
/// The first three are checked by the gateway.
pub const GIT_HARDENING: &[(&str, &str)] = &[
    ("uploadpack.allowAnySHA1InWant", "false"),
    ("uploadpack.allowReachableSHA1InWant", "false"),
    ("uploadpack.allowTipSHA1InWant", "false"),
    ("http.followRedirects", "false"),
    ("protocol.file.allow", "never"),
    ("protocol.ext.allow", "never"),
];

// ------------------------------------------------------------------ configuration

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolConfig {
    /// `JOSH_POOL_MAX_WORKERS` (1 to 64, default 1).
    pub max_workers: usize,
    /// `JOSH_POOL_CACHE_DIR` (default `/cache/josh`).
    pub cache_dir: PathBuf,
    /// `JOSH_POOL_IDLE_SECS` (default 600).
    pub idle: Duration,
    /// `JOSH_POOL_BASE_PORT` (default 18000).
    pub base_port: u16,
    /// Number of ports in the range starting at `base_port` ([`PORT_SPAN`]).
    pub port_span: u16,
    /// `JOSH_POOL_DISK_HIGH_PCT` (default 80).
    pub disk_high_pct: u8,
    /// `JOSH_POOL_DISK_LOW_PCT` (default 60).
    pub disk_low_pct: u8,
    /// `JOSH_POOL_DISK_CRITICAL_PCT` (default 95).
    pub disk_critical_pct: u8,
    /// `JOSH_POOL_SPAWN_TIMEOUT_SECS` (default 30).
    pub spawn_timeout: Duration,
    /// `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` (default 20).
    pub acquire_timeout: Duration,
    /// `JOSH_POOL_STOP_GRACE_SECS` (default 10).
    pub stop_grace: Duration,
    /// `JOSH_PROXY_BIN` (default `/usr/bin/josh-proxy`).
    pub proxy_bin: PathBuf,
    /// `JOSH_REMOTE` (default `https://github.com`).
    pub remote: String,
    /// Pass `--require-auth` to `josh-proxy` (default `true`; disable only for unauthenticated
    /// single-tenant public upstreams).
    pub require_auth: bool,
    /// Interval for the idle-shutdown task: 30 s, or less if `idle` is short
    /// (half of `idle`, at least 1 s).
    pub idle_check: Duration,
    /// Interval for the disk cleanup task (60 s).
    pub disk_check: Duration,
}

impl Default for PoolConfig {
    fn default() -> Self {
        let idle = Duration::from_secs(600);
        PoolConfig {
            max_workers: 1,
            cache_dir: PathBuf::from("/cache/josh"),
            idle,
            base_port: 18000,
            port_span: PORT_SPAN,
            disk_high_pct: 80,
            disk_low_pct: 60,
            disk_critical_pct: 95,
            spawn_timeout: Duration::from_secs(30),
            acquire_timeout: Duration::from_secs(20),
            stop_grace: Duration::from_secs(10),
            proxy_bin: PathBuf::from("/usr/bin/josh-proxy"),
            remote: "https://github.com".into(),
            require_auth: true,
            idle_check: idle_check_for(idle),
            disk_check: DISK_CHECK,
        }
    }
}

fn idle_check_for(idle: Duration) -> Duration {
    IDLE_CHECK.min((idle / 2).max(Duration::from_secs(1)))
}

impl PoolConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|n| std::env::var(n).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let var = |n: &str| {
            get(n)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let d = PoolConfig::default();
        let num = |name: &str, default: u64, min: u64, max: u64| -> Result<u64> {
            match var(name) {
                None => Ok(default),
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if (min..=max).contains(&n) => Ok(n),
                    _ => bail!(
                        "invalid configuration: {name} must be between {min} and {max}: {v:?}"
                    ),
                },
            }
        };
        let max_workers = num("JOSH_POOL_MAX_WORKERS", 1, 1, 64)? as usize;
        let base_port = num("JOSH_POOL_BASE_PORT", 18000, 1024, 65535 - 64)? as u16;
        let high = num("JOSH_POOL_DISK_HIGH_PCT", 80, 1, 100)? as u8;
        let low = num("JOSH_POOL_DISK_LOW_PCT", 60, 0, 100)? as u8;
        let critical = num("JOSH_POOL_DISK_CRITICAL_PCT", 95, 1, 100)? as u8;
        if !(low < high && high <= critical) {
            bail!(
                "invalid configuration: inconsistent disk thresholds (expected low {low} < high \
                 {high} <= critical {critical})"
            );
        }
        let idle = Duration::from_secs(num("JOSH_POOL_IDLE_SECS", 600, 1, 86_400 * 7)?);
        let remote = var("JOSH_REMOTE").unwrap_or(d.remote);
        let remote = remote.trim_end_matches('/').to_string();
        if !(remote.starts_with("https://") || remote.starts_with("http://"))
            || remote.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            bail!("invalid configuration: JOSH_REMOTE must be an http(s) URL: {remote:?}");
        }
        let cache_dir = var("JOSH_POOL_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or(d.cache_dir);
        if !cache_dir.is_absolute() {
            bail!("invalid configuration: JOSH_POOL_CACHE_DIR must be an absolute path");
        }
        Ok(PoolConfig {
            max_workers,
            cache_dir,
            idle,
            base_port,
            port_span: PORT_SPAN,
            disk_high_pct: high,
            disk_low_pct: low,
            disk_critical_pct: critical,
            spawn_timeout: Duration::from_secs(num("JOSH_POOL_SPAWN_TIMEOUT_SECS", 30, 1, 600)?),
            acquire_timeout: Duration::from_secs(num(
                "JOSH_POOL_ACQUIRE_TIMEOUT_SECS",
                20,
                1,
                600,
            )?),
            stop_grace: Duration::from_secs(num("JOSH_POOL_STOP_GRACE_SECS", 10, 1, 600)?),
            proxy_bin: var("JOSH_PROXY_BIN")
                .map(PathBuf::from)
                .unwrap_or(d.proxy_bin),
            remote,
            require_auth: d.require_auth,
            idle_check: idle_check_for(idle),
            disk_check: DISK_CHECK,
        })
    }
}

/// Exact command for a `josh-proxy`: arguments, cleared and rebuilt environment (no secrets),
/// and its own process group.
pub fn josh_command(cfg: &PoolConfig, dir: &Path, port: u16) -> Command {
    let mut c = Command::new(&cfg.proxy_bin);
    c.arg("--local")
        .arg(dir)
        .arg("--remote")
        .arg(&cfg.remote)
        .arg("--port")
        .arg(port.to_string())
        .arg("--gc");
    if cfg.require_auth {
        // When upstream credentials are used (and always in multi-tenant SaaS), josh refuses
        // unauthenticated requests (SEC-16). Public read-only repositories without a token omit
        // --require-auth so josh does not reject the gateway's unauthenticated probes.
        c.arg("--require-auth");
    }
    c.env_clear();
    c.env(
        "PATH",
        std::env::var_os("PATH").unwrap_or_else(|| DEFAULT_PATH.into()),
    );
    c.env(
        "HOME",
        std::env::var_os("HOME").unwrap_or_else(|| "/home/git".into()),
    );
    // Without RUST_LOG, josh-proxy logs everything at TRACE level.
    c.env(
        "RUST_LOG",
        std::env::var_os("RUST_LOG").unwrap_or_else(|| "info".into()),
    );
    c.env("GIT_CONFIG_COUNT", GIT_HARDENING.len().to_string());
    for (i, (k, v)) in GIT_HARDENING.iter().enumerate() {
        c.env(format!("GIT_CONFIG_KEY_{i}"), k);
        c.env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    c.current_dir(&cfg.cache_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .process_group(0)
        .kill_on_drop(true);
    c
}

// ------------------------------------------------------------------ disk

/// Disk usage probe for the cache volume (internal trait, mockable).
pub trait DiskProbe: Send + Sync {
    /// Usage percentage (0 to 100) of the volume containing `path`.
    fn used_pct(&self, path: &Path) -> std::io::Result<u8>;
}

/// Real measurement via `statvfs` (same calculation as `df`).
#[derive(Debug, Default, Clone, Copy)]
pub struct StatvfsDisk;

impl DiskProbe for StatvfsDisk {
    fn used_pct(&self, path: &Path) -> std::io::Result<u8> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        // SAFETY: `c` is a valid C string, `st` is a zero-initialized output struct.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let total = st.f_blocks as u128;
        let free = st.f_bfree as u128;
        let avail = st.f_bavail as u128;
        let used = total.saturating_sub(free);
        let denom = used + avail;
        if denom == 0 {
            return Ok(0);
        }
        Ok(((used * 100).div_ceil(denom)).min(100) as u8)
    }
}

// ------------------------------------------------------------------ state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Ready,
    Stopping,
}

#[derive(Debug, Clone)]
enum Slot {
    Free,
    Used,
    /// No free port in the range: sidelined until this instant.
    Blocked(Instant),
}

struct Worker {
    gen: u64,
    slot: usize,
    port: u16,
    phase: Phase,
    in_use: usize,
    last_used: Instant,
    hardening: Arc<AtomicU8>,
    /// Process group (= pid of josh-proxy).
    pgid: Option<i32>,
    exited: Option<watch::Receiver<bool>>,
}

struct State {
    workers: HashMap<String, Worker>,
    slots: Vec<Slot>,
    /// Next port to try, as an offset from `base_port` (rotates across the range).
    next_port: u16,
    /// Workspaces whose cache directory is currently being deleted.
    deleting: HashSet<String>,
}

struct Inner {
    cfg: PoolConfig,
    maintenance: Arc<PackMaintenance>,
    disk: Arc<dyn DiskProbe>,
    state: Mutex<State>,
    /// Incremented on every state transition (release, start, stop).
    version: watch::Sender<u64>,
    closing: AtomicBool,
    next_gen: AtomicU64,
}

enum Action {
    Got {
        gen: u64,
        port: u16,
        hardening: Arc<AtomicU8>,
    },
    Spawn {
        gen: u64,
        port: u16,
    },
    Evict(String),
    WaitStart,
    Wait,
    Retry,
}

/// Pool of `josh-proxy` processes, one per workspace.
pub struct JoshPool {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for JoshPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoshPool")
            .field("cfg", &self.inner.cfg)
            .field("workers", &self.inner.state.lock().unwrap().workers.len())
            .finish_non_exhaustive()
    }
}

impl JoshPool {
    /// Configured from the environment, using the real disk probe. Must be called inside a
    /// tokio runtime (spawns background tasks).
    pub fn from_env(maintenance: Arc<PackMaintenance>) -> Result<Self> {
        Self::from_config(PoolConfig::from_env()?, maintenance)
    }

    /// Configured from an explicit [`PoolConfig`], using the real disk probe. Must be called
    /// inside a tokio runtime (spawns background tasks).
    pub fn from_config(cfg: PoolConfig, maintenance: Arc<PackMaintenance>) -> Result<Self> {
        tracing::info!(
            max_workers = cfg.max_workers,
            cache_dir = %cfg.cache_dir.display(),
            idle_secs = cfg.idle.as_secs(),
            base_port = cfg.base_port,
            remote = %cfg.remote,
            require_auth = cfg.require_auth,
            "josh-proxy pool configured"
        );
        Self::new(cfg, maintenance, Arc::new(StatvfsDisk))
    }

    pub fn new(
        cfg: PoolConfig,
        maintenance: Arc<PackMaintenance>,
        disk: Arc<dyn DiskProbe>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&cfg.cache_dir)
            .with_context(|| format!("creating {}", cfg.cache_dir.display()))?;
        let _ = std::fs::set_permissions(&cfg.cache_dir, std::fs::Permissions::from_mode(0o700));
        startup_scan(&cfg.cache_dir);
        let (version, _) = watch::channel(0);
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                workers: HashMap::new(),
                slots: vec![Slot::Free; cfg.max_workers],
                next_port: 0,
                deleting: HashSet::new(),
            }),
            cfg,
            maintenance,
            disk,
            version,
            closing: AtomicBool::new(false),
            next_gen: AtomicU64::new(1),
        });
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(idle_loop(Arc::downgrade(&inner)));
            rt.spawn(disk_loop(Arc::downgrade(&inner)));
        }
        Ok(JoshPool { inner })
    }

    pub fn config(&self) -> &PoolConfig {
        &self.inner.cfg
    }

    /// Number of live `josh-proxy` processes (all phases).
    pub fn running(&self) -> usize {
        self.inner.state.lock().unwrap().workers.len()
    }

    /// One pass of the idle-shutdown task.
    pub async fn stop_idle(&self) -> usize {
        self.inner.stop_idle().await
    }

    /// One pass of the disk cleanup task. Returns the deleted workspace IDs.
    pub async fn cleanup_disk(&self) -> Vec<String> {
        self.inner.cleanup_disk().await
    }
}

/// On startup: remove leftover `.trash-*` directories, warn on any directory whose name is not a
/// valid workspace identifier.
fn startup_scan(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if name.starts_with(TRASH_PREFIX) {
            if let Err(err) = remove_any(&e.path()) {
                tracing::warn!(%name, "failed to remove leftover cleanup directory: {err}");
            }
        } else if is_dir && !valid_tenant_id(&name) {
            tracing::warn!(%name, "ignoring directory in josh cache: invalid workspace name");
        }
    }
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Port usable by a new `josh-proxy`: nothing listens on it locally, and it can be bound on all
/// interfaces.
fn port_free(port: u16) -> bool {
    let local = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&local, Duration::from_millis(200)).is_ok() {
        return false;
    }
    bind_without_listening(port).is_ok()
}

/// Never listens, unlike `std::net::TcpListener::bind`: a process forked meanwhile by another
/// thread briefly inherits the socket, and a listening one would answer the readiness probe before
/// `josh-proxy` has started. `SO_REUSEADDR` is what `TcpListener::bind` sets too.
fn bind_without_listening(port: u16) -> std::io::Result<tokio::net::TcpSocket> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind(SocketAddr::from(([0, 0, 0, 0], port)))?;
    Ok(socket)
}

fn signal_group(pgid: i32, sig: i32) {
    if pgid > 1 {
        // SAFETY: sending a signal to a process group created by this pool.
        unsafe {
            libc::killpg(pgid, sig);
        }
    }
}

/// Stop a process group: SIGTERM, wait for `grace`, then SIGKILL.
async fn terminate(pgid: Option<i32>, exited: Option<watch::Receiver<bool>>, grace: Duration) {
    let Some(pgid) = pgid else { return };
    signal_group(pgid, libc::SIGTERM);
    let wait = |mut rx: watch::Receiver<bool>, d: Duration| async move {
        tokio::time::timeout(d, rx.wait_for(|e| *e)).await.is_ok()
    };
    let stopped = match exited.clone() {
        Some(rx) => wait(rx, grace).await,
        None => false,
    };
    if !stopped {
        signal_group(pgid, libc::SIGKILL);
        if let Some(rx) = exited {
            wait(rx, Duration::from_secs(5)).await;
        }
    } else {
        // The group leader exited: stop any remaining children (git) as well.
        signal_group(pgid, libc::SIGKILL);
    }
}

impl Inner {
    fn bump(&self) {
        self.version.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.cfg.cache_dir.join(id)
    }

    /// Decision under lock, non-blocking.
    /// Next free port in the range, rotating from the last assigned port; never one used by a
    /// worker currently tracked by the pool.
    fn pick_port(&self, st: &mut State) -> Option<u16> {
        let span = self.cfg.port_span.max(1);
        for k in 0..span {
            let offset = (st.next_port + k) % span;
            let port = self.cfg.base_port.saturating_add(offset);
            if st.workers.values().any(|w| w.port == port) || !port_free(port) {
                continue;
            }
            st.next_port = (offset + 1) % span;
            return Some(port);
        }
        None
    }

    fn decide(&self, id: &str, dir: &Path) -> Result<Action, JoshError> {
        let mut st = self.state.lock().unwrap();
        if st.deleting.contains(id) {
            return Ok(Action::Wait);
        }
        if let Some(w) = st.workers.get_mut(id) {
            return Ok(match w.phase {
                Phase::Ready => {
                    let dead = w.exited.as_ref().is_some_and(|rx| *rx.borrow());
                    if dead {
                        let slot = w.slot;
                        st.workers.remove(id);
                        st.slots[slot] = Slot::Free;
                        drop(st);
                        self.bump();
                        return Ok(Action::Retry);
                    }
                    if w.hardening.load(Ordering::SeqCst) == JOSH_UNSAFE {
                        return Err(JoshError::Unavailable("unhardened josh-proxy".into()));
                    }
                    w.in_use += 1;
                    w.last_used = Instant::now();
                    Action::Got {
                        gen: w.gen,
                        port: w.port,
                        hardening: w.hardening.clone(),
                    }
                }
                Phase::Starting => Action::WaitStart,
                Phase::Stopping => Action::Wait,
            });
        }
        // New workspace with no directory yet: refused above the critical threshold.
        if !dir.exists() {
            match self.disk.used_pct(&self.cfg.cache_dir) {
                Ok(p) if p >= self.cfg.disk_critical_pct => {
                    tracing::error!(
                        workspace = %id,
                        used_pct = p,
                        "ALERT disk: critical threshold reached, refusing new workspace"
                    );
                    return Err(JoshError::Unavailable(format!(
                        "josh cache disk full ({p}%)"
                    )));
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("unable to measure disk usage: {e}"),
            }
        }
        let now = Instant::now();
        for i in 0..st.slots.len() {
            let usable = match st.slots[i] {
                Slot::Free => true,
                Slot::Blocked(until) => now >= until,
                Slot::Used => false,
            };
            if !usable {
                continue;
            }
            let Some(port) = self.pick_port(&mut st) else {
                tracing::error!(
                    base_port = self.cfg.base_port,
                    span = self.cfg.port_span,
                    slot = i,
                    "ALERT josh pool: no free port in range, sidelining slot"
                );
                st.slots[i] = Slot::Blocked(now + BLOCKED_SLOT);
                continue;
            };
            let gen = self.next_gen.fetch_add(1, Ordering::SeqCst);
            st.slots[i] = Slot::Used;
            st.workers.insert(
                id.to_string(),
                Worker {
                    gen,
                    slot: i,
                    port,
                    phase: Phase::Starting,
                    in_use: 0,
                    last_used: now,
                    hardening: Arc::new(AtomicU8::new(JOSH_UNKNOWN)),
                    pgid: None,
                    exited: None,
                },
            );
            return Ok(Action::Spawn { gen, port });
        }
        // No free slot: evict the least recently used idle worker.
        let victim = st
            .workers
            .iter()
            .filter(|(_, w)| w.phase == Phase::Ready && w.in_use == 0)
            .min_by_key(|(_, w)| w.last_used)
            .map(|(k, _)| k.clone());
        if let Some(v) = victim {
            st.workers.get_mut(&v).unwrap().phase = Phase::Stopping;
            return Ok(Action::Evict(v));
        }
        Ok(Action::Wait)
    }

    fn fail_start(&self, id: &str, gen: u64) {
        let mut st = self.state.lock().unwrap();
        if let Some(w) = st.workers.get(id) {
            if w.gen == gen {
                let slot = w.slot;
                st.workers.remove(id);
                st.slots[slot] = Slot::Free;
            }
        }
        drop(st);
        self.bump();
    }

    /// Spawn a process (outside any global lock). On success, the process is `Ready` with one
    /// counted lease.
    async fn spawn(
        self: &Arc<Self>,
        id: &str,
        dir: &Path,
        gen: u64,
        port: u16,
    ) -> Result<Arc<AtomicU8>, String> {
        let prepared = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
            let marker = dir.join(LAST_USED_FILE);
            if !marker.exists() {
                std::fs::write(&marker, unix_now().to_string())?;
            }
            Ok(())
        })();
        if let Err(e) = prepared {
            self.fail_start(id, gen);
            return Err(format!("directory {}: {e}", dir.display()));
        }
        let mut child = match josh_command(&self.cfg, dir, port).spawn() {
            Ok(c) => c,
            Err(e) => {
                self.fail_start(id, gen);
                tracing::error!(workspace = %id, "failed to spawn josh-proxy: {e}");
                return Err(format!("failed to spawn josh-proxy: {e}"));
            }
        };
        let pgid = child.id().map(|p| p as i32);
        let (tx, rx) = watch::channel(false);
        {
            let mut st = self.state.lock().unwrap();
            if let Some(w) = st.workers.get_mut(id).filter(|w| w.gen == gen) {
                w.pgid = pgid;
                w.exited = Some(rx.clone());
            }
        }
        // Process watcher: record exit and free the slot if it stops on its own.
        let weak = Arc::downgrade(self);
        let wid = id.to_string();
        tokio::spawn(async move {
            let status = child.wait().await;
            let _ = tx.send(true);
            if let Some(inner) = weak.upgrade() {
                inner.on_exit(&wid, gen, status.ok());
            }
        });
        let deadline = Instant::now() + self.cfg.spawn_timeout;
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        loop {
            if *rx.borrow() {
                self.fail_start(id, gen);
                return Err("josh-proxy exited during startup".into());
            }
            let ok = tokio::net::TcpStream::connect(addr).await.is_ok();
            if ok {
                break;
            }
            if Instant::now() >= deadline {
                terminate(pgid, Some(rx), Duration::from_secs(1)).await;
                self.fail_start(id, gen);
                tracing::error!(workspace = %id, port, "josh-proxy did not become ready in time");
                return Err("josh-proxy did not become ready in time".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let hardening = {
            let mut st = self.state.lock().unwrap();
            match st.workers.get_mut(id).filter(|w| w.gen == gen) {
                Some(w) => {
                    w.phase = Phase::Ready;
                    w.in_use += 1;
                    w.last_used = Instant::now();
                    Some(w.hardening.clone())
                }
                None => None,
            }
        };
        self.bump();
        match hardening {
            Some(h) => {
                tracing::info!(workspace = %id, port, pid = pgid.unwrap_or(0), "josh-proxy started");
                Ok(h)
            }
            None => Err("josh-proxy stopped during startup".into()),
        }
    }

    fn on_exit(&self, id: &str, gen: u64, status: Option<std::process::ExitStatus>) {
        let mut st = self.state.lock().unwrap();
        let Some(w) = st.workers.get(id).filter(|w| w.gen == gen) else {
            return;
        };
        if w.phase == Phase::Stopping {
            return;
        }
        let slot = w.slot;
        let phase = w.phase;
        st.workers.remove(id);
        st.slots[slot] = Slot::Free;
        drop(st);
        if phase == Phase::Ready && !self.closing.load(Ordering::SeqCst) {
            tracing::warn!(workspace = %id, ?status, "josh-proxy exited unexpectedly");
        }
        self.bump();
    }

    /// End of a lease: decrement counter, record last-used timestamp (in memory and on disk).
    fn release(&self, id: &str, gen: u64) {
        {
            let mut st = self.state.lock().unwrap();
            if let Some(w) = st.workers.get_mut(id).filter(|w| w.gen == gen) {
                w.in_use = w.in_use.saturating_sub(1);
                w.last_used = Instant::now();
            }
        }
        let marker = self.dir(id).join(LAST_USED_FILE);
        if marker.parent().is_some_and(Path::exists) {
            let _ = std::fs::write(marker, unix_now().to_string());
        }
        self.bump();
    }

    /// Stop a process already in `Stopping` phase (no leases): acquire maintenance exclusivity,
    /// signal the group, wait, force kill. The directory remains on disk.
    async fn stop(self: &Arc<Self>, id: &str, reason: &str) {
        let _ex = self.maintenance.exclusive(id).await;
        let (pgid, exited, gen) = {
            let st = self.state.lock().unwrap();
            match st.workers.get(id) {
                Some(w) if w.phase == Phase::Stopping => (w.pgid, w.exited.clone(), w.gen),
                _ => return,
            }
        };
        terminate(pgid, exited, self.cfg.stop_grace).await;
        {
            let mut st = self.state.lock().unwrap();
            if let Some(w) = st.workers.get(id).filter(|w| w.gen == gen) {
                let slot = w.slot;
                st.workers.remove(id);
                st.slots[slot] = Slot::Free;
            }
        }
        self.bump();
        tracing::info!(workspace = %id, reason, "josh-proxy stopped");
    }

    /// Transition an idle ready process to `Stopping`. Returns true if it must be stopped.
    fn mark_stopping(&self, id: &str, only_idle_for: Option<Duration>) -> bool {
        let mut st = self.state.lock().unwrap();
        match st.workers.get_mut(id) {
            Some(w)
                if w.phase == Phase::Ready
                    && w.in_use == 0
                    && only_idle_for.is_none_or(|d| w.last_used.elapsed() >= d) =>
            {
                w.phase = Phase::Stopping;
                true
            }
            _ => false,
        }
    }

    async fn stop_idle(self: &Arc<Self>) -> usize {
        let ids: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.workers.keys().cloned().collect()
        };
        let mut n = 0;
        for id in ids {
            if self.mark_stopping(&id, Some(self.cfg.idle)) {
                self.stop(&id, "idle").await;
                n += 1;
            }
        }
        n
    }

    /// Stop a worker before an external cache purge. A lease is never interrupted: the worker
    /// is marked stopping only once its lease count reaches zero.
    async fn purge_worker(self: &Arc<Self>, id: &str, remove_dir: bool) -> Result<(), String> {
        if !valid_tenant_id(id) {
            return Err("invalid workspace identifier".into());
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let idle = {
                let st = self.state.lock().unwrap();
                st.workers
                    .get(id)
                    .map(|w| w.phase != Phase::Starting && w.in_use == 0)
                    .unwrap_or(true)
            };
            if idle {
                break;
            }
            if Instant::now() >= deadline {
                return Err("workspace has an active josh lease".into());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if remove_dir {
            self.state.lock().unwrap().deleting.insert(id.to_string());
        }
        let stopping = self.mark_stopping(id, None)
            || self
                .state
                .lock()
                .unwrap()
                .workers
                .get(id)
                .is_some_and(|worker| worker.phase == Phase::Stopping);
        if stopping {
            self.stop(id, "cache purge").await;
        }
        if !remove_dir {
            return Ok(());
        }
        let root = self.cfg.cache_dir.clone();
        let source = root.join(id);
        let trash = root.join(format!("{TRASH_PREFIX}{id}-{}", unix_now()));
        let result = {
            let _exclusive = self.maintenance.exclusive(id).await;
            match std::fs::rename(&source, &trash) {
                Ok(()) => remove_any(&trash).map_err(|e| e.to_string()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        };
        self.maintenance.forget(id);
        self.state.lock().unwrap().deleting.remove(id);
        self.bump();
        result
    }

    /// Disk cleanup: above the high threshold, delete directories from least recently used to
    /// most recently used down to the low threshold. Never deletes a directory in use.
    async fn cleanup_disk(self: &Arc<Self>) -> Vec<String> {
        let root = self.cfg.cache_dir.clone();
        let mut removed = vec![];
        let mut pct = match self.disk.used_pct(&root) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("unable to measure disk usage: {e}");
                return removed;
            }
        };
        if pct < self.cfg.disk_high_pct {
            return removed;
        }
        tracing::warn!(
            used_pct = pct,
            "josh cache disk above high threshold: cleaning up"
        );
        let mut dirs: Vec<(SystemTime, String)> = std::fs::read_dir(&root)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if !valid_tenant_id(&name) {
                            return None;
                        }
                        let p = e.path();
                        let t = std::fs::metadata(p.join(LAST_USED_FILE))
                            .or_else(|_| std::fs::metadata(&p))
                            .and_then(|m| m.modified())
                            .unwrap_or(UNIX_EPOCH);
                        Some((t, name))
                    })
                    .collect()
            })
            .unwrap_or_default();
        dirs.sort();
        for (_, id) in dirs {
            if pct < self.cfg.disk_low_pct {
                break;
            }
            // Reservation: no active lease, no startup in progress.
            let had_worker = {
                let mut st = self.state.lock().unwrap();
                let busy = st.workers.get(&id).map(|w| (w.phase, w.in_use));
                match busy {
                    Some((Phase::Ready, 0)) => {
                        st.workers.get_mut(&id).unwrap().phase = Phase::Stopping;
                        st.deleting.insert(id.clone());
                        true
                    }
                    Some(_) => continue,
                    None => {
                        st.deleting.insert(id.clone());
                        false
                    }
                }
            };
            if had_worker {
                self.stop(&id, "disk cleanup").await;
            }
            let trash = root.join(format!("{TRASH_PREFIX}{id}-{}", unix_now()));
            let renamed = {
                let _ex = self.maintenance.exclusive(&id).await;
                std::fs::rename(root.join(&id), &trash)
            };
            self.maintenance.forget(&id);
            self.state.lock().unwrap().deleting.remove(&id);
            self.bump();
            match renamed {
                Ok(()) => {
                    let t = trash.clone();
                    let r = tokio::task::spawn_blocking(move || remove_any(&t)).await;
                    if !matches!(r, Ok(Ok(()))) {
                        tracing::warn!(trash = %trash.display(), "incomplete deletion, will resume on next startup");
                    }
                    tracing::info!(workspace = %id, "josh cache deleted (disk cleanup)");
                    removed.push(id);
                }
                Err(e) => tracing::warn!(workspace = %id, "rename failed: {e}"),
            }
            pct = match self.disk.used_pct(&root) {
                Ok(p) => p,
                Err(_) => break,
            };
        }
        removed
    }

    async fn shutdown(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let victims: Vec<(String, Option<i32>, Option<watch::Receiver<bool>>)> = {
            let mut st = self.state.lock().unwrap();
            st.workers
                .iter_mut()
                .map(|(id, w)| {
                    w.phase = Phase::Stopping;
                    (id.clone(), w.pgid, w.exited.clone())
                })
                .collect()
        };
        let grace = self.cfg.stop_grace;
        let mut tasks = vec![];
        for (_, pgid, exited) in &victims {
            tasks.push(terminate(*pgid, exited.clone(), grace));
        }
        for t in tasks {
            t.await;
        }
        {
            let mut st = self.state.lock().unwrap();
            st.workers.clear();
            st.slots.iter_mut().for_each(|s| *s = Slot::Free);
        }
        self.bump();
        if !victims.is_empty() {
            tracing::info!(count = victims.len(), "josh-proxy pool stopped");
        }
    }
}

async fn idle_loop(weak: Weak<Inner>) {
    loop {
        let every = match weak.upgrade() {
            Some(i) => i.cfg.idle_check,
            None => return,
        };
        tokio::time::sleep(every).await;
        let Some(inner) = weak.upgrade() else { return };
        if inner.closing.load(Ordering::SeqCst) {
            return;
        }
        inner.stop_idle().await;
    }
}

async fn disk_loop(weak: Weak<Inner>) {
    loop {
        let every = match weak.upgrade() {
            Some(i) => i.cfg.disk_check,
            None => return,
        };
        tokio::time::sleep(every).await;
        let Some(inner) = weak.upgrade() else { return };
        if inner.closing.load(Ordering::SeqCst) {
            return;
        }
        inner.cleanup_disk().await;
    }
}

/// Counted lease while alive; released on drop (including on early failure).
struct Held {
    inner: Arc<Inner>,
    id: String,
    gen: u64,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.inner.release(&self.id, self.gen);
    }
}

impl JoshRuntime for JoshPool {
    fn name(&self) -> &'static str {
        "pool"
    }

    async fn lease(&self, tenant: &TenantContext, op: JoshOp) -> Result<JoshLease, JoshError> {
        let inner = &self.inner;
        let id = tenant.id.as_str();
        if !valid_tenant_id(id) {
            return Err(JoshError::Unavailable(
                "invalid workspace identifier".into(),
            ));
        }
        if inner.closing.load(Ordering::SeqCst) {
            return Err(JoshError::Unavailable("shutting down".into()));
        }
        let dir = inner.dir(id);
        let deadline = tokio::time::Instant::now() + inner.cfg.acquire_timeout;
        let (gen, port, hardening) = loop {
            let mut rx = inner.version.subscribe();
            match inner.decide(id, &dir)? {
                Action::Got {
                    gen,
                    port,
                    hardening,
                } => break (gen, port, hardening),
                Action::Spawn { gen, port } => match inner.spawn(id, &dir, gen, port).await {
                    Ok(h) => break (gen, port, h),
                    Err(e) => return Err(JoshError::Unavailable(e)),
                },
                Action::Evict(victim) => {
                    inner.stop(&victim, "slot evicted").await;
                }
                Action::Retry => {}
                Action::WaitStart => {
                    // Single startup per workspace: wait for it to finish.
                    let limit = inner.cfg.spawn_timeout + Duration::from_secs(5);
                    if tokio::time::timeout(limit, rx.changed()).await.is_err() {
                        return Err(JoshError::Unavailable("josh startup timed out".into()));
                    }
                }
                Action::Wait => {
                    if tokio::time::timeout_at(deadline, rx.changed())
                        .await
                        .is_err()
                    {
                        tracing::warn!(workspace = %id, "josh pool saturated");
                        return Err(JoshError::Busy);
                    }
                }
            }
        };
        let held = Held {
            inner: inner.clone(),
            id: id.to_string(),
            gen,
        };
        let guard = match inner.maintenance.enter(id, &dir, op).await {
            Ok(g) => g,
            Err(_) => return Err(JoshError::Busy),
        };
        Ok(
            JoshLease::new(format!("http://127.0.0.1:{port}"), hardening)
                .with_op(guard)
                .on_release(Box::new(move || drop(held))),
        )
    }

    /// Ready: root directory writable, binary executable, disk below critical threshold.
    /// No process needs to be running.
    async fn is_ready(&self) -> bool {
        let cfg = &self.inner.cfg;
        if self.inner.closing.load(Ordering::SeqCst) {
            return false;
        }
        if !writable(&cfg.cache_dir) {
            tracing::warn!(cache_dir = %cfg.cache_dir.display(), "josh cache directory is not writable");
            return false;
        }
        let exec = std::fs::metadata(&cfg.proxy_bin)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
        if !exec {
            tracing::warn!(bin = %cfg.proxy_bin.display(), "JOSH_PROXY_BIN is not executable");
            return false;
        }
        match self.inner.disk.used_pct(&cfg.cache_dir) {
            Ok(p) if p >= cfg.disk_critical_pct => {
                tracing::warn!(used_pct = p, "josh cache disk at critical threshold");
                false
            }
            Ok(_) => true,
            Err(_) => false,
        }
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }

    async fn purge_repo(&self, tenant_id: &str, _repo: &str) -> Result<(), String> {
        self.inner.purge_worker(tenant_id, false).await
    }

    async fn purge_tenant(&self, tenant_id: &str) -> Result<(), String> {
        self.inner.purge_worker(tenant_id, true).await
    }
}

fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid C string.
    unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

#[cfg(test)]
mod tests;
