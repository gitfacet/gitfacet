//! Native Git maintenance with reader and writer safety.
use crate::{layout::FacetRepository, refs, EngineError};
use gitacl_core::{log_id, EngineHealth, Sha256};
use std::collections::HashSet;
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
    pub runs_total: AtomicU64,
    pub deferred_readers_total: AtomicU64,
    pub deferred_writer_total: AtomicU64,
    pub failed_total: AtomicU64,
    pub timed_out_total: AtomicU64,
    pub skipped_total: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MaintenanceStatsSnapshot {
    pub runs_total: u64,
    pub deferred_readers_total: u64,
    pub deferred_writer_total: u64,
    pub failed_total: u64,
    pub timed_out_total: u64,
    pub skipped_total: u64,
}

impl MaintenanceStats {
    pub fn snapshot(&self) -> MaintenanceStatsSnapshot {
        MaintenanceStatsSnapshot {
            runs_total: self.runs_total.load(Ordering::Relaxed),
            deferred_readers_total: self.deferred_readers_total.load(Ordering::Relaxed),
            deferred_writer_total: self.deferred_writer_total.load(Ordering::Relaxed),
            failed_total: self.failed_total.load(Ordering::Relaxed),
            timed_out_total: self.timed_out_total.load(Ordering::Relaxed),
            skipped_total: self.skipped_total.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RepositoryMeasurement {
    pub packs: usize,
    pub loose: usize,
    pub bytes: u64,
}

pub fn cheap_measure_repository(path: &Path) -> RepositoryMeasurement {
    let packs = std::fs::read_dir(path.join("objects/pack"))
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
                .count()
        })
        .unwrap_or(0);
    let object_dir = path.join("objects");
    let mut samples = 0usize;
    let mut files = 0usize;
    if std::fs::read_dir(&object_dir).is_ok() {
        for name in ["17", "34", "51", "68"] {
            let entry = object_dir.join(name);
            if !entry.is_dir() {
                samples += 1;
                continue;
            }
            samples += 1;
            files += std::fs::read_dir(entry)
                .ok()
                .map(|children| children.flatten().count())
                .unwrap_or(0);
        }
    }
    let loose = files.saturating_mul(256).checked_div(samples).unwrap_or(0);
    RepositoryMeasurement {
        packs,
        loose,
        bytes: 0,
    }
}

pub fn measure_repository(path: &Path) -> RepositoryMeasurement {
    let packs = std::fs::read_dir(path.join("objects/pack"))
        .ok()
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "pack"))
                .count()
        })
        .unwrap_or(0);
    let loose = std::fs::read_dir(path.join("objects"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            name.len() == 2 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        })
        .flat_map(|entry| {
            std::fs::read_dir(entry.path())
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter(|entry| {
            let name = entry.file_name();
            name.len() == 38 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        })
        .count();
    RepositoryMeasurement {
        packs,
        loose,
        bytes: size(path),
    }
}
fn run(path: &Path, args: &[&str]) -> bool {
    crate::git_command()
        .arg("--git-dir")
        .arg(path)
        .args(args)
        .status()
        .is_ok_and(|s| s.success())
}
pub fn maintain(path: &Path) -> Result<(), EngineError> {
    let _ = maintain_report(path, 0);
    Ok(())
}
pub fn maintain_report(path: &Path, active_readers: usize) -> MaintenanceReport {
    let graph = run(
        path,
        [
            "commit-graph",
            "write",
            "--reachable",
            "--split",
            "--changed-paths",
        ]
        .as_ref(),
    );
    if !graph {
        tracing::warn!(repo_id = %log_id(&path.to_string_lossy()), fallback=true, "commit graph maintenance fell back");
    }
    let skipped = active_readers > 0;
    let repack = if skipped {
        tracing::warn!(repo_id = %log_id(&path.to_string_lossy()), active_readers, "repack deferred while readers hold pack descriptors");
        false
    } else {
        run(
            path,
            ["repack", "--geometric=2", "-d", "-l", "--write-midx"].as_ref(),
        )
    };
    MaintenanceReport {
        commit_graph_ok: graph,
        multi_pack_index_ok: true,
        repack_ok: repack,
        prune_skipped_readers: skipped,
        deferred_due_to_readers: skipped,
        command_timed_out: false,
    }
}
pub async fn maintain_facet_repository(
    repo: &FacetRepository,
) -> Result<MaintenanceReport, EngineError> {
    if repo.active_readers() != 0 {
        return Ok(MaintenanceReport {
            deferred_due_to_readers: true,
            prune_skipped_readers: true,
            ..Default::default()
        });
    }
    let graph_ok = write_facet_commit_graph(
        repo.maintenance_git(),
        repo.path(),
        Duration::from_secs(120),
        None,
    )
    .await;
    let Some(_writer) = repo.writer_lock.clone().try_write_owned().ok() else {
        return Ok(MaintenanceReport {
            commit_graph_ok: graph_ok,
            ..Default::default()
        });
    };
    if repo.active_readers() != 0 {
        return Ok(MaintenanceReport {
            commit_graph_ok: graph_ok,
            deferred_due_to_readers: true,
            prune_skipped_readers: true,
            ..Default::default()
        });
    }
    maintain_facet_repository_locked(repo, Duration::from_secs(120), None).await
}

fn hardened_git(program: &Path) -> TokioCommand {
    let mut command = TokioCommand::new(program);
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

pub(crate) async fn write_facet_commit_graph(
    program: &Path,
    path: &Path,
    timeout: Duration,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> bool {
    let mut graph = hardened_git(program);
    graph.arg("--git-dir").arg(path).args([
        "commit-graph",
        "write",
        "--reachable",
        "--split",
        "--changed-paths",
    ]);
    crate::sync::run_bounded_cancelled(graph, timeout, cancel)
        .await
        .is_ok()
}

pub(crate) async fn maintain_facet_repository_locked(
    repo: &FacetRepository,
    timeout: Duration,
    cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<MaintenanceReport, EngineError> {
    if repo.active_readers() != 0 {
        return Ok(MaintenanceReport {
            deferred_due_to_readers: true,
            prune_skipped_readers: true,
            ..Default::default()
        });
    }
    let path = repo.path();
    let mut repack = hardened_git(repo.maintenance_git());
    repack
        .arg("--git-dir")
        .arg(path)
        .args(["repack", "--geometric=2", "-d", "-l", "--write-midx"]);
    let repack_started = std::time::Instant::now();
    let repack_ok = crate::sync::run_bounded_cancelled(repack, timeout, cancel)
        .await
        .is_ok();
    Ok(MaintenanceReport {
        commit_graph_ok: true,
        multi_pack_index_ok: true,
        repack_ok,
        command_timed_out: !repack_ok && repack_started.elapsed() >= timeout,
        ..Default::default()
    })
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
