//! Native Git materialized facet engine.

mod bloom;
pub mod commit;
mod error;
pub mod fanout;
pub mod freshness;
pub mod layout;
pub mod maintenance;
#[cfg(all(test, unix))]
mod maintenance_tests;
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

use gitacl_core::log_id;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::sync::{watch, Mutex as AsyncMutex, Semaphore};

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
    pub max_simplify_edge_visits: usize,
    pub disk_reserve_ratio: f64,
    pub fanout_concurrency: usize,
    pub proactive_max_k: Option<usize>,
    pub maintenance_pack_threshold: usize,
    pub maintenance_loose_threshold: usize,
    pub maintenance_reader_wait: Duration,
    pub maintenance_command_timeout: Duration,
    pub maintenance_retry_delay: Duration,
    pub maintenance_debounce: Duration,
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
            max_simplify_edge_visits: 10_000_000,
            disk_reserve_ratio: 0.40,
            fanout_concurrency: 8,
            proactive_max_k: None,
            maintenance_pack_threshold: 50,
            maintenance_loose_threshold: 6700,
            maintenance_reader_wait: Duration::from_secs(30),
            maintenance_command_timeout: Duration::from_secs(120),
            maintenance_retry_delay: Duration::from_millis(100),
            maintenance_debounce: Duration::from_millis(100),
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
    maintenance_jobs: Arc<Mutex<HashMap<String, Arc<MaintenanceJob>>>>,
    maintenance_permit: Arc<Semaphore>,
    maintenance_stats: Arc<maintenance::MaintenanceStats>,
}

#[derive(Debug)]
struct MaintenanceJob {
    pending: AtomicBool,
    cancel: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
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
            maintenance_jobs: Arc::new(Mutex::new(HashMap::new())),
            maintenance_permit: Arc::new(Semaphore::new(1)),
            maintenance_stats: Arc::new(maintenance::MaintenanceStats::default()),
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn maintenance_stats(&self) -> maintenance::MaintenanceStatsSnapshot {
        self.maintenance_stats.snapshot()
    }

    pub fn maintenance_stats_handle(&self) -> Arc<maintenance::MaintenanceStats> {
        self.maintenance_stats.clone()
    }

    fn schedule_maintenance(&self, key: String, facets: Arc<layout::FacetRepository>) {
        let job = {
            let mut jobs = self
                .maintenance_jobs
                .lock()
                .expect("maintenance map poisoned");
            if let Some(job) = jobs.get(&key).filter(|job| !*job.cancel_rx.borrow()) {
                job.pending.store(true, Ordering::Release);
                // The pending bit is the durable wake-up for a job already running.
                return;
            }
            jobs.remove(&key);
            let (cancel, cancel_rx) = watch::channel(false);
            let job = Arc::new(MaintenanceJob {
                pending: AtomicBool::new(false),
                cancel,
                cancel_rx,
            });
            jobs.insert(key.clone(), job.clone());
            job
        };
        let engine = self.clone();
        let jobs = self.maintenance_jobs.clone();
        tokio::spawn(async move {
            struct JobGuard {
                jobs: Arc<Mutex<HashMap<String, Arc<MaintenanceJob>>>>,
                key: String,
                job: Arc<MaintenanceJob>,
            }
            impl Drop for JobGuard {
                fn drop(&mut self) {
                    let mut jobs = self.jobs.lock().expect("maintenance map poisoned");
                    if jobs
                        .get(&self.key)
                        .is_some_and(|job| Arc::ptr_eq(job, &self.job))
                    {
                        jobs.remove(&self.key);
                    }
                }
            }
            let _guard = JobGuard {
                jobs,
                key: key.clone(),
                job: job.clone(),
            };
            loop {
                if *job.cancel_rx.borrow() {
                    return;
                }
                let _ = engine.run_maintenance_job(&key, &facets, &job).await;
                let continue_running = {
                    let mut jobs = engine
                        .maintenance_jobs
                        .lock()
                        .expect("maintenance map poisoned");
                    if jobs
                        .get(&key)
                        .is_none_or(|current| !Arc::ptr_eq(current, &job))
                    {
                        false
                    } else if job.pending.swap(false, Ordering::AcqRel) {
                        true
                    } else {
                        jobs.remove(&key);
                        false
                    }
                };
                if !continue_running {
                    return;
                }
            }
        });
    }

    fn cancel_maintenance(&self, key: &str) -> Option<Arc<MaintenanceJob>> {
        let job = self
            .maintenance_jobs
            .lock()
            .expect("maintenance map poisoned")
            .get(key)
            .cloned();
        if let Some(job) = &job {
            let _ = job.cancel.send(true);
        }
        job
    }

    async fn maintenance_sleep_or_cancel(duration: Duration, job: &Arc<MaintenanceJob>) -> bool {
        let mut cancel = job.cancel_rx.clone();
        tokio::select! {
            _ = tokio::time::sleep(duration) => false,
            changed = cancel.changed() => changed.is_ok() && *cancel.borrow(),
        }
    }

    async fn run_maintenance_job(
        &self,
        key: &str,
        facets: &Arc<layout::FacetRepository>,
        job: &Arc<MaintenanceJob>,
    ) -> Result<(), EngineError> {
        use std::time::Instant;
        let mut cancel = job.cancel_rx.clone();
        let _maintenance_lease = tokio::select! {
            lease = facets.maintenance_lease.clone().lock_owned() => lease,
            changed = cancel.changed() => {
                if changed.is_ok() && *cancel.borrow() { return Ok(()); }
                return Ok(());
            }
        };
        let registered = self
            .repositories
            .lock()
            .expect("repository map poisoned")
            .get(key)
            .is_some_and(|(_, current)| Arc::ptr_eq(current, facets));
        if !registered {
            return Ok(());
        }
        if Self::maintenance_sleep_or_cancel(self.config.maintenance_debounce, job).await {
            return Ok(());
        }
        let path = facets.path().to_path_buf();
        let cheap = tokio::task::spawn_blocking({
            let path = path.clone();
            move || maintenance::cheap_measure_repository(&path)
        })
        .await
        .map_err(|_| EngineError::Internal)?;
        if cheap.packs < self.config.maintenance_pack_threshold
            && cheap.loose < self.config.maintenance_loose_threshold
        {
            return Ok(());
        }
        let before = tokio::task::spawn_blocking({
            let path = path.clone();
            move || maintenance::measure_repository(&path)
        })
        .await
        .map_err(|_| EngineError::Internal)?;
        if before.packs < self.config.maintenance_pack_threshold
            && before.loose < self.config.maintenance_loose_threshold
        {
            return Ok(());
        }
        let started = Instant::now();
        let mut deadline = tokio::time::Instant::now() + self.config.maintenance_reader_wait;
        let mut reader_deferred = false;
        let mut writer_deferred = false;
        let mut prechecks_done = false;
        let mut facet_graph_ok = true;
        loop {
            if *job.cancel_rx.borrow() {
                return Ok(());
            }
            while facets.active_readers() != 0 {
                if *job.cancel_rx.borrow() {
                    return Ok(());
                }
                if !reader_deferred {
                    reader_deferred = true;
                    self.maintenance_stats
                        .deferred_readers_total
                        .fetch_add(1, Ordering::Relaxed);
                    let stats = self.maintenance_stats.snapshot();
                    tracing::warn!(repo_id = %log_id(key), reason = "readers", active_readers = facets.active_readers(), packs_before = before.packs, packs_after = before.packs, loose_before = before.loose, loose_after = before.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms = 0u64, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance deferred");
                }
                let notified = facets.reader_notify.notified();
                if facets.active_readers() == 0 {
                    break;
                }
                let mut cancel = job.cancel_rx.clone();
                tokio::select! {
                    _ = notified => {},
                    changed = cancel.changed() => {
                        if changed.is_ok() && *cancel.borrow() { return Ok(()); }
                    },
                    _ = tokio::time::sleep_until(deadline) => {
                        let stats = self.maintenance_stats.snapshot();
                        tracing::warn!(repo_id = %log_id(key), reason = "reader_wait_expired", active_readers = facets.active_readers(), packs_before = before.packs, packs_after = before.packs, loose_before = before.loose, loose_after = before.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms = 0u64, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance deferred");
                        if Self::maintenance_sleep_or_cancel(self.config.maintenance_retry_delay, job).await { return Ok(()); }
                        deadline = tokio::time::Instant::now() + self.config.maintenance_reader_wait;
                        reader_deferred = false;
                    }
                }
            }
            if facets.active_readers() != 0 {
                continue;
            }
            if !prechecks_done {
                let available = tokio::task::spawn_blocking({
                    let path = facets.path().to_path_buf();
                    move || maintenance::available(&path)
                })
                .await
                .map_err(|_| EngineError::Internal)?;
                if available < before.bytes {
                    self.maintenance_stats
                        .skipped_total
                        .fetch_add(1, Ordering::Relaxed);
                    let stats = self.maintenance_stats.snapshot();
                    tracing::warn!(repo_id = %log_id(key), reason = "disk", active_readers = 0usize, packs_before = before.packs, packs_after = before.packs, loose_before = before.loose, loose_after = before.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms = 0u64, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance skipped");
                    return Ok(());
                }
                let main = facets.path().with_file_name("main.git");
                if main.is_dir() {
                    maintenance::write_facet_commit_graph(
                        facets.maintenance_git(),
                        &main,
                        self.config.maintenance_command_timeout,
                        Some(job.cancel_rx.clone()),
                    )
                    .await;
                }
                facet_graph_ok = maintenance::write_facet_commit_graph(
                    facets.maintenance_git(),
                    facets.path(),
                    self.config.maintenance_command_timeout,
                    Some(job.cancel_rx.clone()),
                )
                .await;
                prechecks_done = true;
            }
            let mut cancel = job.cancel_rx.clone();
            let permit_result = tokio::select! {
                result = tokio::time::timeout_at(deadline, self.maintenance_permit.clone().acquire_owned()) => Some(result),
                changed = cancel.changed() => {
                    if changed.is_ok() && *cancel.borrow() { return Ok(()); }
                    None
                }
            };
            let permit = match permit_result {
                Some(Ok(Ok(permit))) => permit,
                _ => {
                    let stats = self.maintenance_stats.snapshot();
                    tracing::warn!(repo_id = %log_id(key), reason = "permit", active_readers = facets.active_readers(), packs_before = before.packs, packs_after = before.packs, loose_before = before.loose, loose_after = before.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms = 0u64, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance deferred");
                    if Self::maintenance_sleep_or_cancel(self.config.maintenance_retry_delay, job)
                        .await
                    {
                        return Ok(());
                    }
                    deadline = tokio::time::Instant::now() + self.config.maintenance_reader_wait;
                    continue;
                }
            };
            let Some(writer) = facets.writer_lock.clone().try_write_owned().ok() else {
                drop(permit);
                if !writer_deferred {
                    writer_deferred = true;
                    self.maintenance_stats
                        .deferred_writer_total
                        .fetch_add(1, Ordering::Relaxed);
                    let stats = self.maintenance_stats.snapshot();
                    tracing::warn!(repo_id = %log_id(key), reason = "writer", active_readers = facets.active_readers(), packs_before = before.packs, packs_after = before.packs, loose_before = before.loose, loose_after = before.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms = 0u64, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance deferred");
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    writer_deferred = false;
                    deadline = now + self.config.maintenance_reader_wait;
                    continue;
                }
                let delay = self.config.maintenance_retry_delay.min(deadline - now);
                if Self::maintenance_sleep_or_cancel(delay, job).await {
                    return Ok(());
                }
                if tokio::time::Instant::now() >= deadline {
                    writer_deferred = false;
                    deadline = tokio::time::Instant::now() + self.config.maintenance_reader_wait;
                }
                continue;
            };
            writer_deferred = false;
            if facets.active_readers() != 0 {
                if !reader_deferred {
                    reader_deferred = true;
                    self.maintenance_stats
                        .deferred_readers_total
                        .fetch_add(1, Ordering::Relaxed);
                }
                drop(writer);
                drop(permit);
                continue;
            }
            // Facet-only repairs share both locks. If main.git itself was rebuilt,
            // the new pair has different locks and this job must not repack it.
            if !self
                .repositories
                .lock()
                .expect("repository map poisoned")
                .get(key)
                .is_some_and(|(_, current)| Arc::ptr_eq(current, facets))
            {
                return Ok(());
            }
            let exclusive_started = Instant::now();
            let mut report = maintenance::maintain_facet_repository_locked(
                facets,
                self.config.maintenance_command_timeout,
                Some(job.cancel_rx.clone()),
            )
            .await?;
            report.commit_graph_ok = facet_graph_ok;
            let exclusive_ms = exclusive_started.elapsed().as_millis() as u64;
            drop(writer);
            drop(permit);
            let after = tokio::task::spawn_blocking({
                let path = facets.path().to_path_buf();
                move || maintenance::measure_repository(&path)
            })
            .await
            .map_err(|_| EngineError::Internal)?;
            if report.commit_graph_ok && report.multi_pack_index_ok && report.repack_ok {
                self.maintenance_stats
                    .runs_total
                    .fetch_add(1, Ordering::Relaxed);
                let stats = self.maintenance_stats.snapshot();
                tracing::info!(repo_id = %log_id(key), reason = "threshold", active_readers = facets.active_readers(), packs_before = before.packs, packs_after = after.packs, loose_before = before.loose, loose_after = after.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance completed");
            } else {
                if report.command_timed_out {
                    self.maintenance_stats
                        .timed_out_total
                        .fetch_add(1, Ordering::Relaxed);
                }
                self.maintenance_stats
                    .failed_total
                    .fetch_add(1, Ordering::Relaxed);
                let stats = self.maintenance_stats.snapshot();
                let reason = if report.command_timed_out {
                    "timeout"
                } else {
                    "command"
                };
                tracing::error!(repo_id = %log_id(key), reason, active_readers = facets.active_readers(), packs_before = before.packs, packs_after = after.packs, loose_before = before.loose, loose_after = after.loose, duration_ms = started.elapsed().as_millis() as u64, exclusive_ms, runs_total = stats.runs_total, deferred_readers_total = stats.deferred_readers_total, deferred_writer_total = stats.deferred_writer_total, failed_total = stats.failed_total, skipped_total = stats.skipped_total, "facet maintenance failed");
            }
            return Ok(());
        }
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
            self.clone(),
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
            let Ok(_writer) = facets.writer_lock.try_write() else {
                return Err(EngineError::Busy);
            };
            let Ok(_maintenance) = facets.maintenance_lease.try_lock() else {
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
                engine.cancel_maintenance(&key);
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
        // Stop the current job before taking ownership of the repository. The registry entry is
        // removed under the repository gate below, so a finishing projection cannot schedule a
        // replacement against the tree being purged.
        self.cancel_maintenance(&key);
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
            // Remove the registry entry before waiting on the lease. This makes any late
            // projection completion fail the schedule_maintenance registration check.
            self.cancel_maintenance(&key);
            let outcome = {
                let _maintenance = facets.maintenance_lease.lock().await;
                let fetch = main.fetch_lock.try_lock();
                let push = main.push_lock.try_lock();
                let writer = facets.writer_lock.try_write();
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

    fn has_root_entries(
        &self,
        repo: &gitacl_core::RepoKey,
        facet_commit: Oid,
    ) -> impl std::future::Future<Output = Result<bool, EngineError>> + Send {
        let this = self.clone();
        let repo = repo.clone();
        async move {
            let (_, facets) = this.repositories(&repo).await?;
            read::has_root_entries(facets.path(), facet_commit)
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
                head: request.target_head,
                rebuild: request.mode == ProjectionMode::Rebuild,
                repo: request.key.repo.clone(),
                filter_hash: request.key.filter_hash,
                branch: request.branch.clone(),
            };
            let config = this.config.clone();
            let writer_lock = facets.writer_lock.clone();
            let maintenance_facets = facets.clone();
            let maintenance_key = request.key.repo.as_str().to_string();
            let scheduler = this.clone();
            this.flights
                .run(key, move || async move {
                    // Independent namespaces can project concurrently. Branches
                    // sharing mapping refs serialize, and maintenance remains exclusive.
                    let writer = writer_lock.read_owned().await;
                    let stripe = request.key.filter_hash.0[0] as usize;
                    let namespace = facets.namespace_locks[stripe].clone().lock_owned().await;
                    let outcome = tokio::task::spawn_blocking(move || {
                        let _guards = (writer, namespace);
                        project::project_facet(&config, &main, &facets, request)
                    })
                    .await
                    .map_err(|_| EngineError::Internal)??;
                    if outcome.changed {
                        scheduler.schedule_maintenance(maintenance_key, maintenance_facets);
                    }
                    Ok(outcome)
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
            let maintenance_keys = request
                .targets
                .iter()
                .map(|target| target.key.repo.as_str().to_string())
                .collect::<HashSet<_>>();
            let registered = this.registered_periods.clone();
            let gate = this.gate.clone();
            let upstream_head = request.upstream_head;
            let fanout_engine = this.clone();
            let outcome = fanout::fanout(
                &index,
                &config,
                main.path(),
                old_head,
                request,
                move |target| {
                    let this = fanout_engine.clone();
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
                        let periods = match target.periods {
                            Some(periods) => Some(periods),
                            None => registered
                                .lock()
                                .await
                                .get(&(target.key.clone(), target.branch.clone()))
                                .cloned(),
                        }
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
                        let result = this
                            .project_facet(ProjectRequest {
                                key: target.key.clone(),
                                branch: target.branch.clone(),
                                target_head: upstream_head,
                                periods,
                                checkpoint: None,
                                mode: ProjectionMode::Incremental,
                            })
                            .await;
                        match result {
                            Ok(outcome) if outcome.upstream_tip == upstream_head => {
                                gate.clear_branch_fence_at(
                                    &target.key,
                                    &target.branch,
                                    upstream_head,
                                );
                                Ok(())
                            }
                            Ok(_) => Err(EngineError::ConcurrentConflict),
                            Err(error) => {
                                gate.arm_branch_fence(&target.key, &target.branch, upstream_head);
                                Err(error)
                            }
                        }
                    }
                },
            )
            .await?;
            for key in maintenance_keys {
                if let Some((_, facets)) = this
                    .repositories
                    .lock()
                    .expect("repository map poisoned")
                    .get(&key)
                    .cloned()
                {
                    this.schedule_maintenance(key, facets);
                }
            }
            Ok(outcome)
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
            let _writer = facets.writer_lock.write().await;
            refs::prune_facet_branch(facets.path(), &key.filter_hash, &branch)?;
            this.registered_periods
                .lock()
                .await
                .remove(&(key.clone(), branch.clone()));
            this.fanout.unregister(&key, &branch);
            // A stale request for the removed key must still fail closed at
            // the revoked head. Freshness expires the fence on a later head.
            Ok(())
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
