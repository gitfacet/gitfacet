//! Private on-disk layout for main and materialized facet repositories.
use crate::EngineError;
use gitacl_core::{valid_tenant_id, RepoPath, TenantContext};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::{Mutex, Notify};

fn ioerr(_: impl std::fmt::Debug) -> EngineError {
    EngineError::Internal
}
fn private(path: &Path) -> Result<(), EngineError> {
    gitacl_core::private_dir(path).map_err(ioerr)
}
fn run_git(dir: &Path, args: &[&str]) -> Result<(), EngineError> {
    let status = crate::git_command()
        .arg("--git-dir")
        .arg(dir)
        .args(args)
        .status()
        .map_err(ioerr)?;
    if status.success() {
        Ok(())
    } else {
        Err(EngineError::Internal)
    }
}

const FACET_SETTINGS: [(&str, &str); 6] = [
    ("receive.denyCurrentBranch", "ignore"),
    ("gc.auto", "0"),
    ("uploadpack.allowAnySHA1InWant", "false"),
    ("uploadpack.allowReachableSHA1InWant", "false"),
    ("uploadpack.allowTipSHA1InWant", "false"),
    ("uploadpack.allowFilter", "false"),
];

fn missing_settings(path: &Path) -> Result<Vec<(&'static str, &'static str)>, EngineError> {
    let output = crate::git_command()
        .arg("--git-dir")
        .arg(path)
        .args(["config", "--list", "--local", "--null"])
        .output()
        .map_err(ioerr)?;
    if !output.status.success() {
        return Err(EngineError::Internal);
    }
    // NUL framing keeps multiline values separate. Git uses the last occurrence of a key.
    let mut present = [false; FACET_SETTINGS.len()];
    for record in output.stdout.split(|&byte| byte == 0) {
        let mut fields = record.splitn(2, |&byte| byte == b'\n');
        let key = fields.next().unwrap_or_default();
        if let Some(index) = FACET_SETTINGS
            .iter()
            .position(|(name, _)| key.eq_ignore_ascii_case(name.as_bytes()))
        {
            present[index] = fields.next() == Some(FACET_SETTINGS[index].1.as_bytes());
        }
    }
    Ok(FACET_SETTINGS
        .into_iter()
        .zip(present)
        .filter_map(|(pair, set)| (!set).then_some(pair))
        .collect())
}

fn alternates_match(path: &Path, content: &[u8]) -> Result<bool, EngineError> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes == content),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(EngineError::Internal),
    }
}

fn configure_facet_repository(path: &Path, content: &[u8]) -> Result<(), EngineError> {
    private(path)?;
    let head = path.join("HEAD");
    let info = path.join("objects/info");
    let alternates = info.join("alternates");
    if head.exists()
        && alternates_match(&alternates, content)?
        && missing_settings(path)?.is_empty()
    {
        return Ok(());
    }

    // Only initialization and repairs need serialization. Recheck under the process lock
    // because another opener may have finished the work while we waited.
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(path.join("facet-init.lock"))
        .map_err(ioerr)?;
    lock.lock().map_err(ioerr)?;
    if !head.exists() {
        run_git(path, &["init", "--bare"])?;
    }
    if !alternates_match(&alternates, content)? {
        fs::create_dir_all(&info).map_err(ioerr)?;
        let temporary = info.join("facet-init-alternates.tmp");
        // A crash can leave a temporary file from the previous lock holder.
        if let Err(err) = fs::remove_file(&temporary) {
            if err.kind() != ErrorKind::NotFound {
                return Err(EngineError::Internal);
            }
        }
        let mut file = fs::File::create_new(&temporary).map_err(ioerr)?;
        file.write_all(content).map_err(ioerr)?;
        drop(file);
        fs::rename(&temporary, &alternates).map_err(ioerr)?;
    }
    for (key, value) in missing_settings(path)? {
        run_git(path, &["config", "--replace-all", key, value])?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct ReaderGuard {
    readers: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}
impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.readers.fetch_sub(1, Ordering::AcqRel);
        self.notify.notify_waiters();
    }
}

pub struct MainRepository {
    root: PathBuf,
    tenant: String,
    repo: String,
    path: PathBuf,
    pub push_lock: Arc<Mutex<()>>,
    pub fetch_lock: Arc<Mutex<()>>,
    writer_lock: Arc<tokio::sync::RwLock<()>>,
    maintenance_lease: Arc<Mutex<()>>,
    readers: Arc<AtomicUsize>,
    reader_notify: Arc<Notify>,
    pub(crate) eviction_lock: Arc<std::sync::Mutex<()>>,
}
impl std::fmt::Debug for MainRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MainRepository")
            .field("path", &self.path)
            .finish()
    }
}
impl MainRepository {
    /// Open an already initialized bare repository, primarily for offline tools and benchmarks.
    pub fn from_existing(path: impl Into<PathBuf>) -> Result<Self, EngineError> {
        let path = path.into();
        if !path.join("HEAD").exists() {
            return Err(EngineError::Unavailable);
        }
        let root = path.parent().ok_or(EngineError::Internal)?.to_path_buf();
        Ok(Self {
            root,
            tenant: "existing".to_string(),
            repo: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("repo")
                .to_string(),
            path,
            push_lock: Arc::new(Mutex::new(())),
            fetch_lock: Arc::new(Mutex::new(())),
            writer_lock: Default::default(),
            maintenance_lease: Default::default(),
            readers: Arc::new(AtomicUsize::new(0)),
            reader_notify: Arc::new(Notify::new()),
            eviction_lock: Arc::new(std::sync::Mutex::new(())),
        })
    }
    pub fn new(
        cache_root: impl Into<PathBuf>,
        tenant: &str,
        repo: &str,
    ) -> Result<Self, EngineError> {
        if !valid_tenant_id(tenant) {
            return Err(EngineError::Internal);
        };
        let rp = RepoPath::parse(repo).ok_or(EngineError::Internal)?;
        let mut base = cache_root.into().join(tenant);
        private(&base)?;
        for segment in rp.as_str().split('/') {
            base.push(segment);
            private(&base)?;
        }
        let path = base.join("main.git");
        private(&path)?;
        if !path.join("HEAD").exists() {
            run_git(&path, &["init", "--bare"])?;
        }
        Ok(Self {
            root: base,
            tenant: tenant.to_string(),
            repo: repo.to_string(),
            path,
            push_lock: Arc::new(Mutex::new(())),
            fetch_lock: Arc::new(Mutex::new(())),
            writer_lock: Default::default(),
            maintenance_lease: Default::default(),
            readers: Arc::new(AtomicUsize::new(0)),
            reader_notify: Arc::new(Notify::new()),
            eviction_lock: Arc::new(std::sync::Mutex::new(())),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn open(&self) -> Result<gix::Repository, EngineError> {
        gix::open(&self.path).map_err(|_| EngineError::Internal)
    }
    pub fn reader_guard(&self) -> ReaderGuard {
        let _gate = self.eviction_lock.lock().expect("eviction lock poisoned");
        self.readers.fetch_add(1, Ordering::AcqRel);
        ReaderGuard {
            readers: self.readers.clone(),
            notify: self.reader_notify.clone(),
        }
    }
    pub fn active_readers(&self) -> usize {
        self.readers.load(Ordering::Acquire)
    }
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
    pub fn repo(&self) -> &str {
        &self.repo
    }
}

pub struct FacetRepository {
    path: PathBuf,
    readers: Arc<AtomicUsize>,
    pub(crate) reader_notify: Arc<Notify>,
    pub writer_lock: Arc<tokio::sync::RwLock<()>>,
    pub(crate) namespace_locks: [Arc<Mutex<()>>; 256],
    pub(crate) cold_walk: crate::project::ColdWalk,
    pub(crate) active_rules:
        std::sync::Mutex<std::collections::HashMap<(gitacl_core::Sha256, gitacl_core::Oid), usize>>,
    pub(crate) valid_mappings: crate::mapping::ValidRoots,
    pub(crate) eviction_lock: Arc<std::sync::Mutex<()>>,
    pub(crate) maintenance_lease: Arc<tokio::sync::Mutex<()>>,
    #[cfg(test)]
    pub(crate) maintenance_program: std::sync::OnceLock<PathBuf>,
    #[cfg(test)]
    pub(crate) before_delete: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}
impl std::fmt::Debug for FacetRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FacetRepository")
            .field("path", &self.path)
            .finish()
    }
}
impl FacetRepository {
    pub(crate) fn maintenance_git(&self) -> &Path {
        #[cfg(test)]
        if let Some(program) = self.maintenance_program.get() {
            return program;
        }
        Path::new("git")
    }

    /// Open or initialize a facet repository next to an existing main repository.
    pub fn from_existing(
        main: &MainRepository,
        path: impl Into<PathBuf>,
    ) -> Result<Self, EngineError> {
        let path = path.into();
        let content = format!("{}\n", main.path().join("objects").display());
        Self::open_or_init(main, path, content.as_bytes())
    }
    pub fn new(main: &MainRepository) -> Result<Self, EngineError> {
        // Git resolves the alternate relative to facets.git/objects.
        Self::open_or_init(
            main,
            main.root().join("facets.git"),
            b"../../main.git/objects\n",
        )
    }
    fn open_or_init(
        main: &MainRepository,
        path: PathBuf,
        content: &[u8],
    ) -> Result<Self, EngineError> {
        configure_facet_repository(&path, content)?;
        Ok(Self {
            path,
            readers: main.readers.clone(),
            reader_notify: main.reader_notify.clone(),
            writer_lock: main.writer_lock.clone(),
            namespace_locks: std::array::from_fn(|_| Default::default()),
            active_rules: Default::default(),
            valid_mappings: Default::default(),
            cold_walk: Default::default(),
            eviction_lock: main.eviction_lock.clone(),
            maintenance_lease: main.maintenance_lease.clone(),
            #[cfg(test)]
            maintenance_program: Default::default(),
            #[cfg(test)]
            before_delete: Default::default(),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn open(&self) -> Result<gix::Repository, EngineError> {
        gix::open(&self.path).map_err(|_| EngineError::Internal)
    }
    pub fn reader_guard(&self) -> ReaderGuard {
        let _gate = self.eviction_lock.lock().expect("eviction lock poisoned");
        self.readers.fetch_add(1, Ordering::AcqRel);
        ReaderGuard {
            readers: self.readers.clone(),
            notify: self.reader_notify.clone(),
        }
    }
    pub fn active_readers(&self) -> usize {
        self.readers.load(Ordering::Acquire)
    }
}

/// Compute a repository directory without creating it. Callers use this for purge operations.
pub(crate) fn safe_repository_root(
    cache_root: &Path,
    tenant: &str,
    repo: &str,
) -> Result<PathBuf, EngineError> {
    if !valid_tenant_id(tenant) || RepoPath::parse(repo).is_none() {
        return Err(EngineError::Internal);
    }
    let mut path = cache_root.join(tenant);
    if let Ok(metadata) = fs::symlink_metadata(cache_root) {
        if metadata.file_type().is_symlink() {
            return Err(EngineError::Internal);
        }
    }
    for segment in repo.split('/') {
        path.push(segment);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if metadata.file_type().is_symlink() {
                return Err(EngineError::Internal);
            }
        }
    }
    Ok(path)
}

/// Compute a workspace directory without following symlinks. Tenant purges remove this whole
/// directory after every repository purge has completed.
pub(crate) fn safe_tenant_root(cache_root: &Path, tenant: &str) -> Result<PathBuf, EngineError> {
    if !valid_tenant_id(tenant) {
        return Err(EngineError::Internal);
    }
    if let Ok(metadata) = fs::symlink_metadata(cache_root) {
        if metadata.file_type().is_symlink() {
            return Err(EngineError::Internal);
        }
    }
    let path = cache_root.join(tenant);
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_symlink() {
            return Err(EngineError::Internal);
        }
    }
    Ok(path)
}

pub fn repositories(
    cache_root: impl Into<PathBuf>,
    tenant: &TenantContext,
) -> Result<(MainRepository, FacetRepository), EngineError> {
    let main = MainRepository::new(cache_root, &tenant.id, &tenant.repo)?;
    let facet = FacetRepository::new(&main)?;
    Ok((main, facet))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_facet_openers_initialize_once_and_repair_stale_settings() {
        let dir = tempfile::tempdir().unwrap();
        let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
        let path = main.root().join("facets.git");
        let open_together = || {
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        start.wait();
                        FacetRepository::new(&main).unwrap();
                    });
                }
            });
            assert!(missing_settings(&path).unwrap().is_empty());
            assert_eq!(
                fs::read(path.join("objects/info/alternates")).unwrap(),
                b"../../main.git/objects\n"
            );
        };
        open_together();
        run_git(
            &path,
            &["config", "--add", "uploadpack.allowAnySHA1InWant", "true"],
        )
        .unwrap();
        run_git(&path, &["config", "gc.auto", "1"]).unwrap();
        fs::write(path.join("objects/info/alternates"), b"stale\n").unwrap();
        open_together();
    }

    #[test]
    fn reopening_configured_facets_leaves_alternates_and_config_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
        for existing in [false, true] {
            let open = || {
                if existing {
                    FacetRepository::from_existing(&main, dir.path().join("custom.git")).unwrap()
                } else {
                    FacetRepository::new(&main).unwrap()
                }
            };
            let facets = open();
            let alternates = facets.path().join("objects/info/alternates");
            let config = facets.path().join("config");
            let stamp = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(60);
            for file in [&alternates, &config] {
                fs::File::open(file).unwrap().set_modified(stamp).unwrap();
            }
            let _lock = fs::File::create_new(facets.path().join("config.lock")).unwrap();
            open();
            for file in [&alternates, &config] {
                assert_eq!(fs::metadata(file).unwrap().modified().unwrap(), stamp);
            }
        }
    }
}
