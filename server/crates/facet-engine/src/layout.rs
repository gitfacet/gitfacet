//! Private on-disk layout for main and materialized facet repositories.
use crate::EngineError;
use gitacl_core::{valid_tenant_id, RepoPath, TenantContext};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::Mutex;

fn ioerr(_: impl std::fmt::Debug) -> EngineError {
    EngineError::Internal
}
fn private(path: &Path) -> Result<(), EngineError> {
    std::fs::create_dir_all(path).map_err(ioerr)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path).map_err(ioerr)?.permissions().mode() & 0o7777 != 0o700 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(ioerr)?;
        }
    }
    Ok(())
}
fn run_git(dir: &Path, args: &[&str]) -> Result<(), EngineError> {
    let status = Command::new("git")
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
    let output = Command::new("git")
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
}
impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.readers.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct MainRepository {
    root: PathBuf,
    tenant: String,
    repo: String,
    path: PathBuf,
    pub push_lock: Arc<Mutex<()>>,
    pub fetch_lock: Arc<Mutex<()>>,
    readers: Arc<AtomicUsize>,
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
            readers: Arc::new(AtomicUsize::new(0)),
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
        let base = cache_root.into().join(tenant).join(rp.as_str());
        private(&base)?;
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
            readers: Arc::new(AtomicUsize::new(0)),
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
        self.readers.fetch_add(1, Ordering::AcqRel);
        ReaderGuard {
            readers: self.readers.clone(),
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
    pub writer_lock: Arc<Mutex<()>>,
}
impl std::fmt::Debug for FacetRepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FacetRepository")
            .field("path", &self.path)
            .finish()
    }
}
impl FacetRepository {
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
            writer_lock: Arc::new(Mutex::new(())),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn open(&self) -> Result<gix::Repository, EngineError> {
        gix::open(&self.path).map_err(|_| EngineError::Internal)
    }
    pub fn reader_guard(&self) -> ReaderGuard {
        self.readers.fetch_add(1, Ordering::AcqRel);
        ReaderGuard {
            readers: self.readers.clone(),
        }
    }
    pub fn active_readers(&self) -> usize {
        self.readers.load(Ordering::Acquire)
    }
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
