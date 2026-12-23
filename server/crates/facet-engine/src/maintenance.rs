//! Native Git maintenance with reader and writer safety.
use crate::{layout::FacetRepository, refs, sync::CommandError, EngineError};
use gitacl_core::{log_id, EngineHealth, Sha256};
use gix::ObjectId;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::process::Command as TokioCommand;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MaintenanceReport {
    pub commit_graph_ok: bool,
    pub multi_pack_index_ok: bool,
    pub repack_ok: bool,
    pub prune_skipped_readers: bool,
    pub deferred_due_to_readers: bool,
    pub command_timed_out: bool,
}

/// Cumulative native maintenance counters. The snapshot is cheap to obtain and suitable for
/// request-independent telemetry callbacks.
#[derive(Debug, Default)]
pub struct MaintenanceStats {
    pub(crate) max_exclusive_ms: AtomicU64,
    pub runs_total: AtomicU64,
    pub deferred_readers_total: AtomicU64,
    pub deferred_writer_total: AtomicU64,
    pub failed_total: AtomicU64,
    pub timed_out_total: AtomicU64,
    pub cancelled_total: AtomicU64,
    pub skipped_total: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MaintenanceStatsSnapshot {
    pub runs_total: u64,
    pub deferred_readers_total: u64,
    pub deferred_writer_total: u64,
    pub failed_total: u64,
    pub timed_out_total: u64,
    pub cancelled_total: u64,
    pub skipped_total: u64,
}

impl MaintenanceStats {
    pub fn max_exclusive_ms(&self) -> u64 {
        self.max_exclusive_ms.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> MaintenanceStatsSnapshot {
        MaintenanceStatsSnapshot {
            runs_total: self.runs_total.load(Ordering::Relaxed),
            deferred_readers_total: self.deferred_readers_total.load(Ordering::Relaxed),
            deferred_writer_total: self.deferred_writer_total.load(Ordering::Relaxed),
            failed_total: self.failed_total.load(Ordering::Relaxed),
            timed_out_total: self.timed_out_total.load(Ordering::Relaxed),
            cancelled_total: self.cancelled_total.load(Ordering::Relaxed),
            skipped_total: self.skipped_total.load(Ordering::Relaxed),
        }
    }
}

/// A single event increments at most one primary counter. Timeouts are a
/// subset of failures. Waiting for the permit has no dedicated counter.
pub(crate) enum Event {
    Readers,
    ReaderWaitExpired,
    Writer,
    Disk,
    Completed,
    Timeout,
    Failed,
}

pub(crate) struct Run<'a> {
    key: &'a str,
    stats: &'a MaintenanceStats,
    facets: &'a FacetRepository,
    started: std::time::Instant,
    pub before: RepositoryMeasurement,
    pub after: Option<RepositoryMeasurement>,
    /// Longest time this pass kept projections waiting.
    pub exclusive_ms: u64,
    pub slices: u64,
    pub commit_graph_ok: Option<bool>,
    deferred_readers: bool,
    deferred_writer: bool,
}

impl<'a> Run<'a> {
    pub fn new(key: &'a str, stats: &'a MaintenanceStats, facets: &'a FacetRepository) -> Self {
        Self {
            key,
            stats,
            facets,
            started: std::time::Instant::now(),
            before: RepositoryMeasurement::default(),
            after: None,
            exclusive_ms: 0,
            slices: 0,
            commit_graph_ok: None,
            deferred_readers: false,
            deferred_writer: false,
        }
    }

    /// Record why the pass waits, once per wait window.
    pub fn defer(&mut self, event: Event) {
        let seen = match event {
            Event::Readers => &mut self.deferred_readers,
            _ => &mut self.deferred_writer,
        };
        if !std::mem::replace(seen, true) {
            self.record(event);
        }
    }

    pub fn wait_expired(&mut self) {
        if self.facets.active_readers() != 0 {
            self.record(Event::ReaderWaitExpired);
        }
        self.deferred_readers = false;
        self.deferred_writer = false;
    }

    pub fn record(&self, event: Event) {
        use Event::*;
        let stats = self.stats;
        let (reason, counter) = match event {
            Readers => ("readers", Some(&stats.deferred_readers_total)),
            ReaderWaitExpired => ("reader_wait_expired", None),
            Writer => ("writer", Some(&stats.deferred_writer_total)),
            Disk => ("disk", Some(&stats.skipped_total)),
            Completed => ("threshold", Some(&stats.runs_total)),
            Timeout => {
                stats.timed_out_total.fetch_add(1, Ordering::Relaxed);
                ("timeout", Some(&stats.failed_total))
            }
            Failed => ("command", Some(&stats.failed_total)),
        };
        if let Some(counter) = counter {
            counter.fetch_add(1, Ordering::Relaxed);
        }
        let totals = stats.snapshot();
        let after = self.after.unwrap_or(self.before);
        macro_rules! log {
            ($level:ident, $message:literal) => {
                tracing::$level!(
                    repo_id = %log_id(self.key), reason,
                    active_readers = self.facets.active_readers(),
                    packs_before = self.before.packs, packs_after = after.packs,
                    loose_before = self.before.loose, loose_after = after.loose,
                    duration_ms = self.started.elapsed().as_millis() as u64,
                    exclusive_ms = self.exclusive_ms,
                    slices = self.slices,
                    commit_graph_ok = self.commit_graph_ok,
                    runs_total = totals.runs_total,
                    deferred_readers_total = totals.deferred_readers_total,
                    deferred_writer_total = totals.deferred_writer_total,
                    failed_total = totals.failed_total, skipped_total = totals.skipped_total,
                    timed_out_total = totals.timed_out_total, cancelled_total = totals.cancelled_total,
                    $message
                )
            };
        }
        match event {
            Completed => log!(info, "facet maintenance completed"),
            Disk => log!(warn, "facet maintenance skipped"),
            Failed | Timeout => log!(error, "facet maintenance failed"),
            _ => log!(warn, "facet maintenance deferred"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RepositoryMeasurement {
    pub packs: usize,
    pub loose: usize,
    /// On-disk size of local loose objects and packs, excluding indexes and alternates.
    pub bytes: u64,
}

const MIB: u64 = 1024 * 1024;
/// Extra space for index files and Git's temporary files.
const RESERVE: u64 = 16 * MIB;
/// Pack bytes merged by one command. Larger packs stay as they are, so a merge takes as long on
/// a large store as on a small one.
const MERGE_BATCH: u64 = 256 * MIB;

/// Git adds packs smaller than the batch until it is full, so it stays below twice its size.
fn merge_space(pack_bytes: u64) -> u64 {
    pack_bytes.min(2 * MERGE_BATCH) + RESERVE
}

#[test]
fn merge_space_does_not_grow_with_the_store() {
    assert_eq!(merge_space(9 * MIB), 25 * MIB);
    assert_eq!(merge_space(100 * 1024 * MIB), 528 * MIB);
}

fn packs(path: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    std::fs::read_dir(path.join("objects/pack"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
}

pub fn cheap_measure_repository(path: &Path) -> RepositoryMeasurement {
    let objects = path.join("objects");
    let samples = ["17", "34", "51", "68"];
    let files: usize = samples
        .iter()
        .map(|name| {
            std::fs::read_dir(objects.join(name)).map_or(0, |entries| entries.flatten().count())
        })
        .sum();
    RepositoryMeasurement {
        packs: packs(path).count(),
        loose: files.saturating_mul(256) / samples.len(),
        ..Default::default()
    }
}

pub fn measure_repository(path: &Path) -> RepositoryMeasurement {
    let mut m = RepositoryMeasurement::default();
    for pack in packs(path) {
        let bytes = pack.metadata().map_or(0, |meta| meta.len());
        m.packs += 1;
        m.bytes = m.bytes.saturating_add(bytes);
    }
    for (_, file) in loose_objects(path) {
        m.loose += 1;
        m.bytes = m
            .bytes
            .saturating_add(file.metadata().map_or(0, |meta| meta.len()));
    }
    m
}

/// Local loose objects, one fan-out directory at a time.
fn loose_objects(path: &Path) -> impl Iterator<Item = (ObjectId, std::fs::DirEntry)> {
    std::fs::read_dir(path.join("objects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|dir| dir.file_name().len() == 2)
        .flat_map(|dir| {
            let prefix = dir.file_name();
            std::fs::read_dir(dir.path())
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(move |file| {
                    let mut id = prefix.clone();
                    id.push(file.file_name());
                    let id = ObjectId::from_hex(id.as_encoded_bytes()).ok()?;
                    Some((id, file))
                })
        })
}

fn loose_path(path: &Path, id: &ObjectId) -> PathBuf {
    let hex = id.to_hex().to_string();
    path.join("objects").join(&hex[..2]).join(&hex[2..])
}

/// Loose objects that the current pass has not put into a pack yet.
pub(crate) fn backlog(path: &Path, packed: &BTreeSet<ObjectId>) -> Vec<ObjectId> {
    loose_objects(path)
        .map(|(id, _)| id)
        .filter(|id| !packed.contains(id))
        .collect()
}

/// Delete the loose copies of `packed` objects while `more` allows it, and forget them.
///
/// The caller keeps readers and projections out. gix looks a loose file up twice, and reports a
/// missing object when the file disappears in between, even though a pack holds the object.
pub(crate) fn delete_loose(
    path: &Path,
    packed: &mut BTreeSet<ObjectId>,
    more: impl Fn() -> bool,
) -> Result<(), EngineError> {
    while more() {
        let Some(id) = packed.first().copied() else {
            break;
        };
        match std::fs::remove_file(loose_path(path, &id)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(EngineError::Internal)
            }
            _ => packed.remove(&id),
        };
    }
    Ok(())
}

/// A killed Git process leaves its unfinished pack and its lock behind, or an index that names
/// packs it has just deleted. The lock and such an index would block every later pass. Only
/// maintenance writes packs here, one pass at a time.
pub(crate) fn remove_leftovers(path: &Path) {
    let packs = path.join("objects/pack");
    for file in std::fs::read_dir(&packs).into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("tmp_") || name.starts_with(".tmp-") || name == "multi-pack-index.lock"
        {
            let _ = std::fs::remove_file(file.path());
        }
    }
    let index = packs.join("multi-pack-index");
    let broken = gix::odb::pack::multi_index::File::at(&index, None).is_ok_and(|index| {
        index.index_names().iter().any(|name| {
            let file = packs.join(name);
            !file.exists() || !file.with_extension("pack").exists()
        })
    });
    if broken {
        // Each pack still has its own index, and the next step writes a common one.
        let _ = std::fs::remove_file(index);
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, EngineError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| EngineError::Internal)
}

/// Git commands of a pass. They run while readers and projections go on.
pub(crate) struct Commands<'a> {
    pub program: &'a Path,
    pub timeout: Duration,
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

impl Commands<'_> {
    async fn git(
        &self,
        path: &Path,
        args: &[&str],
        stdin: Option<std::fs::File>,
    ) -> Result<(), CommandError> {
        let mut cmd = TokioCommand::new(self.program);
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .arg("--git-dir")
            .arg(path)
            .args(args);
        if let Some(stdin) = stdin {
            cmd.stdin(stdin);
        }
        crate::sync::run_bounded_cancelled(cmd, self.timeout, self.cancel.clone())
            .await
            .map(|_| ())
    }

    pub async fn graph(&self, path: &Path) -> Result<(), CommandError> {
        let result = self
            .git(
                path,
                &[
                    "commit-graph",
                    "write",
                    "--reachable",
                    "--split",
                    "--changed-paths",
                ],
                None,
            )
            .await;
        if let Err(error) = &result {
            if !matches!(error, CommandError::Cancelled) {
                tracing::warn!(repo_id = %log_id(&path.to_string_lossy()), ?error, "commit graph unavailable, falling back to object reads");
            }
        }
        result
    }

    async fn write_packs(
        &self,
        path: &Path,
        args: &[&str],
        stdin: Option<std::fs::File>,
    ) -> Result<(), CommandError> {
        let result = self.git(path, args, stdin).await;
        if result.is_err() {
            let path = path.to_path_buf();
            blocking(move || remove_leftovers(&path)).await?;
        }
        result
    }

    /// Put loose objects into one new pack, except those that a pack already holds. The loose
    /// copies stay. Returns `false` when the disk is too full.
    pub async fn pack_slice(&self, path: &Path, slice: &[ObjectId]) -> Result<bool, CommandError> {
        let list = blocking({
            let (path, slice) = (path.to_path_buf(), slice.to_vec());
            move || {
                let mut ids = String::with_capacity(slice.len() * 41);
                let mut bytes = RESERVE;
                for id in slice {
                    bytes += std::fs::metadata(loose_path(&path, &id)).map_or(0, |file| file.len());
                    ids.push_str(&id.to_hex().to_string());
                    ids.push('\n');
                }
                if available(&path) < bytes {
                    return Ok(None);
                }
                let list = path.join("maintenance-slice");
                std::fs::write(&list, ids)?;
                let file = std::fs::File::open(&list)?;
                std::fs::remove_file(&list)?;
                Ok::<_, std::io::Error>(Some(file))
            }
        })
        .await?
        .map_err(|_| EngineError::Internal)?;
        let Some(list) = list else {
            return Ok(false);
        };
        let prefix = path.join("objects/pack/pack");
        let args = [
            "pack-objects",
            "-q",
            "--delta-base-offset",
            "--incremental",
            "--non-empty",
            &prefix.to_string_lossy(),
        ];
        self.write_packs(path, &args, Some(list)).await?;
        Ok(true)
    }

    /// Cover every pack with one index, so that a lookup does not open them one by one.
    pub async fn index(&self, path: &Path) -> Result<(), CommandError> {
        self.write_packs(path, &["multi-pack-index", "write", "--no-progress"], None)
            .await
    }

    /// Copy a batch of small packs into a new one. The old packs stay until [`Commands::expire`].
    /// Git only copies packs that the index already names, and ranks what the index holds below any
    /// pack it adds: the new pack wins whatever the dates. Returns `false` when the disk is too full.
    pub async fn merge(&self, path: &Path) -> Result<bool, CommandError> {
        let room = blocking({
            let path = path.to_path_buf();
            move || {
                let bytes = packs(&path)
                    .map(|pack| pack.metadata().map_or(0, |meta| meta.len()))
                    .sum();
                available(&path) >= merge_space(bytes)
            }
        })
        .await?;
        if room {
            self.index(path).await?;
            let batch = format!("--batch-size={MERGE_BATCH}");
            self.write_packs(
                path,
                &["multi-pack-index", "repack", &batch, "--no-progress"],
                None,
            )
            .await?;
        }
        Ok(room)
    }

    /// Delete the packs that no entry of the index on disk points at. Readers and projections that
    /// opened the store before the merge must have ended. Later ones never need these packs, even
    /// while the index still names them.
    pub async fn expire(&self, path: &Path) -> Result<(), CommandError> {
        self.write_packs(path, &["multi-pack-index", "expire", "--no-progress"], None)
            .await
    }

    /// The whole pass at once, for a caller that owns the repository.
    async fn consolidate(&self, path: &Path, slice_objects: usize) -> Result<(), CommandError> {
        let owned = path.to_path_buf();
        let loose = blocking(move || {
            remove_leftovers(&owned);
            backlog(&owned, &BTreeSet::new())
        })
        .await?;
        for slice in loose.chunks(slice_objects) {
            if !self.pack_slice(path, slice).await? {
                return Err(EngineError::Unavailable.into());
            }
        }
        let owned = path.to_path_buf();
        let mut left = blocking(move || {
            delete_loose(&owned, &mut loose.into_iter().collect(), || true)?;
            Ok::<_, EngineError>(packs(&owned).count())
        })
        .await??;
        if left == 1 {
            self.index(path).await?;
        }
        while left > 1 {
            if !self.merge(path).await? {
                return Err(EngineError::Unavailable.into());
            }
            self.expire(path).await?;
            let before = std::mem::replace(&mut left, packs(path).count());
            if left >= before {
                break;
            }
        }
        Ok(())
    }
}

pub async fn maintain(path: &Path) -> Result<(), EngineError> {
    if maintain_report(path, 0).await.repack_ok {
        Ok(())
    } else {
        Err(EngineError::Unavailable)
    }
}

/// Offline maintenance. The caller owns the repository for the duration.
pub async fn maintain_report(path: &Path, active_readers: usize) -> MaintenanceReport {
    let config = crate::EngineConfig::default();
    let commands = Commands {
        program: Path::new("git"),
        timeout: config.maintenance_command_timeout,
        cancel: None,
    };
    let mut report = MaintenanceReport {
        prune_skipped_readers: active_readers > 0,
        deferred_due_to_readers: active_readers > 0,
        ..Default::default()
    };
    if active_readers == 0 {
        let repack = commands
            .consolidate(path, config.maintenance_slice_objects)
            .await;
        report.repack_ok = repack.is_ok();
        report.command_timed_out |= matches!(repack, Err(CommandError::Timeout));
        // Git's verify can succeed when there is no index at all.
        if report.repack_ok && path.join("objects/pack/multi-pack-index").is_file() {
            let verify = commands
                .git(path, &["multi-pack-index", "verify"], None)
                .await;
            report.multi_pack_index_ok = verify.is_ok();
            report.command_timed_out |= matches!(verify, Err(CommandError::Timeout));
        }
    }
    // Reading every commit from a pack takes a fraction of the time it takes from loose files.
    let graph = commands.graph(path).await;
    report.commit_graph_ok = graph.is_ok();
    report.command_timed_out |= matches!(graph, Err(CommandError::Timeout));
    report
}

pub fn purge_orphaned_facets(
    repo: &FacetRepository,
    active_filter_hashes: &HashSet<Sha256>,
) -> Result<usize, EngineError> {
    if repo.active_readers() != 0 {
        return Ok(0);
    };
    let mut removed = 0usize;
    let out = crate::git_command()
        .arg("--git-dir")
        .arg(repo.path())
        .args([
            "for-each-ref",
            "--format=%(refname)",
            "refs/namespaces/facets/refs/namespaces",
            "refs/facets-meta",
        ])
        .output()
        .map_err(|_| EngineError::Internal)?;
    if !out.status.success() {
        return Err(EngineError::Internal);
    }
    let mut hashes = HashSet::new();
    for name in String::from_utf8_lossy(&out.stdout).lines() {
        let hash = name
            .strip_prefix("refs/namespaces/facets/refs/namespaces/")
            .or_else(|| name.strip_prefix("refs/facets-meta/"))
            .and_then(|rest| rest.split('/').next());
        if let Some(hash) = hash.and_then(|value| Sha256::from_hex(value).ok()) {
            hashes.insert(hash);
        }
    }
    for hash in hashes {
        if !active_filter_hashes.contains(&hash) && refs::delete_namespace(repo.path(), &hash)? > 0
        {
            removed += 1;
        }
    }
    prune_empty_dirs(&repo.path().join("refs/namespaces/facets"));
    prune_empty_dirs(&repo.path().join("refs/facets-meta"));
    Ok(removed)
}
fn size(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    };
    std::fs::read_dir(path)
        .ok()
        .into_iter()
        .flat_map(|it| it.filter_map(Result::ok))
        .map(|e| size(&e.path()))
        .sum()
}

/// Discover repository pairs that were present on disk before the engine was created.
pub fn scan_repository_pairs(cache_root: &Path) -> Vec<(PathBuf, PathBuf)> {
    fn visit(path: &Path, pairs: &mut Vec<(PathBuf, PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let candidate = entry.path();
            if !candidate.is_dir() {
                continue;
            }
            if candidate.file_name().and_then(|name| name.to_str()) == Some("main.git") {
                let facets = candidate.with_file_name("facets.git");
                if facets.is_dir() {
                    pairs.push((candidate, facets));
                }
                continue;
            }
            visit(&candidate, pairs);
        }
    }

    let mut pairs = Vec::new();
    visit(cache_root, &mut pairs);
    pairs
}
fn prune_empty_dirs(path: &Path) {
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            prune_empty_dirs(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(path);
}
pub(crate) fn available(path: &Path) -> u64 {
    Command::new("df")
        .args(["-Pk", path.to_string_lossy().as_ref()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            s.lines()
                .nth(1)
                .and_then(|l| l.split_whitespace().nth(3)?.parse::<u64>().ok())
                .map(|k| k * 1024)
        })
        .unwrap_or(0)
}

pub fn measure_health_many(
    cache_root: &Path,
    repositories: impl IntoIterator<Item = (std::path::PathBuf, std::path::PathBuf)>,
    disk_reserve_ratio: f64,
    queue_depth: usize,
    active_readers: usize,
    fenced_facets: usize,
) -> EngineHealth {
    let mut main_bytes: u64 = 0;
    let mut facets_bytes: u64 = 0;
    for (main, facets) in repositories {
        main_bytes = main_bytes.saturating_add(size(&main));
        facets_bytes = facets_bytes.saturating_add(size(&facets));
    }
    let staging_bytes = size(&cache_root.join("staging"));
    let avail = available(cache_root);
    let total = avail
        .saturating_add(main_bytes)
        .saturating_add(facets_bytes)
        .saturating_add(staging_bytes);
    let ready = (total == 0) || ((avail as f64) >= ((total as f64) * disk_reserve_ratio));
    EngineHealth {
        ready,
        main_bytes,
        facets_bytes,
        staging_bytes,
        available_bytes: avail,
        queue_depth,
        active_readers,
        fenced_facets,
    }
}

pub fn measure_health(
    cache_root: &Path,
    main_repo: &Path,
    facets_repo: &Path,
    disk_reserve_ratio: f64,
    queue_depth: usize,
    active_readers: usize,
    fenced_facets: usize,
) -> EngineHealth {
    let main_bytes = size(main_repo);
    let facets_bytes = size(facets_repo);
    let staging_bytes = size(&cache_root.join("staging"));
    let avail = available(cache_root);
    let total = avail
        .saturating_add(main_bytes)
        .saturating_add(facets_bytes)
        .saturating_add(staging_bytes);
    let ready = (total == 0) || ((avail as f64) >= ((total as f64) * disk_reserve_ratio));
    EngineHealth {
        ready,
        main_bytes,
        facets_bytes,
        staging_bytes,
        available_bytes: avail,
        queue_depth,
        active_readers,
        fenced_facets,
    }
}
