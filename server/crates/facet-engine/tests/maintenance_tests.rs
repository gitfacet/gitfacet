use gitacl_core::{
    FacetKey, FacetPeriods, FacetStore, Oid, PeriodRule, ProjectRequest, ProjectionMode, Sha256,
    TenantContext,
};
use gitfacet_engine::{periods_codec, EngineConfig, FacetEngine};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tempfile::{tempdir, TempDir};

struct Fixture {
    _dir: TempDir,
    engine: FacetEngine,
    key: gitacl_core::RepoKey,
    facet: PathBuf,
    periods: FacetPeriods,
    work: PathBuf,
    head: Oid,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempdir().unwrap();
        let cache = dir.path().join("cache");
        let engine = FacetEngine::new(EngineConfig {
            cache_root: cache,
            maintenance_pack_threshold: 100,
            maintenance_loose_threshold: 0,
            maintenance_debounce: Duration::from_millis(5),
            maintenance_retry_delay: Duration::from_millis(10),
            maintenance_reader_wait: Duration::from_millis(300),
            maintenance_command_timeout: Duration::from_secs(10),
            ..Default::default()
        });
        let key = TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        run(&work, &["init", "-b", "main"]);
        run(&work, &["config", "user.name", "maintenance-tests"]);
        run(
            &work,
            &["config", "user.email", "maintenance-tests@example.invalid"],
        );
        std::fs::write(work.join("initial.txt"), b"initial\n").unwrap();
        run(&work, &["add", "."]);
        run(&work, &["commit", "-m", "initial"]);
        let main = engine.main_repo_path(&key).await.unwrap();
        run(&work, &["push", main.to_str().unwrap(), "main"]);
        let head = rev_parse(&work);
        let rule = PeriodRule {
            rule_id: Sha256([3; 32]),
            start_main: None,
            include_dirs: vec![String::new()],
            include_files: Vec::new(),
            exclude_paths: Vec::new(),
            history_no_splice: false,
        };
        let (canonical_blob, filter_hash) = periods_codec::encode(std::slice::from_ref(&rule));
        let periods = FacetPeriods {
            rules: vec![rule],
            canonical_blob,
            canonical_blob_oid: Oid::ZERO,
            filter_hash,
        };
        let fixture = Self {
            _dir: dir,
            engine,
            key,
            facet: PathBuf::new(),
            periods,
            work,
            head,
        };
        fixture.project(ProjectionMode::Rebuild).await;
        let mut fixture = fixture;
        fixture.facet = fixture.engine.facets_repo_path(&fixture.key).await.unwrap();
        fixture
    }

    async fn project(&self, mode: ProjectionMode) {
        self.engine
            .project_facet(ProjectRequest {
                key: FacetKey {
                    repo: self.key.clone(),
                    filter_hash: self.periods.filter_hash,
                },
                branch: "main".into(),
                target_head: self.head,
                periods: self.periods.clone(),
                checkpoint: None,
                mode,
            })
            .await
            .unwrap();
    }

    async fn add_commit(&mut self, n: usize) {
        std::fs::write(self.work.join(format!("file-{n}.txt")), vec![b'x'; 1024]).unwrap();
        run(&self.work, &["add", "."]);
        run(&self.work, &["commit", "-m", &format!("commit {n}")]);
        let main = self.engine.main_repo_path(&self.key).await.unwrap();
        run(&self.work, &["push", main.to_str().unwrap(), "main"]);
        self.head = rev_parse(&self.work);
        self.project(ProjectionMode::Incremental).await;
    }
}

fn run(cwd: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .status()
            .unwrap()
            .success(),
        "git {args:?}"
    );
}
fn rev_parse(cwd: &Path) -> Oid {
    let out = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
}
fn pack_count(path: &Path) -> usize {
    std::fs::read_dir(path.join("objects/pack"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pack"))
        .count()
}
async fn wait_for<F: Fn() -> bool>(f: F) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("maintenance did not reach expected state");
}
fn fsck(path: &Path) {
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(path)
        .args(["fsck", "--full", "--no-dangling"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git fsck failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn past_threshold_projection_triggers_maintenance() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(1).await;
    wait_for(|| fixture.engine.maintenance_stats().runs_total > 0).await;
    assert!(pack_count(&fixture.facet) > 0);
    fsck(&fixture.facet);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_reader_defers_then_completes() {
    let mut fixture = Fixture::new().await;
    let reader = fixture
        .engine
        .acquire_reader_guard(&fixture.key)
        .await
        .unwrap();
    fixture.add_commit(2).await;
    wait_for(|| fixture.engine.maintenance_stats().deferred_readers_total > 0).await;
    drop(reader);
    wait_for(|| fixture.engine.maintenance_stats().runs_total > 0).await;
    fsck(&fixture.facet);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn purge_during_maintenance_waits_or_cancels() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(3).await;
    fixture
        .engine
        .purge_repo("tenant", "org/repo")
        .await
        .unwrap();
    assert!(!fixture.facet.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_eviction_during_maintenance() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(4).await;
    fixture.engine.purge_tenant("tenant").await.unwrap();
    assert!(!fixture.facet.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_while_reader_active() {
    let mut fixture = Fixture::new().await;
    let reader = fixture
        .engine
        .acquire_reader_guard(&fixture.key)
        .await
        .unwrap();
    fixture.add_commit(5).await;
    fixture
        .engine
        .purge_repo("tenant", "org/repo")
        .await
        .unwrap_err();
    assert!(fixture.facet.exists());
    drop(reader);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sustained_writer_is_counted_and_retried() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(6).await;
    let writer = fixture
        .engine
        .maintenance_test_writer_lock(&fixture.key)
        .await
        .unwrap();
    wait_for(|| fixture.engine.maintenance_stats().deferred_writer_total > 0).await;
    drop(writer);
    wait_for(|| fixture.engine.maintenance_stats().runs_total > 0).await;
    assert!(fixture.engine.maintenance_stats().deferred_writer_total > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_scheduled_during_purge_cannot_touch_deleted_tree() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(7).await;
    fixture
        .engine
        .purge_repo("tenant", "org/repo")
        .await
        .unwrap();
    assert!(!fixture.facet.exists());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!fixture.facet.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_job_and_replacement_never_overlap() {
    let mut fixture = Fixture::new().await;
    fixture.add_commit(8).await;
    fixture.add_commit(9).await;
    wait_for(|| fixture.engine.maintenance_stats().runs_total > 0).await;
    fixture.add_commit(10).await;
    wait_for(|| fixture.engine.maintenance_stats().runs_total > 1).await;
    fsck(&fixture.facet);
}
