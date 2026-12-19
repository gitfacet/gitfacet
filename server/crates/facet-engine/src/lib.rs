//! Native Git materialized facet engine.

pub mod commit;
mod error;
pub mod fanout;
pub mod freshness;
pub mod layout;
pub mod maintenance;
pub mod mapping;
pub mod periods_codec;
pub mod policy_store;
pub mod project;
pub mod read;
pub mod refs;
pub mod replay;
pub mod singleflight;
pub mod sync;
pub mod tree;
pub mod types;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

pub use error::EngineError;
pub use gitacl_core::{
    Checkpoint, EngineHealth, FacetKey, FacetPeriods, FanoutOutcome, FanoutRequest, FanoutTarget,
    FreshnessDecision, FreshnessRequest, MainSync, NeverServeReason, ObjectFormat, Oid, PeriodRule,
    ProjectOutcome, ProjectRequest, ProjectionMode, ReplayCommitInput, ReplayOutcome,
    ReplayRequest, Sha256,
};
pub use project::{classify_event, EventClass};

pub(crate) fn git_command() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

pub(crate) fn main_repo_intact(path: &std::path::Path) -> bool {
    path.join("HEAD").exists()
}

pub(crate) fn facet_repo_intact(path: &std::path::Path) -> bool {
    path.join("HEAD").exists() && path.join("objects/info/alternates").exists()
}

/// Runtime budgets and storage settings for [`FacetEngine`].
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub cache_root: PathBuf,
    pub max_history_commits: usize,
    pub max_rule_bytes: usize,
    pub max_periods: usize,
    pub max_rebuild_wall_time: Duration,
    pub sync_budget: Duration,
    pub ancestry_max_commits: usize,
    pub ancestry_max_bytes: usize,
    pub disk_reserve_ratio: f64,
    pub fanout_concurrency: usize,
    pub proactive_max_k: Option<usize>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            cache_root: PathBuf::from("/cache"),
            max_history_commits: 250_000,
            max_rule_bytes: 64 * 1024,
            max_periods: 5_000,
            max_rebuild_wall_time: Duration::from_secs(300),
            sync_budget: Duration::from_secs(30),
            ancestry_max_commits: 100,
            ancestry_max_bytes: 50 * 1024 * 1024,
            disk_reserve_ratio: 0.40,
            fanout_concurrency: 8,
            proactive_max_k: None,
        }
    }
}

/// Engine handle. Projection internals are added in later implementation waves.
#[derive(Clone, Debug)]
pub struct FacetEngine {
    pub config: EngineConfig,
    gate: freshness::FreshnessGate,
    flights: singleflight::Singleflight,
    fanout: fanout::FanoutIndex,
    pub(crate) repositories: Arc<std::sync::Mutex<RepositoryMap>>,
    pending_evictions: Arc<std::sync::Mutex<RepositoryMap>>,
    pending_tenant_evictions: Arc<std::sync::Mutex<HashSet<String>>>,
    active_drains: Arc<std::sync::Mutex<HashSet<String>>>,
    registered_periods: Arc<AsyncMutex<HashMap<(FacetKey, String), FacetPeriods>>>,
    repository_gates: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    tenant_gates: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
}

pub(crate) type RepositoryPair = (Arc<layout::MainRepository>, Arc<layout::FacetRepository>);
pub(crate) type RepositoryMap = HashMap<String, RepositoryPair>;

impl FacetEngine {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config,
            gate: freshness::FreshnessGate::new(),
            flights: singleflight::Singleflight::new(),
            fanout: fanout::FanoutIndex::new(),
            repositories: Arc::new(Mutex::new(HashMap::new())),
            pending_evictions: Arc::new(Mutex::new(HashMap::new())),
            pending_tenant_evictions: Arc::new(Mutex::new(HashSet::new())),
            active_drains: Arc::new(Mutex::new(HashSet::new())),
            registered_periods: Arc::new(AsyncMutex::new(HashMap::new())),
            repository_gates: Arc::new(Mutex::new(HashMap::new())),
            tenant_gates: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    fn repository_gate(&self, key: &str) -> Arc<AsyncMutex<()>> {
        let mut gates = self
            .repository_gates
            .lock()
            .expect("repository gate map poisoned");
        gates
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn tenant_gate(&self, tenant: &str) -> Arc<AsyncMutex<()>> {
        let mut gates = self.tenant_gates.lock().expect("tenant gate map poisoned");
        gates
            .entry(tenant.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    async fn register_facet_periods(&self, key: &FacetKey, branch: &str, periods: &FacetPeriods) {
        self.registered_periods
            .lock()
            .await
            .insert((key.clone(), branch.to_string()), periods.clone());
        let prefixes = periods
            .rules
            .iter()
            .flat_map(|rule| rule.include_dirs.iter().chain(rule.include_files.iter()))
            .map(|path| path.trim_end_matches('/').to_string())
            .collect::<Vec<_>>();
        self.fanout.register(key, branch, prefixes);
    }

    async fn repositories(
        &self,
        key: &gitacl_core::RepoKey,
    ) -> Result<(Arc<layout::MainRepository>, Arc<layout::FacetRepository>), EngineError> {
        let tenant = key
            .as_str()
            .split_once('\0')
            .map(|(tenant, _)| tenant)
            .ok_or(EngineError::Internal)?;
        let tenant_gate = self.tenant_gate(tenant);
        let _tenant_gate = tenant_gate.lock().await;
        let key_string = key.as_str().to_string();
        let gate = self.repository_gate(&key_string);
        let _gate = gate.lock().await;
        self.repositories_locked(key).await
    }

    async fn repositories_locked(
        &self,
        key: &gitacl_core::RepoKey,
    ) -> Result<(Arc<layout::MainRepository>, Arc<layout::FacetRepository>), EngineError> {
        let key_string = key.as_str().to_string();
        let (tenant, repo) = key.as_str().split_once('\0').ok_or(EngineError::Internal)?;
        self.pending_tenant_evictions
            .lock()
            .expect("pending tenant map poisoned")
            .remove(tenant);
        if self.try_evict_pending_repo_locked(tenant, repo)? {
            self.evict_memory(&key_string, false).await;
        }
        let cached_main = {
            let repos = self.repositories.lock().expect("repository map poisoned");
            if let Some((main, facet)) = repos.get(&key_string) {
                let main_ok = main_repo_intact(main.path());
                let facet_ok = facet_repo_intact(facet.path());
                if main_ok && facet_ok {
                    return Ok((main.clone(), facet.clone()));
                }
                main_ok.then(|| main.clone())
            } else {
                None
            }
        };
        let (main, facet) = if let Some(main) = cached_main {
            let facet = Arc::new(layout::FacetRepository::new(&main)?);
            (main, facet)
        } else {
            let (tenant, repo) = key.as_str().split_once('\0').ok_or(EngineError::Internal)?;
            let (main, facet) = layout::repositories(
                &self.config.cache_root,
                &gitacl_core::TenantContext {
                    id: tenant.to_string(),
                    repo: repo.to_string(),
                    branch: "main".to_string(),
                },
            )?;
            (Arc::new(main), Arc::new(facet))
        };
        // Validate persisted facet metadata before exposing the pair. Corrupt namespaces are
        // removed by the validator and are therefore never handed to request-time readers.
        let _ = refs::scan_and_validate_namespaces(
            main.path(),
            facet.path(),
            self.config.max_periods,
            self.config.max_rule_bytes,
        )?;
        let found = (main, facet);
        self.hydrate_persisted_fanout(key, &found.1).await?;
        self.repositories
            .lock()
            .expect("repository map poisoned")
            .insert(key_string, found.clone());
        Ok(found)
    }

    fn existing_repositories(
        &self,
        key: &gitacl_core::RepoKey,
    ) -> Result<(Arc<layout::MainRepository>, Arc<layout::FacetRepository>), EngineError> {
        let key_string = key.as_str().to_string();
        let found = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .get(&key_string)
            .cloned()
            .ok_or(EngineError::Unavailable)?;
        if !main_repo_intact(found.0.path()) || !facet_repo_intact(found.1.path()) {
            return Err(EngineError::Unavailable);
        }
        Ok(found)
    }

    fn try_existing_reader_guard(
        &self,
        key: &gitacl_core::RepoKey,
    ) -> Result<Option<layout::ReaderGuard>, EngineError> {
        let key_string = key.as_str().to_string();
        let found = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .get(&key_string)
            .cloned();
        let Some((main, facets)) = found else {
            return Ok(None);
        };
        if !main_repo_intact(main.path()) || !facet_repo_intact(facets.path()) {
            return Ok(None);
        }
        let guard = facets.reader_guard();
        if !self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .contains_key(&key_string)
        {
            drop(guard);
            return Err(EngineError::Busy);
        }
        Ok(Some(guard))
    }

    async fn hydrate_persisted_fanout(
        &self,
        repo_key: &gitacl_core::RepoKey,
        facets: &layout::FacetRepository,
    ) -> Result<(), EngineError> {
        let output = crate::git_command()
            .arg("--git-dir")
            .arg(facets.path())
            .args(["for-each-ref", "--format=%(refname)", "refs/facets-meta"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .map_err(|_| EngineError::Internal)?;
        if !output.status.success() {
            return Err(EngineError::Internal);
        }
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some(hash_text) = line.strip_prefix("refs/facets-meta/") else {
                continue;
            };
            let Some(hash_text) = hash_text.split('/').next() else {
                continue;
            };
            let Ok(hash) = gitacl_core::Sha256::from_hex(hash_text) else {
                continue;
            };
            let Some(periods_oid) = refs::ref_oid(facets.path(), &refs::periods_ref(&hash))? else {
                continue;
            };
            let periods = {
                let repo = facets.open()?;
                let blob = repo
                    .find_blob(gix::ObjectId::from_bytes_or_panic(periods_oid.as_bytes()))
                    .map_err(|_| EngineError::CorruptMetadata)?;
                periods_codec::decode_and_verify(
                    &blob.data,
                    hash,
                    self.config.max_periods,
                    self.config.max_rule_bytes,
                )?
            };
            let branch_prefix = format!("refs/facets-meta/{hash}/upstream/");
            let branches = crate::git_command()
                .arg("--git-dir")
                .arg(facets.path())
                .args(["for-each-ref", "--format=%(refname)", &branch_prefix])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .map_err(|_| EngineError::Internal)?;
            for name in String::from_utf8_lossy(&branches.stdout).lines() {
                let Some(branch) = name.strip_prefix(&branch_prefix) else {
                    continue;
                };
                let key = FacetKey {
                    repo: repo_key.clone(),
                    filter_hash: hash,
                };
                self.register_facet_periods(&key, branch, &periods).await;
            }
        }
        Ok(())
    }

    /// Creates a policy store backed by this engine's repository registry. Both components then
    /// use the same main repository fetch lock and reader counter for every repository.
    pub fn policy_store(
        &self,
        upstream_base: Option<String>,
        sync_options: sync::SyncOptions,
    ) -> policy_store::NativePolicyStore {
        policy_store::NativePolicyStore::from_shared(
            self.config.cache_root.clone(),
            self.repositories.clone(),
            upstream_base,
            sync_options,
        )
    }

    fn main_repository_only(
        &self,
        key: &gitacl_core::RepoKey,
    ) -> Result<Arc<layout::MainRepository>, EngineError> {
        let key_string = key.as_str().to_string();
        let (tenant, repo) = key.as_str().split_once('\0').ok_or(EngineError::Internal)?;
        if self
            .pending_evictions
            .lock()
            .expect("pending eviction map poisoned")
            .contains_key(&key_string)
        {
            let gate = self.repository_gate(&key_string);
            let Ok(_gate) = gate.try_lock() else {
                return Err(EngineError::Busy);
            };
            let _ = self.try_evict_pending_repo_locked(tenant, repo)?;
        }
        self.pending_tenant_evictions
            .lock()
            .expect("pending tenant map poisoned")
            .remove(tenant);
        if let Some((main, _)) = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .get(&key_string)
            .cloned()
        {
            if main_repo_intact(main.path()) {
                return Ok(main);
            }
        }
        Ok(Arc::new(layout::MainRepository::new(
            &self.config.cache_root,
            tenant,
            repo,
        )?))
    }

    /// Attempts a non-blocking eviction for one repository queued in `pending_evictions`.
    /// Must be called only while holding `repository_gate` for `tenant_id\0repository`.
    fn try_evict_pending_repo_locked(
        &self,
        tenant_id: &str,
        repository: &str,
    ) -> Result<bool, EngineError> {
        let key = format!("{tenant_id}\0{repository}");
        let pair = self
            .pending_evictions
            .lock()
            .expect("pending eviction map poisoned")
            .get(&key)
            .cloned();
        let Some((main, facets)) = pair else {
            return Ok(false);
        };
        {
            let Ok(_fetch) = main.fetch_lock.try_lock() else {
                return Err(EngineError::Busy);
            };
            let Ok(_push) = main.push_lock.try_lock() else {
                return Err(EngineError::Busy);
            };
            let Ok(_writer) = facets.writer_lock.try_lock() else {
                return Err(EngineError::Busy);
            };
            let _eviction = main.eviction_lock.lock().expect("eviction lock poisoned");
            if main.active_readers() != 0 {
                return Err(EngineError::Busy);
            }
            layout::safe_repository_root(&self.config.cache_root, tenant_id, repository)
                .and_then(|root| remove_repository_tree(&root))?;
        }
        self.pending_evictions
            .lock()
            .expect("pending eviction map poisoned")
            .remove(&key);
        Ok(true)
    }

    fn spawn_pending_eviction_drain(&self, tenant_id: String, repository: String) {
        struct DrainGuard {
            active: Arc<Mutex<HashSet<String>>>,
            key: String,
        }
        impl Drop for DrainGuard {
            fn drop(&mut self) {
                self.active
                    .lock()
                    .expect("active drain map poisoned")
                    .remove(&self.key);
            }
        }

        let key = format!("{tenant_id}\0{repository}");
        {
            let mut active = self
                .active_drains
                .lock()
                .expect("active drain map poisoned");
            if !active.insert(key.clone()) {
                return;
            }
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.active_drains
                .lock()
                .expect("active drain map poisoned")
                .remove(&key);
            return;
        };
        let engine = self.clone();
        let active_drains = self.active_drains.clone();
        handle.spawn(async move {
            let _guard = DrainGuard {
                active: active_drains,
                key: key.clone(),
            };
            let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
            let mut delay = Duration::from_millis(20);
            loop {
                let outcome = {
                    let tenant_gate = engine.tenant_gate(&tenant_id);
                    let _tenant_gate = tenant_gate.lock().await;
                    let gate = engine.repository_gate(&key);
                    let _gate = gate.lock().await;
                    let res = engine.try_evict_pending_repo_locked(&tenant_id, &repository);
                    if let Ok(evicted) = res {
                        if evicted {
                            engine.evict_memory(&key, false).await;
                        }
                        if engine
                            .pending_tenant_evictions
                            .lock()
                            .expect("pending tenant map poisoned")
                            .contains(&tenant_id)
                        {
                            let prefix = format!("{tenant_id}\0");
                            let has_live = engine
                                .repositories
                                .lock()
                                .expect("repository map poisoned")
                                .keys()
                                .any(|k| k.starts_with(&prefix));
                            let has_pending = engine
                                .pending_evictions
                                .lock()
                                .expect("pending eviction map poisoned")
                                .keys()
                                .any(|k| k.starts_with(&prefix));
                            if !has_live && !has_pending {
                                engine
                                    .pending_tenant_evictions
                                    .lock()
                                    .expect("pending tenant map poisoned")
                                    .remove(&tenant_id);
                                let _ =
                                    layout::safe_tenant_root(&engine.config.cache_root, &tenant_id)
                                        .and_then(|root| remove_repository_tree(&root));
                                engine.evict_memory(&tenant_id, true).await;
                            }
                        }
                    }
                    res
                };
                match outcome {
                    Ok(_) => break,
                    Err(EngineError::Busy) => {
                        if tokio::time::Instant::now() >= deadline {
                            break;
                        }
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(Duration::from_millis(500));
                    }
                    Err(_) => break,
                }
            }
        });
    }

    /// Purge one repository. RAM eviction is completed even when active readers or writers make
    /// disk removal deferred, using `try_lock` so callers holding `push_lock` never deadlock.
    pub async fn purge_repo(&self, tenant_id: &str, repository: &str) -> Result<(), EngineError> {
        let tenant_gate = self.tenant_gate(tenant_id);
        let _tenant_gate = tenant_gate.lock().await;
        self.purge_repo_locked(tenant_id, repository).await
    }

    async fn purge_repo_locked(
        &self,
        tenant_id: &str,
        repository: &str,
    ) -> Result<(), EngineError> {
        let key = format!("{tenant_id}\0{repository}");
        let gate = self.repository_gate(&key);
        let _gate = gate.lock().await;
        let pair = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .remove(&key)
            .or_else(|| {
                self.pending_evictions
                    .lock()
                    .expect("pending eviction map poisoned")
                    .remove(&key)
            });
        let (disk_result, busy) = if let Some((main, facets)) = pair {
            let outcome = {
                let fetch = main.fetch_lock.try_lock();
                let push = main.push_lock.try_lock();
                let writer = facets.writer_lock.try_lock();
                match (fetch, push, writer) {
                    (Ok(_fetch), Ok(_push), Ok(_writer)) => {
                        let _eviction = main.eviction_lock.lock().expect("eviction lock poisoned");
                        if main.active_readers() != 0 {
                            None
                        } else {
                            Some(
                                layout::safe_repository_root(
                                    &self.config.cache_root,
                                    tenant_id,
                                    repository,
                                )
                                .and_then(|root| remove_repository_tree(&root)),
                            )
                        }
                    }
                    _ => None,
                }
            };
            if let Some(res) = outcome {
                (res, false)
            } else {
                self.pending_evictions
                    .lock()
                    .expect("pending eviction map poisoned")
                    .insert(key.clone(), (main, facets));
                (Err(EngineError::Busy), true)
            }
        } else {
            let res = layout::safe_repository_root(&self.config.cache_root, tenant_id, repository)
                .and_then(|root| remove_repository_tree(&root));
            (res, false)
        };
        self.evict_memory(&key, false).await;
        if busy {
            self.spawn_pending_eviction_drain(tenant_id.to_string(), repository.to_string());
        } else if disk_result.is_ok() {
            self.pending_evictions
                .lock()
                .expect("pending eviction map poisoned")
                .remove(&key);
        }
        disk_result
    }

    /// Purge all repositories belonging to one workspace and its tenant directory.
    pub async fn purge_tenant(&self, tenant_id: &str) -> Result<(), EngineError> {
        if !gitacl_core::valid_tenant_id(tenant_id) {
            return Err(EngineError::Internal);
        }
        let tenant_gate = self.tenant_gate(tenant_id);
        let _tenant_gate = tenant_gate.lock().await;
        let keys = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .keys()
            .filter(|key| key.starts_with(&format!("{tenant_id}\0")))
            .cloned()
            .collect::<Vec<_>>();
        let pending_keys = self
            .pending_evictions
            .lock()
            .expect("pending eviction map poisoned")
            .keys()
            .filter(|key| key.starts_with(&format!("{tenant_id}\0")))
            .cloned()
            .collect::<Vec<_>>();
        let mut keys = keys;
        keys.extend(pending_keys);
        keys.sort();
        keys.dedup();
        let mut first_error = None;
        for key in &keys {
            let (_, repository) = key.split_once('\0').ok_or(EngineError::Internal)?;
            if let Err(error) = self.purge_repo_locked(tenant_id, repository).await {
                first_error.get_or_insert(error);
            }
        }
        let remove_result = if first_error.is_some() {
            self.pending_tenant_evictions
                .lock()
                .expect("pending tenant map poisoned")
                .insert(tenant_id.to_string());
            Err(EngineError::Busy)
        } else {
            self.pending_tenant_evictions
                .lock()
                .expect("pending tenant map poisoned")
                .remove(tenant_id);
            layout::safe_tenant_root(&self.config.cache_root, tenant_id)
                .and_then(|root| remove_repository_tree(&root))
        };
        self.evict_memory(tenant_id, true).await;
        match first_error {
            Some(error) => Err(error),
            None => remove_result,
        }
    }

    async fn evict_memory(&self, value: &str, tenant: bool) {
        let prefix = format!("{value}\0");
        self.registered_periods.lock().await.retain(|(key, _), _| {
            if tenant {
                !key.repo.as_str().starts_with(&prefix)
            } else {
                key.repo.as_str() != value
            }
        });
        self.fanout.unregister_repo(value, tenant);
        self.gate.purge(value, tenant);
        self.flights.purge(value, tenant).await;
    }
}

fn remove_repository_tree(root: &std::path::Path) -> Result<(), EngineError> {
    let metadata = match std::fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(EngineError::Internal),
    };
    if metadata.file_type().is_symlink() {
        return Err(EngineError::Internal);
    }
    std::fs::remove_dir_all(root).map_err(|_| EngineError::Internal)
}

impl gitacl_core::FacetStore for FacetEngine {
    fn main_repo_path(
        &self,
        repo: &gitacl_core::RepoKey,
    ) -> impl std::future::Future<Output = Result<std::path::PathBuf, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        async move { Ok(this.repositories(&repo).await?.0.path().to_path_buf()) }
    }

    fn facets_repo_path(
        &self,
        repo: &gitacl_core::RepoKey,
    ) -> impl std::future::Future<Output = Result<std::path::PathBuf, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        async move { Ok(this.repositories(&repo).await?.1.path().to_path_buf()) }
    }

    fn acquire_reader_guard(
        &self,
        repo: &gitacl_core::RepoKey,
    ) -> impl std::future::Future<Output = Result<Arc<dyn Send + Sync>, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        async move {
            let tenant = repo
                .as_str()
                .split_once('\0')
                .map(|(tenant, _)| tenant)
                .ok_or(EngineError::Internal)?;
            let tenant_gate = this.tenant_gate(tenant);
            let _tenant_gate = tenant_gate.lock().await;
            let gate = this.repository_gate(repo.as_str());
            let _gate = gate.lock().await;
            let (_, facets) = this.repositories_locked(&repo).await?;
            Ok(Arc::new(facets.reader_guard()) as Arc<dyn Send + Sync>)
        }
    }

    fn read_tree(
        &self,
        repo: &gitacl_core::RepoKey,
        facet_commit: Oid,
    ) -> impl std::future::Future<Output = Result<gitacl_core::FacetTree, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        async move {
            let (_, facets) = this.repositories(&repo).await?;
            read::tree(facets.path(), facet_commit)
        }
    }

    fn read_blob(
        &self,
        repo: &gitacl_core::RepoKey,
        facet_commit: Oid,
        path: &str,
    ) -> impl std::future::Future<Output = Result<Option<gitacl_core::FacetBlob>, EngineError>> + Send
    {
        let this = self.clone();
        let repo = repo.clone();
        let path = path.to_string();
        async move {
            let (_, facets) = this.repositories(&repo).await?;
            read::blob(facets.path(), facet_commit, &path)
        }
    }

    fn read_f2m(
        &self,
        key: &FacetKey,
        facet_commit: Oid,
    ) -> impl std::future::Future<Output = Result<Option<Oid>, EngineError>> + Send {
        let this = self.clone();
        let key = key.clone();
        async move {
            let (_, facets) = this.repositories(&key.repo).await?;
            let Some(root) = refs::ref_oid(facets.path(), &refs::f2m_ref(&key.filter_hash))? else {
                return Ok(None);
            };
            mapping::lookup_f2m(facets.path(), root, facet_commit)
        }
    }

    fn registered_facets(
        &self,
        repo: &gitacl_core::RepoKey,
    ) -> impl std::future::Future<Output = Result<Vec<(FacetKey, String)>, EngineError>> + Send
    {
        let this = self.clone();
        let repo = repo.clone();
        async move {
            let registered = this.registered_periods.lock().await;
            Ok(registered
                .keys()
                .filter(|(key, _)| key.repo == repo)
                .cloned()
                .collect())
        }
    }

    fn main_head(
        &self,
        repo: &gitacl_core::RepoKey,
        branch: &str,
    ) -> impl std::future::Future<Output = Result<Oid, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        let branch = branch.to_string();
        async move {
            let (main, _) = this.repositories(&repo).await?;
            sync::main_head(&main, &branch)
        }
    }
    fn facet_ref(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl std::future::Future<Output = Result<Option<Oid>, EngineError>> + Send {
        let this = self.clone();
        let key = key.clone();
        let branch = branch.to_string();
        async move {
            let (_, facets) = this.repositories(&key.repo).await?;
            refs::ref_oid(facets.path(), &refs::branch_ref(&key.filter_hash, &branch))
        }
    }
    fn project_facet(
        &self,
        request: ProjectRequest,
    ) -> impl std::future::Future<Output = Result<ProjectOutcome, EngineError>> + Send {
        let this = self.clone();
        async move {
            let (main, facets) = this.repositories(&request.key.repo).await?;
            this.register_facet_periods(&request.key, &request.branch, &request.periods)
                .await;
            let key = singleflight::SingleflightKey {
                repo: request.key.repo.clone(),
                filter_hash: request.key.filter_hash,
                branch: request.branch.clone(),
            };
            let config = this.config.clone();
            let writer_lock = facets.writer_lock.clone();
            this.flights
                .run(key, move || async move {
                    let _writer = writer_lock.lock().await;
                    if request.mode == ProjectionMode::Incremental {
                        let current_upstream = refs::ref_oid(
                            facets.path(),
                            &refs::upstream_ref(&request.key.filter_hash, &request.branch),
                        )?;
                        let current_periods = refs::ref_oid(
                            facets.path(),
                            &refs::periods_ref(&request.key.filter_hash),
                        )?;
                        if current_upstream == Some(request.target_head)
                            && current_periods.is_some()
                        {
                            let facet_tip = refs::ref_oid(
                                facets.path(),
                                &refs::branch_ref(&request.key.filter_hash, &request.branch),
                            )?;
                            return Ok(ProjectOutcome {
                                facet_tip,
                                upstream_tip: request.target_head,
                                changed: false,
                                rebuilt: false,
                                is_empty: facet_tip.is_none(),
                                f2m: Vec::new(),
                                m2f: Vec::new(),
                            });
                        }
                    }
                    project::project_facet(&config, &main, &facets, request)
                })
                .await
        }
    }
    fn freshness(
        &self,
        request: FreshnessRequest,
    ) -> impl std::future::Future<Output = Result<FreshnessDecision, EngineError>> + Send {
        let this = self.clone();
        async move {
            let (main, facets) = this.repositories(&request.key.repo).await?;
            this.register_facet_periods(&request.key, &request.branch, &request.periods)
                .await;
            this.gate
                .check(main.path(), facets.path(), &request, &this.config)
        }
    }
    fn replay_onto_head(
        &self,
        request: ReplayRequest,
    ) -> impl std::future::Future<Output = Result<ReplayOutcome, EngineError>> + Send {
        let this = self.clone();
        async move {
            let (main, facets) = this.repositories(&request.key.repo).await?;
            replay::replay_onto_head(&this.config, &main, &facets, request)
        }
    }
    fn publish_push_and_fanout(
        &self,
        request: FanoutRequest,
    ) -> impl std::future::Future<Output = Result<FanoutOutcome, EngineError>> + Send {
        let this = self.clone();
        async move {
            if request.targets.is_empty() {
                return Ok(FanoutOutcome::default());
            }
            let old_head = None;
            let config = this.config.clone();
            let index = this.fanout.clone();
            let mut _readers = Vec::with_capacity(request.targets.len());
            for target in &request.targets {
                if let Some(guard) = this.try_existing_reader_guard(&target.key.repo)? {
                    _readers.push(guard);
                }
            }
            let first = request.targets.first().ok_or(EngineError::Unavailable)?;
            let main = this.main_repository_only(&first.key.repo)?;
            let registered = this.registered_periods.clone();
            let gate = this.gate.clone();
            let upstream_head = request.upstream_head;
            fanout::fanout(
                &index,
                &config,
                main.path(),
                old_head,
                request,
                move |target| {
                    let this = this.clone();
                    let registered = registered.clone();
                    let gate = gate.clone();
                    async move {
                        let (_main, facets) = match this.existing_repositories(&target.key.repo) {
                            Ok(pair) => pair,
                            Err(error) => {
                                gate.arm_branch_fence(&target.key, &target.branch, upstream_head);
                                return Err(error);
                            }
                        };
                        let periods = registered
                            .lock()
                            .await
                            .get(&(target.key.clone(), target.branch.clone()))
                            .cloned()
                            .or_else(|| {
                                let repo = gix::open(facets.path()).ok()?;
                                let periods_oid = refs::ref_oid(
                                    facets.path(),
                                    &refs::periods_ref(&target.key.filter_hash),
                                )
                                .ok()??;
                                let blob = repo
                                    .find_blob(gix::ObjectId::from_bytes_or_panic(
                                        periods_oid.as_bytes(),
                                    ))
                                    .ok()?;
                                periods_codec::decode_and_verify(
                                    &blob.data,
                                    target.key.filter_hash,
                                    this.config.max_periods,
                                    this.config.max_rule_bytes,
                                )
                                .ok()
                                .map(|mut periods| {
                                    periods.canonical_blob_oid = periods_oid;
                                    periods
                                })
                            })
                            .ok_or(EngineError::CorruptMetadata)?;
                        let stored_periods = refs::ref_oid(
                            facets.path(),
                            &refs::periods_ref(&target.key.filter_hash),
                        )?;
                        let stored_upstream = refs::ref_oid(
                            facets.path(),
                            &refs::upstream_ref(&target.key.filter_hash, &target.branch),
                        )?;
                        let stored_facet = refs::ref_oid(
                            facets.path(),
                            &refs::branch_ref(&target.key.filter_hash, &target.branch),
                        )?;
                        let checkpoint = stored_periods.zip(stored_upstream).map(
                            |(periods_blob_oid, last_upstream)| Checkpoint {
                                last_upstream,
                                facet_tip: stored_facet,
                                periods_blob_oid,
                                periods_hash: target.key.filter_hash,
                            },
                        );
                        let result = this
                            .project_facet(ProjectRequest {
                                key: target.key.clone(),
                                branch: target.branch.clone(),
                                target_head: upstream_head,
                                periods,
                                checkpoint,
                                mode: ProjectionMode::Incremental,
                            })
                            .await;
                        match result {
                            Ok(_) => {
                                gate.clear_branch_fence(&target.key, &target.branch);
                                Ok(())
                            }
                            Err(error) => {
                                gate.arm_branch_fence(&target.key, &target.branch, upstream_head);
                                Err(error)
                            }
                        }
                    }
                },
            )
            .await
        }
    }
    fn arm_revocation_fence(
        &self,
        key: &FacetKey,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let gate = self.gate.clone();
        let key = key.clone();
        async move {
            gate.arm_fence(&key);
            Ok(())
        }
    }
    fn clear_revocation_fence(
        &self,
        key: &FacetKey,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let gate = self.gate.clone();
        let key = key.clone();
        async move {
            gate.clear_fence(&key);
            Ok(())
        }
    }

    fn arm_branch_revocation_fence(
        &self,
        key: &FacetKey,
        branch: &str,
        revoked_at: Oid,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let gate = self.gate.clone();
        let key = key.clone();
        let branch = branch.to_string();
        async move {
            gate.arm_branch_fence(&key, &branch, revoked_at);
            Ok(())
        }
    }

    fn clear_branch_revocation_fence(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let gate = self.gate.clone();
        let key = key.clone();
        let branch = branch.to_string();
        async move {
            gate.clear_branch_fence(&key, &branch);
            Ok(())
        }
    }

    fn prune_facet_branch(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let this = self.clone();
        let key = key.clone();
        let branch = branch.to_string();
        async move {
            let (_, facets) = this.repositories(&key.repo).await?;
            let _writer = facets.writer_lock.lock().await;
            refs::prune_facet_branch(facets.path(), &key.filter_hash, &branch)
        }
    }
    fn health(
        &self,
    ) -> impl std::future::Future<Output = Result<EngineHealth, EngineError>> + Send {
        let this = self.clone();
        async move {
            let repos = this.repositories.lock().expect("repository map poisoned");
            let registered = repos
                .values()
                .map(|(main, facets)| (main.path().to_path_buf(), facets.path().to_path_buf()))
                .collect::<Vec<_>>();
            let active_readers = repos.values().map(|(main, _)| main.active_readers()).sum();
            let mut paths = registered.clone();
            let mut known = registered.into_iter().collect::<HashSet<_>>();
            for pair in maintenance::scan_repository_pairs(&this.config.cache_root) {
                if known.insert(pair.clone()) {
                    paths.push(pair);
                }
            }
            Ok(maintenance::measure_health_many(
                &this.config.cache_root,
                paths,
                this.config.disk_reserve_ratio,
                this.flights.queue_depth(),
                active_readers,
                this.gate.fenced_facets(),
            ))
        }
    }

    fn purge_repo(
        &self,
        tenant_id: &str,
        repository: &str,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let this = self.clone();
        let tenant_id = tenant_id.to_string();
        let repository = repository.to_string();
        async move { this.purge_repo(&tenant_id, &repository).await }
    }

    fn purge_tenant(
        &self,
        tenant_id: &str,
    ) -> impl std::future::Future<Output = Result<(), EngineError>> + Send {
        let this = self.clone();
        let tenant_id = tenant_id.to_string();
        async move { this.purge_tenant(&tenant_id).await }
    }
}

#[cfg(test)]
mod purge_tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn purge_during_active_push_lock_does_not_deadlock_and_drains_after_release() {
        let dir = tempdir().unwrap();
        let engine = FacetEngine::new(EngineConfig {
            cache_root: dir.path().join("cache"),
            ..Default::default()
        });
        let repo_key = gitacl_core::TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key();
        let (main, _) = engine.repositories(&repo_key).await.unwrap();
        let root =
            layout::safe_repository_root(&engine.config.cache_root, "tenant", "org/repo").unwrap();
        std::fs::write(root.join("sentinel"), b"stale").unwrap();

        let push_guard = main.push_lock.lock().await;
        let purge = tokio::time::timeout(
            Duration::from_secs(2),
            engine.purge_repo("tenant", "org/repo"),
        )
        .await
        .expect("purge_repo must not deadlock with active push_lock");
        assert_eq!(purge, Err(EngineError::Busy));

        let blocked_open =
            tokio::time::timeout(Duration::from_secs(2), engine.repositories(&repo_key))
                .await
                .expect("repositories must not deadlock behind purge while push_lock is held");
        assert!(matches!(blocked_open, Err(EngineError::Busy)));

        drop(push_guard);

        tokio::time::timeout(Duration::from_secs(2), async {
            while root.join("sentinel").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background drain must remove stale repository tree after push_lock drops");

        assert!(engine.repositories(&repo_key).await.is_ok());
        assert!(!root.join("sentinel").exists());
    }
}
