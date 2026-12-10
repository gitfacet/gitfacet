//! Module `josh-pool` : un processus `josh-proxy` par espace de travail actif (plan §3.2).
//! Implémente [`JoshRuntime`] sous le nom `pool`.
//!
//! - Lancement : `<JOSH_PROXY_BIN> --local <cache_dir>/<workspace_id> --remote <JOSH_REMOTE>
//!   --port <port> --gc --require-auth`, environnement vidé puis reconstruit
//!   (`PATH`, `HOME`, `RUST_LOG` et les réglages Git de durcissement), dans son propre groupe de
//!   processus.
//! - États d'un processus : `Démarrage → Prêt → Arrêt en cours → (emplacement libre)`.
//! - Ports : chaque lancement prend le port libre suivant de la plage
//!   `JOSH_POOL_BASE_PORT .. + PORT_SPAN`, en tournant. josh-proxy écoute sans SO_REUSEADDR :
//!   le port d'un josh arrêté reste inutilisable une minute (connexions en TIME_WAIT), il ne
//!   doit donc pas être repris aussitôt.
//! - Au plus `JOSH_POOL_MAX_WORKERS` processus ; au-delà, le plus anciennement utilisé sans bail
//!   est arrêté ; tous occupés : attente, puis [`JoshError::Busy`].
//! - Arrêt sur inactivité (`JOSH_POOL_IDLE_SECS`) : le dossier reste sur disque.
//! - Nettoyage du disque (seuils `JOSH_POOL_DISK_*_PCT`), mesure par [`DiskProbe`].
//! - Entretien des paquets par [`PackMaintenance`] : chaque bail prend une garde
//!   ([`PackMaintenance::enter`]) dont la destruction déclenche [`PackMaintenance::maintain`].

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

/// Fichier de date de dernier usage, dans le dossier de chaque espace de travail.
pub const LAST_USED_FILE: &str = ".gitfacet-last-used";
/// Préfixe des dossiers en cours de suppression.
pub const TRASH_PREFIX: &str = ".trash-";
/// Intervalle maximal de la tâche d'arrêt sur inactivité.
pub const IDLE_CHECK: Duration = Duration::from_secs(30);
/// Intervalle de la tâche de nettoyage du disque.
pub const DISK_CHECK: Duration = Duration::from_secs(60);
/// Taille de la plage de ports des josh-proxy (à partir de `JOSH_POOL_BASE_PORT`).
pub const PORT_SPAN: u16 = 64;
/// Durée de mise de côté d'un emplacement quand aucun port de la plage n'est libre.
pub const BLOCKED_SLOT: Duration = Duration::from_secs(60);
/// `PATH` de l'image josh si la passerelle n'en a pas.
pub const DEFAULT_PATH: &str =
    "/opt/git-install/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Réglages Git de durcissement passés à chaque josh-proxy (mêmes valeurs que
/// `dist/entrypoint.sh`). Les trois premiers sont ceux que la passerelle vérifie.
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
    /// `JOSH_POOL_MAX_WORKERS` (1 à 64, défaut 1).
    pub max_workers: usize,
    /// `JOSH_POOL_CACHE_DIR` (défaut `/cache/josh`).
    pub cache_dir: PathBuf,
    /// `JOSH_POOL_IDLE_SECS` (défaut 600).
    pub idle: Duration,
    /// `JOSH_POOL_BASE_PORT` (défaut 18000).
    pub base_port: u16,
    /// Nombre de ports de la plage, à partir de `base_port` ([`PORT_SPAN`]).
    pub port_span: u16,
    /// `JOSH_POOL_DISK_HIGH_PCT` (défaut 80).
    pub disk_high_pct: u8,
    /// `JOSH_POOL_DISK_LOW_PCT` (défaut 60).
    pub disk_low_pct: u8,
    /// `JOSH_POOL_DISK_CRITICAL_PCT` (défaut 95).
    pub disk_critical_pct: u8,
    /// `JOSH_POOL_SPAWN_TIMEOUT_SECS` (défaut 30).
    pub spawn_timeout: Duration,
    /// `JOSH_POOL_ACQUIRE_TIMEOUT_SECS` (défaut 20).
    pub acquire_timeout: Duration,
    /// `JOSH_POOL_STOP_GRACE_SECS` (défaut 10).
    pub stop_grace: Duration,
    /// `JOSH_PROXY_BIN` (défaut `/usr/bin/josh-proxy`).
    pub proxy_bin: PathBuf,
    /// `JOSH_REMOTE` (défaut `https://github.com`).
    pub remote: String,
    /// Intervalle de la tâche d'arrêt sur inactivité : 30 s, ou moins si `idle` est court
    /// (la moitié de `idle`, 1 s au moins).
    pub idle_check: Duration,
    /// Intervalle de la tâche de nettoyage du disque (60 s).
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
                        "configuration invalide : {name} doit valoir de {min} à {max} : {v:?}"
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
                "configuration invalide : seuils du disque incohérents (bas {low} < haut {high} ≤ \
                 critique {critical} attendu)"
            );
        }
        let idle = Duration::from_secs(num("JOSH_POOL_IDLE_SECS", 600, 1, 86_400 * 7)?);
        let remote = var("JOSH_REMOTE").unwrap_or(d.remote);
        let remote = remote.trim_end_matches('/').to_string();
        if !(remote.starts_with("https://") || remote.starts_with("http://"))
            || remote.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            bail!(
                "configuration invalide : JOSH_REMOTE doit être une adresse http(s) : {remote:?}"
            );
        }
        let cache_dir = var("JOSH_POOL_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or(d.cache_dir);
        if !cache_dir.is_absolute() {
            bail!("configuration invalide : JOSH_POOL_CACHE_DIR doit être un chemin absolu");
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
            idle_check: idle_check_for(idle),
            disk_check: DISK_CHECK,
        })
    }
}

/// Commande exacte d'un josh-proxy : arguments, environnement vidé puis reconstruit (aucun
/// secret), propre groupe de processus.
pub fn josh_command(cfg: &PoolConfig, dir: &Path, port: u16) -> Command {
    let mut c = Command::new(&cfg.proxy_bin);
    c.arg("--local")
        .arg(dir)
        .arg("--remote")
        .arg(&cfg.remote)
        .arg("--port")
        .arg(port.to_string())
        .arg("--gc")
        // La passerelle envoie toujours l'accès amont : toute requête sans identifiants est
        // refusée par josh (SEC-16), comme dans l'image OSS.
        .arg("--require-auth");
    c.env_clear();
    c.env(
        "PATH",
        std::env::var_os("PATH").unwrap_or_else(|| DEFAULT_PATH.into()),
    );
    c.env(
        "HOME",
        std::env::var_os("HOME").unwrap_or_else(|| "/home/git".into()),
    );
    // Sans RUST_LOG, josh-proxy journalise tout en TRACE.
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

// ------------------------------------------------------------------ disque

/// Mesure de l'occupation du volume qui porte le cache (interface interne, simulable).
pub trait DiskProbe: Send + Sync {
    /// Occupation en pourcentage (0 à 100) du volume qui porte `path`.
    fn used_pct(&self, path: &Path) -> std::io::Result<u8>;
}

/// Mesure réelle par `statvfs` (même calcul que `df`).
#[derive(Debug, Default, Clone, Copy)]
pub struct StatvfsDisk;

impl DiskProbe for StatvfsDisk {
    fn used_pct(&self, path: &Path) -> std::io::Result<u8> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        // SAFETY : `c` est une chaîne C valide, `st` une structure de sortie initialisée à zéro.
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

// ------------------------------------------------------------------ état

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
    /// Aucun port libre dans la plage : mis de côté jusqu'à cette date.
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
    /// Groupe de processus (= pid du josh-proxy).
    pgid: Option<i32>,
    exited: Option<watch::Receiver<bool>>,
}

struct State {
    workers: HashMap<String, Worker>,
    slots: Vec<Slot>,
    /// Prochain port essayé, en décalage depuis `base_port` (rotation sur la plage).
    next_port: u16,
    /// Espaces de travail dont le dossier est en cours de suppression.
    deleting: HashSet<String>,
}

struct Inner {
    cfg: PoolConfig,
    maintenance: Arc<PackMaintenance>,
    disk: Arc<dyn DiskProbe>,
    state: Mutex<State>,
    /// Incrémenté à chaque changement d'état (libération, démarrage, arrêt).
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

/// Réserve de processus josh-proxy, un par espace de travail.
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
    /// Configuration par l'environnement, disque réel. À appeler dans le moteur tokio (tâches
    /// de fond).
    pub fn from_env(maintenance: Arc<PackMaintenance>) -> Result<Self> {
        let cfg = PoolConfig::from_env()?;
        tracing::info!(
            max_workers = cfg.max_workers,
            cache_dir = %cfg.cache_dir.display(),
            idle_secs = cfg.idle.as_secs(),
            base_port = cfg.base_port,
            remote = %cfg.remote,
            "réserve de josh-proxy configurée"
        );
        Self::new(cfg, maintenance, Arc::new(StatvfsDisk))
    }

    pub fn new(
        cfg: PoolConfig,
        maintenance: Arc<PackMaintenance>,
        disk: Arc<dyn DiskProbe>,
    ) -> Result<Self> {
        std::fs::create_dir_all(&cfg.cache_dir)
            .with_context(|| format!("création de {}", cfg.cache_dir.display()))?;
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

    /// Nombre de processus josh-proxy vivants (tous états).
    pub fn running(&self) -> usize {
        self.inner.state.lock().unwrap().workers.len()
    }

    /// Un passage de la tâche d'arrêt sur inactivité.
    pub async fn stop_idle(&self) -> usize {
        self.inner.stop_idle().await
    }

    /// Un passage de la tâche de nettoyage du disque. Rend les espaces de travail supprimés.
    pub async fn cleanup_disk(&self) -> Vec<String> {
        self.inner.cleanup_disk().await
    }
}

/// Au démarrage : suppression des restes `.trash-*`, avertissement sur tout dossier dont le nom
/// n'est pas un identifiant d'espace de travail.
fn startup_scan(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if name.starts_with(TRASH_PREFIX) {
            if let Err(err) = remove_any(&e.path()) {
                tracing::warn!(%name, "suppression d'un reste de nettoyage impossible : {err}");
            }
        } else if is_dir && !valid_tenant_id(&name) {
            tracing::warn!(%name, "dossier ignoré dans le cache de josh : nom non conforme");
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

/// Port libre : personne n'y répond en local, et il peut être pris sur toutes les interfaces.
/// Port utilisable par un nouveau josh-proxy : personne n'y écoute, et une écoute sans
/// SO_REUSEADDR (comme celle de josh-proxy) y est possible, donc aucune connexion récente en
/// TIME_WAIT.
fn port_free(port: u16) -> bool {
    let local = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&local, Duration::from_millis(200)).is_ok() {
        return false;
    }
    std::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).is_ok()
}

fn signal_group(pgid: i32, sig: i32) {
    if pgid > 1 {
        // SAFETY : envoi d'un signal à un groupe de processus que la réserve a créé.
        unsafe {
            libc::killpg(pgid, sig);
        }
    }
}

/// Arrêt d'un groupe : SIGTERM, attente de `grace`, puis SIGKILL.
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
        // Le chef du groupe est sorti : ses enfants éventuels (git) aussi arrêtés.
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

    /// Décision sous verrou, sans attente.
    /// Port libre suivant de la plage, en tournant à partir du dernier port attribué ; jamais
    /// celui d'un josh connu de la réserve.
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
                        return Err(JoshError::Unavailable("josh-proxy non durci".into()));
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
        // Nouvel espace de travail sans dossier : refusé au-dessus du seuil critique.
        if !dir.exists() {
            match self.disk.used_pct(&self.cfg.cache_dir) {
                Ok(p) if p >= self.cfg.disk_critical_pct => {
                    tracing::error!(
                        workspace = %id,
                        used_pct = p,
                        "ALERTE disque : seuil critique atteint, nouvel espace de travail refusé"
                    );
                    return Err(JoshError::Unavailable(format!(
                        "disque du cache de josh plein ({p} %)"
                    )));
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("mesure du disque impossible : {e}"),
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
                    "ALERTE réserve josh : aucun port libre dans la plage, emplacement mis de côté"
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
        // Aucun emplacement : reprise du plus anciennement utilisé sans bail.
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

    /// Démarrage d'un processus (hors de tout verrou global). En cas de succès, le processus
    /// est `Prêt` avec un bail compté.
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
            return Err(format!("dossier {} : {e}", dir.display()));
        }
        let mut child = match josh_command(&self.cfg, dir, port).spawn() {
            Ok(c) => c,
            Err(e) => {
                self.fail_start(id, gen);
                tracing::error!(workspace = %id, "lancement de josh-proxy impossible : {e}");
                return Err(format!("lancement de josh-proxy impossible : {e}"));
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
        // Surveillance du processus : sortie notée, emplacement rendu s'il s'arrête de lui-même.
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
                return Err("josh-proxy s'est arrêté pendant son démarrage".into());
            }
            let ok = tokio::net::TcpStream::connect(addr).await.is_ok();
            if ok {
                break;
            }
            if Instant::now() >= deadline {
                terminate(pgid, Some(rx), Duration::from_secs(1)).await;
                self.fail_start(id, gen);
                tracing::error!(workspace = %id, port, "josh-proxy pas prêt dans le délai");
                return Err("josh-proxy pas prêt dans le délai".into());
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
                tracing::info!(workspace = %id, port, pid = pgid.unwrap_or(0), "josh-proxy démarré");
                Ok(h)
            }
            None => Err("josh-proxy arrêté pendant son démarrage".into()),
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
            tracing::warn!(workspace = %id, ?status, "josh-proxy s'est arrêté de lui-même");
        }
        self.bump();
    }

    /// Fin d'un bail : compteur décrémenté, date de dernier usage notée (mémoire et disque).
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

    /// Arrêt d'un processus déjà passé en `Arrêt en cours` (sans bail) : exclusivité de
    /// l'entretien, signal au groupe, attente, arrêt forcé. Le dossier reste sur disque.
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
        tracing::info!(workspace = %id, reason, "josh-proxy arrêté");
    }

    /// Passe en `Arrêt en cours` un processus prêt sans bail. Rend vrai s'il faut l'arrêter.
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
                self.stop(&id, "inactivité").await;
                n += 1;
            }
        }
        n
    }

    /// Nettoyage du disque : au-dessus du seuil haut, suppression des dossiers du plus
    /// anciennement utilisé au plus récent, jusqu'au seuil bas. Jamais un dossier en usage.
    async fn cleanup_disk(self: &Arc<Self>) -> Vec<String> {
        let root = self.cfg.cache_dir.clone();
        let mut removed = vec![];
        let mut pct = match self.disk.used_pct(&root) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("mesure du disque impossible : {e}");
                return removed;
            }
        };
        if pct < self.cfg.disk_high_pct {
            return removed;
        }
        tracing::warn!(
            used_pct = pct,
            "disque du cache de josh au-dessus du seuil haut : nettoyage"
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
            // Réservation : aucun bail, aucun démarrage en cours.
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
                self.stop(&id, "nettoyage du disque").await;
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
                        tracing::warn!(trash = %trash.display(), "suppression incomplète, reprise au prochain démarrage");
                    }
                    tracing::info!(workspace = %id, "cache de josh supprimé (nettoyage du disque)");
                    removed.push(id);
                }
                Err(e) => tracing::warn!(workspace = %id, "renommage impossible : {e}"),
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
            tracing::info!(count = victims.len(), "réserve de josh-proxy arrêtée");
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

/// Bail compté tant qu'il vit ; rendu à sa destruction (aussi en cas d'échec avant la fin).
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
                "identifiant d'espace de travail non conforme".into(),
            ));
        }
        if inner.closing.load(Ordering::SeqCst) {
            return Err(JoshError::Unavailable("arrêt en cours".into()));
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
                    inner.stop(&victim, "emplacement repris").await;
                }
                Action::Retry => {}
                Action::WaitStart => {
                    // Un seul démarrage par espace de travail : attendre sa fin.
                    let limit = inner.cfg.spawn_timeout + Duration::from_secs(5);
                    if tokio::time::timeout(limit, rx.changed()).await.is_err() {
                        return Err(JoshError::Unavailable("démarrage de josh trop long".into()));
                    }
                }
                Action::Wait => {
                    if tokio::time::timeout_at(deadline, rx.changed())
                        .await
                        .is_err()
                    {
                        tracing::warn!(workspace = %id, "réserve de josh saturée");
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

    /// Prêt : dossier racine accessible en écriture, binaire exécutable, disque sous le seuil
    /// critique. Aucun processus n'a besoin de tourner.
    async fn is_ready(&self) -> bool {
        let cfg = &self.inner.cfg;
        if self.inner.closing.load(Ordering::SeqCst) {
            return false;
        }
        if !writable(&cfg.cache_dir) {
            tracing::warn!(cache_dir = %cfg.cache_dir.display(), "cache de josh non accessible en écriture");
            return false;
        }
        let exec = std::fs::metadata(&cfg.proxy_bin)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
        if !exec {
            tracing::warn!(bin = %cfg.proxy_bin.display(), "JOSH_PROXY_BIN n'est pas exécutable");
            return false;
        }
        match self.inner.disk.used_pct(&cfg.cache_dir) {
            Ok(p) if p >= cfg.disk_critical_pct => {
                tracing::warn!(used_pct = p, "disque du cache de josh au seuil critique");
                false
            }
            Ok(_) => true,
            Err(_) => false,
        }
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY : `c` est une chaîne C valide.
    unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

#[cfg(test)]
mod tests;
