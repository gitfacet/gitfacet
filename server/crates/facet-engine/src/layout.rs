//! Private on-disk layout for main and materialized facet repositories.
use crate::EngineError;
use gitacl_core::{valid_tenant_id, RepoPath, TenantContext};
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
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(ioerr)?;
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
    pub fn new(main: &MainRepository) -> Result<Self, EngineError> {
        let path = main.root().join("facets.git");
        private(&path)?;
        if !path.join("HEAD").exists() {
            run_git(&path, &["init", "--bare"])?;
        }
        let alt = path.join("objects/info/alternates");
        std::fs::create_dir_all(alt.parent().unwrap()).map_err(ioerr)?;
        std::fs::write(&alt, b"../../main.git/objects\n").map_err(ioerr)?;
        for (k, v) in [
            ("receive.denyCurrentBranch", "ignore"),
            ("uploadpack.allowAnySHA1InWant", "false"),
            ("uploadpack.allowReachableSHA1InWant", "false"),
            ("uploadpack.allowTipSHA1InWant", "false"),
            ("uploadpack.allowFilter", "true"),
        ] {
            run_git(&path, &["config", k, v])?;
        }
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
