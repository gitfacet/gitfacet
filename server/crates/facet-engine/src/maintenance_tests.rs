use crate::{
    layout::FacetRepository,
    maintenance::{backlog, delete_loose, measure_repository, MaintenanceStatsSnapshot as Stats},
    periods_codec, EngineConfig, EngineError, FacetEngine,
};
use gitacl_core::{
    FacetKey, FacetPeriods, FacetStore, Oid, PeriodRule, PolicyStore, ProjectRequest,
    ProjectionMode, RepoSession, Sha256, TenantContext, UpstreamAccess,
};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tempfile::{tempdir, TempDir};

fn tenant(repo: &str) -> TenantContext {
    TenantContext {
        id: "tenant".into(),
        repo: repo.into(),
        branch: "main".into(),
    }
}

struct Fixture {
    dir: TempDir,
    engine: FacetEngine,
    facets: Arc<FacetRepository>,
    key: gitacl_core::RepoKey,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempdir().unwrap();
        let engine = FacetEngine::new(EngineConfig {
            cache_root: dir.path().join("cache"),
            maintenance_pack_threshold: 0,
            maintenance_debounce: Duration::from_millis(5),
            maintenance_retry_delay: Duration::from_millis(10),
            maintenance_reader_wait: Duration::from_secs(5),
            maintenance_command_timeout: Duration::from_secs(10),
            ..Default::default()
        });
        let key = tenant("org/repo").cache_key();
        let (_, facets) = engine.repositories(&key).await.unwrap();
        // Two packs, so that a pass has something to merge.
        let path = facets.path();
        for n in ["first", "second"] {
            let blob = facets.open().unwrap().write_blob(n).unwrap().detach();
            let list = dir.path().join("list");
            fs::write(&list, format!("{blob}\n")).unwrap();
            let status = crate::git_command()
                .arg("--git-dir")
                .arg(path)
                .args(["pack-objects", "-q"])
                .arg(path.join("objects/pack/pack"))
                .stdin(fs::File::open(list).unwrap())
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        }
        git(path, &["prune-packed", "-q"]);
        Self {
            dir,
            engine,
            facets,
            key,
        }
    }

    fn program(&self) {
        let script = self.dir.path().join("git-wrapper");
        fs::write(
            &script,
            r#"#!/bin/sh
dir=$(dirname "$0")
log=$dir/log
name=$3
if [ "$name" = multi-pack-index ]; then name=$4; fi
touch "$log"
while read -r event _ pid; do
    if [ "$event" = start ] && kill -0 "$pid" 2>/dev/null; then echo overlap >> "$log"; fi
done < "$log"
echo "start $name $$" >> "$log"
if [ -f "$dir/hold" ] && { [ ! -s "$dir/hold" ] || [ "$(cat "$dir/hold")" = "$name" ]; }; then
    # A descendant that survives a leader-only kill leaves evidence on release.
    (while [ -f "$dir/hold" ]; do sleep 0.01; done; echo released >> "$log") &
    echo "held $name $$" >> "$log"
    wait
fi
if [ -f "$dir/fail-$name" ]; then exit 1; fi
if [ -f "$dir/stall-second-$name" ] && [ "$(grep -c "^start $name " "$log")" -gt 1 ]; then
    touch "$2/objects/pack/tmp_pack_stalled"
    exec sleep 60
fi
git "$@"
status=$?
echo "end $$" >> "$log"
exit "$status"
"#,
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        self.facets.maintenance_program.set(script).unwrap();
    }

    fn schedule(&self) {
        self.engine
            .schedule_maintenance(self.key.as_str().into(), self.facets.clone());
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    async fn hold(&self, command: &str) -> i32 {
        self.program();
        fs::write(self.dir.path().join("hold"), command).unwrap();
        self.schedule();
        let prefix = format!("held {command} ");
        wait_for(|| self.log().contains(&prefix)).await;
        self.log()
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap()
            .parse()
            .unwrap()
    }

    fn release(&self) {
        fs::remove_file(self.dir.path().join("hold")).unwrap();
    }

    async fn idle(&self) {
        wait_for(|| self.engine.maintenance_jobs.lock().unwrap().is_empty()).await;
    }

    fn work(&self) -> PathBuf {
        let work = self.dir.path().join("work");
        fs::create_dir(&work).unwrap();
        git(&work, &["init", "-b", "main"]);
        git(&work, &["config", "user.name", "maintenance-tests"]);
        git(
            &work,
            &["config", "user.email", "maintenance-tests@example.invalid"],
        );
        git(self.facets.path(), &["config", "receive.unpackLimit", "1"]);
        work
    }

    fn push_pack(&self, work: &Path, n: usize) -> Oid {
        fs::write(work.join("file"), format!("contents {n}\n")).unwrap();
        git(work, &["add", "."]);
        git(work, &["commit", "-m", &format!("commit {n}")]);
        git(
            work,
            &["push", self.facets.path().to_str().unwrap(), "main"],
        );
        Oid::from_hex(git(work, &["rev-parse", "HEAD"]).trim()).unwrap()
    }
}

/// Settings under which only the loose backlog triggers maintenance.
fn slices_of(f: &mut Fixture, objects: usize) {
    f.engine.config.maintenance_pack_threshold = usize::MAX;
    f.engine.config.maintenance_loose_threshold = 2;
    f.engine.config.maintenance_slice_objects = objects;
}

fn write_blobs(repo: &gix::Repository, range: std::ops::Range<usize>) -> Vec<gix::ObjectId> {
    range
        .map(|n| repo.write_blob(format!("blob {n}\n")).unwrap().detach())
        .collect()
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = crate::git_command()
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Stops blocking workers when dropped.
struct Stop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Whether the latest `command` in the log of [`Fixture::program`] is still running.
fn running(log: &Path, command: &str) -> bool {
    let log = fs::read_to_string(log).unwrap_or_default();
    let start = format!("start {command} ");
    let Some((_, after)) = log.rsplit_once(&start) else {
        return false;
    };
    let pid = after.lines().next().unwrap_or_default();
    !after.lines().any(|line| line == format!("end {pid}"))
}

async fn wait_for<F: Fn() -> bool>(f: F) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("maintenance did not reach expected state");
}

fn assert_dead(pid: i32) {
    // SAFETY: signal zero only checks whether this child still exists.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "maintenance pid {pid} still alive"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

fn refs(path: &Path) -> String {
    git(path, &["for-each-ref", "--format=%(refname) %(objectname)"])
}

fn fsck(path: &Path) {
    git(path, &["fsck", "--full", "--no-dangling"]);
}

#[tokio::test]
async fn past_threshold_projection_triggers_maintenance() {
    let mut f = Fixture::new().await;
    f.engine.config.maintenance_pack_threshold = 4;
    f.engine.config.maintenance_loose_threshold = 1;
    let work = f.work();
    for n in 0..4 {
        f.push_pack(&work, n);
    }
    let main = f.engine.main_repo_path(&f.key).await.unwrap();
    git(&work, &["push", main.to_str().unwrap(), "main"]);
    let rule = PeriodRule {
        rule_id: Sha256([3; 32]),
        start_main: None,
        include_dirs: vec![String::new()],
        include_files: Vec::new(),
        exclude_paths: Vec::new(),
        history_no_splice: false,
    };
    let (canonical_blob, filter_hash) = periods_codec::encode(std::slice::from_ref(&rule));
    let reader = f.facets.reader_guard();
    f.engine
        .project_facet(ProjectRequest {
            key: FacetKey {
                repo: f.key.clone(),
                filter_hash,
            },
            branch: "main".into(),
            target_head: Oid::from_hex(git(&work, &["rev-parse", "HEAD"]).trim()).unwrap(),
            periods: FacetPeriods {
                rules: vec![rule],
                canonical_blob,
                canonical_blob_oid: Oid::ZERO,
                filter_hash,
            },
            checkpoint: None,
            mode: ProjectionMode::Rebuild,
        })
        .await
        .unwrap();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    let path = f.facets.path();
    let before = measure_repository(path);
    let expected = refs(path);
    drop(reader);
    f.idle().await;
    let after = measure_repository(path);
    assert!(
        after.packs < before.packs && after.loose < before.loose,
        "{before:?} -> {after:?}"
    );
    assert_eq!(refs(path), expected);
    fsck(path);
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            deferred_readers_total: 1,
            ..Stats::default()
        }
    );
}

#[tokio::test]
async fn active_reader_defers_then_completes() {
    let f = Fixture::new().await;
    let reader = f.engine.acquire_reader_guard(&f.key).await.unwrap();
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    assert_eq!(f.engine.maintenance_stats().runs_total, 0);
    drop(reader);
    f.idle().await;
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            deferred_readers_total: 1,
            ..Stats::default()
        }
    );
    fsck(f.facets.path());
}

#[tokio::test]
async fn cancel_while_reader_active() {
    let f = Fixture::new().await;
    let reader = f.facets.reader_guard();
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    assert!(matches!(
        f.engine.purge_repo("tenant", "org/repo").await,
        Err(EngineError::Busy)
    ));
    f.idle().await;
    assert!(f.facets.path().exists());
    drop(reader);
    wait_for(|| !f.facets.path().exists()).await;
}

#[tokio::test]
async fn sustained_writer_is_counted_and_retried() {
    let f = Fixture::new().await;
    f.program();
    let writer = f.facets.writer_lock.write().await;
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_writer_total == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!f.log().contains("start expire"));
    drop(writer);
    f.idle().await;
    assert_eq!(f.log().matches("start commit-graph").count(), 2);
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            deferred_writer_total: 1,
            ..Stats::default()
        }
    );
    fsck(f.facets.path());
}

#[tokio::test]
async fn purge_waits_for_a_running_git_command() {
    for command in ["commit-graph", "repack", "expire"] {
        let f = Fixture::new().await;
        let pid = f.hold(command).await;
        f.engine.purge_repo("tenant", "org/repo").await.unwrap();
        assert_dead(pid);
        let root = f.facets.path().parent().unwrap();
        assert!(!root.exists());
        f.release();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!root.exists());
        assert!(!f.log().contains("released"));
        assert_eq!(
            f.engine.maintenance_stats(),
            Stats {
                cancelled_total: 1,
                ..Stats::default()
            }
        );
    }
}

#[tokio::test]
async fn eviction_refuses_while_maintenance_runs() {
    let f = Fixture::new().await;
    f.hold("commit-graph").await;
    let pair = f.engine.existing_repositories(&f.key).unwrap();
    f.engine
        .pending_evictions
        .lock()
        .unwrap()
        .insert(f.key.as_str().into(), pair);
    let evict = || f.engine.try_evict_pending_repo_locked("tenant", "org/repo");
    assert!(
        matches!(evict(), Err(EngineError::Busy)),
        "eviction bypassed maintenance"
    );
    assert!(f.facets.path().exists());
    f.release();
    f.idle().await;
    assert!(evict().unwrap());
    assert!(!f.facets.path().exists());
}

#[tokio::test]
async fn late_job_after_purge_runs_no_git_command() {
    let f = Fixture::new().await;
    f.program();
    f.engine.purge_repo("tenant", "org/repo").await.unwrap();
    let (_, new) = f.engine.repositories(&f.key).await.unwrap();
    assert!(!Arc::ptr_eq(&new, &f.facets));
    f.schedule();
    f.idle().await;
    assert!(!f.log().contains("start"), "stale job ran Git: {}", f.log());
}

#[tokio::test]
async fn replacement_waits_for_the_cancelled_job() {
    let f = Fixture::new().await;
    f.program();
    let lease = f.facets.maintenance_lease.lock().await;
    f.schedule();
    tokio::task::yield_now().await;
    let cancelled = f.engine.cancel_maintenance(f.key.as_str()).unwrap();
    assert!(*cancelled.cancel_rx.borrow());
    f.schedule();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!f.log().contains("start"), "replacement ignored lease");
    drop(lease);
    f.idle().await;
    assert_eq!(f.log().matches("start repack").count(), 1);
    assert!(!f.log().contains("overlap"));
    assert_eq!(f.engine.maintenance_stats().runs_total, 1);
}

#[tokio::test]
async fn rebuilt_repository_shares_the_locks() {
    let f = Fixture::new().await;
    let store = f.engine.policy_store(None, Default::default());
    let session = RepoSession::native(
        tenant("org/repo"),
        UpstreamAccess {
            authorization: None,
        },
        String::new(),
    );
    let mut old = f.facets;
    for policy in [false, true] {
        fs::remove_file(old.path().join("objects/info/alternates")).unwrap();
        let (_, new) = if policy {
            // Exercise the policy store's main_repository path, which rebuilds the damaged pair.
            drop(store.push_lock(&session));
            f.engine.existing_repositories(&f.key).unwrap()
        } else {
            f.engine.repositories(&f.key).await.unwrap()
        };
        assert!(!Arc::ptr_eq(&old, &new));
        assert!(Arc::ptr_eq(&old.maintenance_lease, &new.maintenance_lease));
        assert!(Arc::ptr_eq(&old.writer_lock, &new.writer_lock));
        old = new;
    }
}

#[tokio::test]
async fn burst_of_triggers_runs_once_then_one_follow_up() {
    let f = Fixture::new().await;
    f.hold("repack").await;
    for _ in 0..20 {
        f.schedule();
    }
    f.release();
    f.idle().await;
    assert_eq!(f.log().matches("start commit-graph").count(), 4);
    assert_eq!(
        f.log().matches("start repack").count(),
        1,
        "the follow-up had nothing left to merge"
    );
    assert!(!f.log().contains("overlap"));
    assert_eq!(f.engine.maintenance_stats().runs_total, 2);
}

#[tokio::test]
async fn busy_repository_does_not_delay_another() {
    let f = Fixture::new().await;
    let reader = f.facets.reader_guard();
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    let other = tenant("org/second").cache_key();
    let (_, facets) = f.engine.repositories(&other).await.unwrap();
    f.engine.schedule_maintenance(other.as_str().into(), facets);
    tokio::time::timeout(
        Duration::from_secs(3),
        wait_for(|| f.engine.maintenance_stats().runs_total == 1),
    )
    .await
    .expect("second repository blocked behind reader");
    assert!(f
        .engine
        .maintenance_jobs
        .lock()
        .unwrap()
        .contains_key(f.key.as_str()));
    drop(reader);
    f.idle().await;
    assert_eq!(f.engine.maintenance_stats().runs_total, 2);
}

#[tokio::test]
async fn command_timeout_kills_and_counts() {
    let mut f = Fixture::new().await;
    f.engine.config.maintenance_command_timeout = Duration::from_secs(1);
    let pid = f.hold("repack").await;
    f.idle().await;
    assert_dead(pid);
    assert!(f.facets.maintenance_lease.try_lock().is_ok());
    f.release();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !f.log().contains("released"),
        "process group survived timeout"
    );
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            failed_total: 1,
            timed_out_total: 1,
            ..Stats::default()
        }
    );
}

#[tokio::test]
async fn main_rebuild_during_prechecks_prevents_stale_repack() {
    let f = Fixture::new().await;
    f.hold("commit-graph").await;
    fs::remove_file(f.facets.path().with_file_name("main.git").join("HEAD")).unwrap();
    let (_, new) = f.engine.repositories(&f.key).await.unwrap();
    assert!(!Arc::ptr_eq(&new.writer_lock, &f.facets.writer_lock));
    f.release();
    f.idle().await;
    assert!(!f.log().contains("start repack"));
    assert!(!f.log().contains("start expire"));
}

// Exercise the window after the final reader check. Leave the drain count at
// zero so continuous reads cannot starve the scheduler. The only holder of
// the writer lock in this fixture is the scheduler, while it deletes packs.
async fn race_readers(duration: Duration) {
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    };

    let f = Fixture::new().await;
    f.program();
    let work = f.work();
    let first = f.push_pack(&work, 0);
    let latest = Arc::new(Mutex::new((first, 0)));
    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    let overlaps: [Arc<AtomicUsize>; 3] = Default::default();
    for (kind, overlapping) in ["retained", "fresh", "upload-pack"]
        .into_iter()
        .zip(&overlaps)
    {
        let facets = f.facets.clone();
        let log = f.dir.path().join("log");
        let overlapping = overlapping.clone();
        let latest = latest.clone();
        let stop = stop.clone();
        readers.push(tokio::task::spawn_blocking(move || {
            let repo = facets.open().unwrap();
            let mut reads = 0;
            while !stop.load(Ordering::Acquire) {
                let (oid, n) = *latest.lock().unwrap();
                let expected = format!("contents {n}\n");
                let during = running(&log, "expire");
                match kind {
                    "retained" => {
                        let commit = repo
                            .find_commit(gix::ObjectId::from_bytes_or_panic(oid.as_bytes()))
                            .unwrap();
                        let tree = commit.tree().unwrap();
                        let entry = tree.lookup_entry_by_path("file").unwrap().unwrap();
                        assert_eq!(
                            repo.find_blob(entry.object_id()).unwrap().data,
                            expected.as_bytes()
                        );
                    }
                    "fresh" => {
                        let blob = crate::read::blob(facets.path(), oid, "file")
                            .unwrap()
                            .unwrap();
                        assert_eq!(blob.bytes, expected.as_bytes());
                    }
                    _ => {
                        let clone = tempdir().unwrap();
                        git(
                            clone.path(),
                            &[
                                "clone",
                                "--no-local",
                                "--bare",
                                "--branch",
                                "main",
                                facets.path().to_str().unwrap(),
                                ".",
                            ],
                        );
                        assert_eq!(
                            git(clone.path(), &["show", &format!("{}:file", oid.to_hex())]),
                            expected
                        );
                    }
                }
                reads += 1;
                overlapping.fetch_add(usize::from(during), Ordering::Relaxed);
            }
            (kind, reads)
        }));
    }

    // Stop all blocking workers even when a Git command or an assertion fails.
    let guard = Stop(stop);
    let start = std::time::Instant::now();
    let mut repacks = 0;
    let overlapped = || overlaps.iter().all(|n| n.load(Ordering::Relaxed) > 0);
    while repacks < 20 || start.elapsed() < duration || (!overlapped() && repacks < 500) {
        if readers.iter().any(|reader| reader.is_finished()) {
            break;
        }
        // Two new packs guarantee a merge each time.
        for n in [2 * repacks + 1, 2 * repacks + 2] {
            let oid = f.push_pack(&work, n);
            *latest.lock().unwrap() = (oid, n);
        }
        let before = measure_repository(f.facets.path());
        f.schedule();
        f.idle().await;
        repacks += 1;
        assert_eq!(f.engine.maintenance_stats().runs_total, repacks as u64);
        assert!(measure_repository(f.facets.path()).packs < before.packs);
    }
    drop(guard);
    let mut total = 0;
    for (reader, overlapping) in readers.into_iter().zip(&overlaps) {
        let (kind, reads) = reader.await.unwrap();
        let overlapping = overlapping.load(Ordering::Relaxed);
        eprintln!("{kind}: reads={reads} overlapping={overlapping}");
        assert!(overlapping > 0, "no {kind} read started during a deletion");
        total += reads;
    }
    fsck(f.facets.path());
    eprintln!("repacks={repacks} reads={total} failures=0");
}

#[tokio::test]
async fn new_readers_during_repack_never_fail() {
    race_readers(Duration::ZERO).await;
}

#[tokio::test]
#[ignore = "ten-minute reader endurance run"]
async fn reader_endurance() {
    race_readers(Duration::from_secs(600)).await;
}

#[tokio::test]
async fn successful_repack_counts_even_if_both_commit_graphs_fail() {
    let f = Fixture::new().await;
    f.program();
    fs::write(f.dir.path().join("fail-commit-graph"), "").unwrap();
    f.schedule();
    f.idle().await;
    assert_eq!(f.log().matches("start commit-graph").count(), 2);
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            ..Stats::default()
        }
    );
}

#[tokio::test]
async fn repack_exit_error_is_one_failure_without_timeout() {
    let f = Fixture::new().await;
    f.program();
    fs::write(f.dir.path().join("fail-repack"), "").unwrap();
    f.schedule();
    f.idle().await;
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            failed_total: 1,
            ..Stats::default()
        }
    );
}

#[tokio::test]
async fn reader_arriving_during_graph_defers_deletions() {
    let f = Fixture::new().await;
    f.hold("commit-graph").await;
    let reader = f.facets.reader_guard();
    f.release();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    assert!(!f.log().contains("start expire"));
    drop(reader);
    f.idle().await;
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            deferred_readers_total: 1,
            ..Stats::default()
        }
    );
}

#[tokio::test]
async fn offline_report_only_claims_an_index_when_present_and_verified() {
    let f = Fixture::new().await;
    let path = f.facets.path();
    let empty = tenant("org/empty").cache_key();
    let (_, empty) = f.engine.repositories(&empty).await.unwrap();
    let empty = crate::maintenance::maintain_report(empty.path(), 0).await;
    assert!(empty.repack_ok && !empty.multi_pack_index_ok);
    let work = f.work();
    f.push_pack(&work, 0);
    f.push_pack(&work, 1);
    write_blobs(&f.facets.open().unwrap(), 0..3);
    let report = crate::maintenance::maintain_report(path, 0).await;
    assert!(report.repack_ok && report.commit_graph_ok && report.multi_pack_index_ok);
    git(path, &["multi-pack-index", "verify"]);
    let after = measure_repository(path);
    assert_eq!((after.loose, after.packs), (0, 1));
    fsck(path);
}

#[tokio::test]
async fn stale_job_cannot_absorb_or_replace_a_fresh_trigger() {
    let f = Fixture::new().await;
    f.program();
    f.engine.purge_repo("tenant", "org/repo").await.unwrap();
    let (_, new) = f.engine.repositories(&f.key).await.unwrap();
    // Schedule all three synchronously before the current-thread runtime can
    // poll the first task. Only the middle request is for the registered pair.
    f.schedule();
    f.engine.schedule_maintenance(f.key.as_str().into(), new);
    f.schedule();
    f.idle().await;
    assert!(!f.log().contains("start"));
    assert_eq!(f.engine.maintenance_stats().runs_total, 1);
}

#[tokio::test]
async fn backlog_is_packed_during_reads_and_projections_and_deleted_after() {
    let mut f = Fixture::new().await;
    slices_of(&mut f, 100);
    let path = f.facets.path();
    let opened_before = f.facets.open().unwrap();
    let blobs = write_blobs(&opened_before, 0..350);
    let reader = f.facets.reader_guard();
    let projection = f.facets.writer_lock.read().await;
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    let packed = measure_repository(path);
    assert_eq!((packed.loose, packed.packs), (350, 2 + 4));
    drop(reader);
    wait_for(|| f.engine.maintenance_stats().deferred_writer_total == 1).await;
    assert_eq!(measure_repository(path).loose, 350);
    drop(projection);
    f.idle().await;
    let after = measure_repository(path);
    assert_eq!((after.loose, after.packs), (0, 2 + 4));
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            deferred_readers_total: 1,
            deferred_writer_total: 1,
            ..Stats::default()
        }
    );
    for (n, blob) in blobs.into_iter().enumerate() {
        assert_eq!(
            opened_before.find_blob(blob).unwrap().data,
            format!("blob {n}\n").as_bytes()
        );
    }
    fsck(path);
}

#[tokio::test]
async fn packs_are_merged_during_reads_and_projections_and_deleted_after() {
    let f = Fixture::new().await;
    let packs = || measure_repository(f.facets.path()).packs;
    let reader = f.facets.reader_guard();
    let projection = f.facets.writer_lock.read().await;
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    assert_eq!(packs(), 2 + 1);
    drop((reader, projection));
    f.idle().await;
    assert_eq!(packs(), 1);
    fsck(f.facets.path());
}

#[tokio::test]
async fn a_long_wait_packs_the_objects_that_arrive_meanwhile() {
    let mut f = Fixture::new().await;
    slices_of(&mut f, 100);
    f.engine.config.maintenance_reader_wait = Duration::from_millis(50);
    let repo = f.facets.open().unwrap();
    let packs = || measure_repository(f.facets.path()).packs;
    let reader = f.facets.reader_guard();
    write_blobs(&repo, 0..50);
    f.schedule();
    wait_for(|| packs() == 2 + 1).await;
    write_blobs(&repo, 50..100);
    wait_for(|| packs() == 2 + 2).await;
    drop(reader);
    f.idle().await;
    let after = measure_repository(f.facets.path());
    assert_eq!((after.loose, after.packs), (0, 2 + 2));
}

#[tokio::test]
async fn deletion_stops_when_asked_and_keeps_the_rest() {
    let f = Fixture::new().await;
    let path = f.facets.path();
    let mut packed: BTreeSet<_> = write_blobs(&f.facets.open().unwrap(), 0..10)
        .into_iter()
        .collect();
    let calls = std::cell::Cell::new(0);
    delete_loose(path, &mut packed, || calls.replace(calls.get() + 1) < 3).unwrap();
    assert_eq!(packed.len(), 7);
    assert_eq!(backlog(path, &BTreeSet::new()).len(), 7);
    assert!(backlog(path, &packed).is_empty());
}

#[tokio::test]
async fn timed_out_slice_keeps_the_previous_ones() {
    let mut f = Fixture::new().await;
    slices_of(&mut f, 100);
    f.engine.config.maintenance_command_timeout = Duration::from_secs(3);
    f.program();
    let stall = f.dir.path().join("stall-second-pack-objects");
    fs::write(&stall, "").unwrap();
    write_blobs(&f.facets.open().unwrap(), 0..250);
    f.schedule();
    f.idle().await;
    let path = f.facets.path();
    let after = measure_repository(path);
    assert_eq!((after.loose, after.packs), (250, 2 + 1));
    assert!(!path.join("objects/pack/tmp_pack_stalled").exists());
    let failed = Stats {
        failed_total: 1,
        timed_out_total: 1,
        ..Stats::default()
    };
    assert_eq!(f.engine.maintenance_stats(), failed);
    fs::remove_file(stall).unwrap();
    // A process killed with its server leaves this lock behind.
    fs::write(path.join("objects/pack/multi-pack-index.lock"), "").unwrap();
    f.schedule();
    f.idle().await;
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            ..failed
        }
    );
    let counts = git(path, &["count-objects", "-v"]);
    assert!(counts.contains("count: 0\n"), "{counts}");
    assert!(
        counts.contains(&format!("in-pack: {}\n", 2 + 250)),
        "an object was packed twice: {counts}"
    );
    fsck(path);
}

#[tokio::test]
async fn a_reader_that_arrives_during_a_deletion_stops_it() {
    let mut f = Fixture::new().await;
    slices_of(&mut f, 600);
    f.engine.config.maintenance_lock_budget = Duration::from_secs(60);
    write_blobs(&f.facets.open().unwrap(), 0..600);
    let loose = || measure_repository(f.facets.path()).loose;
    let reader = Arc::new(std::sync::Mutex::new(None));
    let (facets, arrived) = (Arc::downgrade(&f.facets), reader.clone());
    let deleted = std::sync::atomic::AtomicUsize::new(0);
    let arrive = move || {
        if deleted.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 100 {
            *arrived.lock().unwrap() = Some(facets.upgrade().unwrap().reader_guard());
        }
    };
    assert!(f.facets.before_delete.set(Box::new(arrive)).is_ok());
    f.schedule();
    wait_for(|| f.engine.maintenance_stats().deferred_readers_total == 1).await;
    assert_eq!(loose(), 500);
    reader.lock().unwrap().take();
    f.idle().await;
    assert_eq!(loose(), 0);
    assert_eq!(f.engine.maintenance_stats().runs_total, 1);
}

#[tokio::test]
async fn merged_packs_are_deleted_while_reads_and_projections_go_on() {
    let f = Fixture::new().await;
    f.hold("expire").await;
    let projection = f.facets.writer_lock.try_read();
    assert!(projection.is_ok(), "the deletion keeps projections out");
    let _reader = f.facets.reader_guard();
    f.release();
    wait_for(|| measure_repository(f.facets.path()).packs == 1).await;
    f.idle().await;
    assert_eq!(
        f.engine.maintenance_stats(),
        Stats {
            runs_total: 1,
            ..Stats::default()
        }
    );
    fsck(f.facets.path());
}

fn commands() -> crate::maintenance::Commands<'static> {
    crate::maintenance::Commands {
        program: Path::new("git"),
        timeout: Duration::from_secs(10),
        cancel: None,
    }
}

/// Give the store's packs a date this far ahead of the clock, and list their files.
fn date_packs(path: &Path, ahead: Duration) -> Vec<PathBuf> {
    let date = std::time::SystemTime::now() + ahead;
    let files = fs::read_dir(path.join("objects/pack")).unwrap();
    let files: Vec<_> = files.map(|file| file.unwrap().path()).collect();
    for file in &files {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_modified(date).unwrap();
    }
    files
}

fn pack_index(path: &Path) -> gix::odb::pack::multi_index::File {
    let file = path.join("objects/pack/multi-pack-index");
    gix::odb::pack::multi_index::File::at(file, None).unwrap()
}

/// Both blobs of [`Fixture::new`], through each library that reads the store.
fn read_blobs(f: &Fixture) {
    let repo = f.facets.open().unwrap();
    for text in ["first", "second"] {
        let kind = gix::object::Kind::Blob;
        let id = gix::objs::compute_hash(gix::hash::Kind::Sha1, kind, text.as_bytes()).unwrap();
        assert_eq!(repo.find_blob(id).unwrap().data, text.as_bytes());
        let id = id.to_string();
        assert_eq!(git(f.facets.path(), &["cat-file", "blob", &id]), text);
    }
}

/// Git keeps the newest copy of an object when it finds two, and compares whole seconds. The
/// index must still leave the merged packs, which are about to be deleted, for the new one.
#[tokio::test]
async fn a_merge_wins_over_packs_of_the_same_second_or_later() {
    for ahead in [Duration::ZERO, Duration::from_secs(3600)] {
        let f = Fixture::new().await;
        let path = f.facets.path();
        let old = date_packs(path, ahead);
        assert!(commands().merge(path).await.unwrap());
        let index = pack_index(path);
        assert_eq!((index.num_indices(), index.num_objects()), (3, 2));
        for object in 0..index.num_objects() {
            let (pack, _) = index.pack_id_and_pack_offset_at_index(object).unwrap();
            let pack = &index.index_names()[pack as usize];
            assert!(!old.contains(&path.join("objects/pack").join(pack)));
        }
        commands().expire(path).await.unwrap();
        assert_eq!(measure_repository(path).packs, 1);
        read_blobs(&f);
    }
}

/// Git deletes the merged packs first and rewrites the index that names them afterwards.
#[tokio::test]
async fn reads_and_maintenance_survive_an_interrupted_pack_deletion() {
    for deleted in [&["idx", "pack"][..], &["pack"]] {
        let f = Fixture::new().await;
        let path = f.facets.path();
        let old = date_packs(path, Duration::ZERO);
        assert!(commands().merge(path).await.unwrap());
        for file in &old {
            if deleted.contains(&file.extension().unwrap().to_str().unwrap()) {
                fs::remove_file(file).unwrap();
            }
        }
        assert_eq!(pack_index(path).num_indices(), 3);
        assert_eq!(measure_repository(path).packs, 1);
        read_blobs(&f);
        f.push_pack(&f.work(), 0);
        f.schedule();
        f.idle().await;
        assert_eq!(
            f.engine.maintenance_stats(),
            Stats {
                runs_total: 1,
                ..Stats::default()
            },
            "{deleted:?}"
        );
        assert_eq!(measure_repository(path).packs, 1);
        read_blobs(&f);
        fsck(path);
    }
}
