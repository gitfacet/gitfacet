use gitacl_core::{
    FacetKey, FacetStore, FanoutRequest, FanoutTarget, FreshnessDecision, FreshnessRequest,
    NeverServeReason, Oid, PeriodRule, ProjectRequest, ProjectionMode, ReplayCommitInput,
    ReplayRequest, Sha256,
};
use gitfacet_engine::{
    classify_event,
    fanout::FanoutIndex,
    freshness::FreshnessGate,
    layout::{FacetRepository, MainRepository},
    periods_codec,
    project::EventClass,
    replay, tree, EngineConfig, FacetEngine,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn rule(dirs: &[&str], files: &[&str]) -> PeriodRule {
    PeriodRule {
        rule_id: Sha256([7; 32]),
        start_main: None,
        include_dirs: dirs.iter().map(|s| (*s).to_string()).collect(),
        include_files: files.iter().map(|s| (*s).to_string()).collect(),
        exclude_paths: Vec::new(),
        history_no_splice: false,
    }
}

#[test]
fn event_classes_are_ordered_by_restrictiveness() {
    assert_eq!(
        classify_event(false, false, false, false, false),
        EventClass::Content
    );
    assert_eq!(
        classify_event(true, false, false, false, false),
        EventClass::Grant
    );
    assert_eq!(
        classify_event(false, true, false, false, false),
        EventClass::Revoke
    );
    assert_eq!(
        classify_event(false, false, true, true, true),
        EventClass::OidcReassign
    );
}

#[test]
fn root_fanout_prefix_matches_every_changed_path() {
    let index = FanoutIndex::new();
    let key = FacetKey {
        repo: gitacl_core::TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: Sha256([3; 32]),
    };
    index.register(&key, "main", [String::new()]);
    assert_eq!(index.impacted(&["deep/path.txt".into()]).len(), 1);
}

#[test]
fn filter_tree_reuses_source_tree_and_preserves_special_modes() {
    let dir = tempdir().unwrap();
    let repo = gix::init_bare(dir.path()).unwrap();
    let blob = |body: &[u8]| repo.write_blob(body).unwrap().detach();
    let entries = vec![
        gix::objs::tree::Entry {
            mode: gix::objs::tree::EntryMode::try_from(0o100755).unwrap(),
            filename: "run".into(),
            oid: blob(b"#!/bin/sh\n"),
        },
        gix::objs::tree::Entry {
            mode: gix::objs::tree::EntryMode::try_from(0o120000).unwrap(),
            filename: "link".into(),
            oid: blob(b"run"),
        },
        gix::objs::tree::Entry {
            mode: gix::objs::tree::EntryMode::try_from(0o160000).unwrap(),
            filename: "submodule".into(),
            oid: blob(b"not-a-real-commit"),
        },
    ];
    let mut entries = entries;
    entries.sort();
    let tree_oid = repo
        .write_object(gix::objs::Tree { entries })
        .unwrap()
        .detach();
    let oid = {
        let mut bytes = [0; 20];
        bytes.copy_from_slice(tree_oid.as_bytes());
        Oid(bytes)
    };
    let filtered = tree::filter_tree(&repo, &repo, &rule(&[""], &[]), oid, "").unwrap();
    assert_eq!(filtered, Some(oid));
    let source = repo.find_tree(tree_oid).unwrap();
    let decoded = source.decode().unwrap();
    assert!(decoded.entries.iter().any(|e| e.mode.is_executable()));
    assert!(decoded.entries.iter().any(|e| e.mode.is_link()));
    assert!(decoded.entries.iter().any(|e| e.mode.is_commit()));
}

struct Fixture {
    dir: tempfile::TempDir,
    main: MainRepository,
    facets: FacetRepository,
    work: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
        let facets = FacetRepository::new(&main).unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        run(&work, &["init", "-b", "main"]);
        run(&work, &["config", "user.name", "tests"]);
        run(&work, &["config", "user.email", "tests@example.invalid"]);
        Self {
            dir,
            main,
            facets,
            work,
        }
    }

    fn commit(&self, message: &str) -> Oid {
        run(&self.work, &["add", "-A"]);
        self.commit_indexed(message)
    }

    fn commit_indexed(&self, message: &str) -> Oid {
        run(&self.work, &["commit", "-m", message]);
        let head = String::from_utf8(
            Command::new("git")
                .arg("-C")
                .arg(&self.work)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let head = head.trim();
        run(
            &self.work,
            &["push", self.main.path().to_str().unwrap(), "main"],
        );
        Oid::from_hex(head).unwrap()
    }
}

fn run(work: &Path, args: &[&str]) {
    assert!(Command::new("git")
        .arg("-C")
        .arg(work)
        .args(args)
        .status()
        .unwrap()
        .success());
}

fn periods(dirs: &[&str], files: &[&str]) -> gitacl_core::FacetPeriods {
    let rule = rule(dirs, files);
    let (canonical_blob, filter_hash) = periods_codec::encode(std::slice::from_ref(&rule));
    gitacl_core::FacetPeriods {
        rules: vec![rule],
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    }
}

fn key(periods: &gitacl_core::FacetPeriods) -> FacetKey {
    FacetKey {
        repo: gitacl_core::TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        }
        .cache_key(),
        filter_hash: periods.filter_hash,
    }
}

fn project_request(
    fixture: &Fixture,
    head: Oid,
    periods: gitacl_core::FacetPeriods,
    mode: ProjectionMode,
    checkpoint: Option<gitacl_core::Checkpoint>,
) -> gitacl_core::ProjectOutcome {
    gitfacet_engine::project::project_facet(
        &EngineConfig {
            cache_root: fixture.dir.path().join("cache"),
            ..EngineConfig::default()
        },
        &fixture.main,
        &fixture.facets,
        ProjectRequest {
            key: key(&periods),
            branch: "main".into(),
            target_head: head,
            periods,
            checkpoint,
            mode,
        },
    )
    .unwrap()
}

#[test]
fn project_preserves_gitlink_symlink_and_executable_modes() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("run"), b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(
        fixture.work.join("run"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    std::os::unix::fs::symlink("run", fixture.work.join("link")).unwrap();
    run(
        &fixture.work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            "0123456789012345678901234567890123456789",
            "submodule",
        ],
    );
    run(&fixture.work, &["add", "run", "link"]);
    let head = fixture.commit_indexed("special modes");
    let periods = periods(&[""], &[]);
    let outcome = project_request(&fixture, head, periods, ProjectionMode::Rebuild, None);
    let facet_repo = fixture.facets.open().unwrap();
    let commit = facet_repo
        .find_commit(gix::ObjectId::from_bytes_or_panic(
            outcome.facet_tip.unwrap().as_bytes(),
        ))
        .unwrap();
    let tree_object = commit.tree().unwrap();
    let tree = tree_object.decode().unwrap();
    assert!(tree.entries.iter().any(|entry| entry.mode.is_executable()));
    assert!(tree.entries.iter().any(|entry| entry.mode.is_link()));
    assert!(tree.entries.iter().any(|entry| entry.mode.is_commit()));
}

#[test]
fn project_handles_linear_merge_and_redundant_ancestors() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("visible"), b"one").unwrap();
    let root = fixture.commit("root");
    std::fs::write(fixture.work.join("hidden"), b"hidden").unwrap();
    let hidden = fixture.commit("hidden");
    run(&fixture.work, &["checkout", "-b", "side", &root.to_hex()]);
    std::fs::write(fixture.work.join("side"), b"side").unwrap();
    let side = fixture.commit("side");
    run(&fixture.work, &["checkout", "main"]);
    run(
        &fixture.work,
        &["merge", "--no-ff", "-m", "merge", &side.to_hex()],
    );
    let merge = {
        let out = Command::new("git")
            .arg("-C")
            .arg(&fixture.work)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        Oid::from_hex(String::from_utf8_lossy(&out.stdout).trim()).unwrap()
    };
    run(
        &fixture.work,
        &["push", fixture.main.path().to_str().unwrap(), "main"],
    );
    let outcome = project_request(
        &fixture,
        merge,
        periods(&[""], &[]),
        ProjectionMode::Rebuild,
        None,
    );
    assert!(outcome.facet_tip.is_some());
    let parents = gitfacet_engine::commit::commit_parents(
        &fixture.facets.open().unwrap(),
        outcome.facet_tip.unwrap(),
    )
    .unwrap();
    assert!(parents.len() <= 2);
    assert_ne!(hidden, root);
}

#[test]
fn empty_projection_emits_empty_commit_but_revocation_deletes_branch_ref() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("visible")).unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"content").unwrap();
    let first = fixture.commit("visible");
    std::fs::remove_file(fixture.work.join("visible/file")).unwrap();
    let second = fixture.commit("delete visible");
    let retained = project_request(
        &fixture,
        second,
        periods(&["visible/"], &[]),
        ProjectionMode::Rebuild,
        None,
    );
    let retained_tip = retained.facet_tip.unwrap();
    let retained_tree =
        gitfacet_engine::commit::commit_tree(&fixture.facets.open().unwrap(), retained_tip)
            .unwrap();
    assert_eq!(
        retained_tree,
        Oid::from_hex("4b825dc642cb6eb9a060e54bf8d69288fbee4904").unwrap()
    );
    let revoke = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: Some(second),
        include_dirs: vec![],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice: false,
    };
    let root = rule(&["visible/"], &[]);
    let (canonical_blob, filter_hash) = periods_codec::encode(&[root, revoke]);
    let periods = gitacl_core::FacetPeriods {
        rules: vec![
            rule(&["visible/"], &[]),
            PeriodRule {
                rule_id: Sha256([0; 32]),
                start_main: Some(second),
                include_dirs: vec![],
                include_files: vec![],
                exclude_paths: vec![],
                history_no_splice: false,
            },
        ],
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    };
    let revoked = project_request(&fixture, second, periods, ProjectionMode::Rebuild, None);
    assert!(revoked.facet_tip.is_none());
    assert!(gitfacet_engine::refs::ref_oid(
        fixture.facets.path(),
        &gitfacet_engine::refs::branch_ref(&filter_hash, "main")
    )
    .unwrap()
    .is_none());
    assert_ne!(first, second);
}

#[test]
fn incremental_projection_reuses_checkpoint_and_rebuilds_on_revocation() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("visible"), b"one").unwrap();
    let first = fixture.commit("first");
    let base_periods = periods(&[""], &[]);
    let first_outcome = project_request(
        &fixture,
        first,
        base_periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );
    std::fs::write(fixture.work.join("visible"), b"two").unwrap();
    let second = fixture.commit("content");
    let checkpoint = gitacl_core::Checkpoint {
        last_upstream: first,
        facet_tip: first_outcome.facet_tip,
        periods_blob_oid: gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::periods_ref(&base_periods.filter_hash),
        )
        .unwrap()
        .unwrap(),
        periods_hash: base_periods.filter_hash,
    };
    let advanced = project_request(
        &fixture,
        second,
        base_periods.clone(),
        ProjectionMode::Incremental,
        Some(checkpoint.clone()),
    );
    assert!(!advanced.rebuilt);
    let grant = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: Some(second),
        include_dirs: vec!["new/".into()],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice: false,
    };
    std::fs::create_dir_all(fixture.work.join("new")).unwrap();
    std::fs::write(fixture.work.join("new/file"), b"new").unwrap();
    let third = fixture.commit("grant");
    let (canonical_blob, filter_hash) = periods_codec::encode(&[rule(&[""], &[]), grant]);
    let granted = gitacl_core::FacetPeriods {
        rules: vec![
            rule(&[""], &[]),
            PeriodRule {
                rule_id: Sha256([0; 32]),
                start_main: Some(second),
                include_dirs: vec!["new/".into()],
                include_files: vec![],
                exclude_paths: vec![],
                history_no_splice: false,
            },
        ],
        canonical_blob,
        canonical_blob_oid: Oid::ZERO,
        filter_hash,
    };
    let granted_outcome = project_request(
        &fixture,
        third,
        granted,
        ProjectionMode::Incremental,
        Some(checkpoint.clone()),
    );
    assert!(!granted_outcome.rebuilt);
    let revoked = periods(&["other/"], &[]);
    let revoked_outcome = project_request(
        &fixture,
        third,
        revoked,
        ProjectionMode::Incremental,
        Some(checkpoint),
    );
    assert!(revoked_outcome.rebuilt);
}

#[test]
fn freshness_gate_reports_serve_update_corruption_fence_and_identity() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("visible"), b"one").unwrap();
    let head = fixture.commit("head");
    std::fs::write(fixture.work.join("visible"), b"two").unwrap();
    let newer_head = fixture.commit("newer");
    let periods = periods(&[""], &[]);
    let outcome = project_request(
        &fixture,
        head,
        periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );
    let gate = FreshnessGate::new();
    let request = FreshnessRequest {
        key: key(&periods),
        branch: "main".into(),
        remote_head: head,
        periods: periods.clone(),
        identity_binding_version: 1,
        allow_content_lag: false,
    };
    assert!(matches!(
        gate.check(fixture.main.path(), fixture.facets.path(), &request, &EngineConfig::default()).unwrap(),
        FreshnessDecision::ServeNow { facet_tip, .. } if facet_tip == outcome.facet_tip
    ));
    let mut update = request.clone();
    update.remote_head = newer_head;
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            fixture.facets.path(),
            &update,
            &EngineConfig::default()
        ),
        Ok(FreshnessDecision::UpdateFirst { .. })
    ));
    gate.arm_fence(&request.key);
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            fixture.facets.path(),
            &request,
            &EngineConfig::default()
        )
        .unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::FenceArmed,
            ..
        }
    ));
    gate.clear_fence(&request.key);
    let mut identity = request.clone();
    identity.identity_binding_version = u64::MAX;
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            fixture.facets.path(),
            &identity,
            &EngineConfig::default()
        )
        .unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::IdentityUnboundOrReassigned,
            ..
        }
    ));
    let corrupt = fixture
        .facets
        .open()
        .unwrap()
        .write_blob(b"corrupt mapping")
        .unwrap()
        .detach();
    let corrupt = Oid::from_hex(&corrupt.to_string()).unwrap();
    Command::new("git")
        .args(["--git-dir"])
        .arg(fixture.facets.path())
        .args([
            "update-ref",
            &gitfacet_engine::refs::m2f_ref(&request.key.filter_hash),
            &corrupt.to_string(),
        ])
        .status()
        .unwrap();
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            fixture.facets.path(),
            &request,
            &EngineConfig::default()
        )
        .unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::CorruptMetadata,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn facet_engine_health_scans_cold_start_repositories() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("visible"), b"one").unwrap();
    let head = fixture.commit("head");
    let periods = periods(&[""], &[]);
    project_request(&fixture, head, periods, ProjectionMode::Rebuild, None);
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        ..EngineConfig::default()
    });
    let health = engine.health().await.unwrap();
    assert!(health.main_bytes > 0);
    assert!(health.facets_bytes > 0);
}

#[test]
fn replay_staging_preserves_live_refs_and_calls_alternate_path() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("visible")).unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"one").unwrap();
    let head = fixture.commit("head");
    std::fs::write(fixture.work.join("visible/file"), b"two").unwrap();
    let pushed = fixture.commit("pushed");
    let served_periods = periods(&["visible/"], &[]);
    let outcome = project_request(
        &fixture,
        head,
        served_periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );
    let request = ReplayRequest {
        key: key(&served_periods),
        branch: "main".into(),
        target_head: head,
        commits: vec![ReplayCommitInput {
            upstream_commit: pushed,
            tree: gitfacet_engine::commit::commit_tree(&fixture.main.open().unwrap(), pushed)
                .unwrap(),
            parents: vec![head],
            message: b"replay".to_vec(),
        }],
        periods: served_periods,
    };
    let main_ref = gitfacet_engine::refs::ref_oid(fixture.main.path(), "refs/heads/main").unwrap();
    let facet_ref = gitfacet_engine::refs::ref_oid(
        fixture.facets.path(),
        &gitfacet_engine::refs::branch_ref(&request.key.filter_hash, "main"),
    )
    .unwrap();
    let staging = replay::replay_into_staging_with_alternates(
        &EngineConfig {
            cache_root: fixture.dir.path().join("cache"),
            ..EngineConfig::default()
        },
        &fixture.main,
        &fixture.facets,
        &request,
        &[],
    )
    .unwrap();
    assert_eq!(staging.upstream_commit, pushed);
    drop(staging);
    assert_eq!(
        gitfacet_engine::refs::ref_oid(fixture.main.path(), "refs/heads/main").unwrap(),
        main_ref
    );
    assert_eq!(
        gitfacet_engine::refs::ref_oid(
            fixture.facets.path(),
            &gitfacet_engine::refs::branch_ref(&request.key.filter_hash, "main")
        )
        .unwrap(),
        facet_ref
    );
    assert!(outcome.facet_tip.is_some());
    let replay_outcome = replay::replay_onto_head(
        &EngineConfig {
            cache_root: fixture.dir.path().join("cache"),
            ..EngineConfig::default()
        },
        &fixture.main,
        &fixture.facets,
        request,
    )
    .unwrap();
    assert!(!replay_outcome.view_differs);
    let hidden_periods = periods(&[], &[]);
    let altered = replay::replay_onto_head(
        &EngineConfig {
            cache_root: fixture.dir.path().join("cache"),
            ..EngineConfig::default()
        },
        &fixture.main,
        &fixture.facets,
        ReplayRequest {
            key: key(&hidden_periods),
            branch: "main".into(),
            target_head: head,
            commits: vec![ReplayCommitInput {
                upstream_commit: pushed,
                tree: gitfacet_engine::commit::commit_tree(&fixture.main.open().unwrap(), pushed)
                    .unwrap(),
                parents: vec![head],
                message: b"altered replay".to_vec(),
            }],
            periods: hidden_periods,
        },
    )
    .unwrap();
    assert!(altered.view_differs);
}

#[tokio::test(flavor = "multi_thread")]
async fn facet_engine_fanout_is_selective_and_fences_failures() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("visible")).unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"one").unwrap();
    let head = fixture.commit("head");
    let periods = periods(&["visible/"], &[]);
    let key = key(&periods);
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        proactive_max_k: Some(1),
        ..EngineConfig::default()
    });
    engine
        .project_facet(ProjectRequest {
            key: key.clone(),
            branch: "main".into(),
            target_head: head,
            periods: periods.clone(),
            checkpoint: None,
            mode: ProjectionMode::Rebuild,
        })
        .await
        .unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"two").unwrap();
    let newer = fixture.commit("content");
    let result = engine
        .publish_push_and_fanout(FanoutRequest {
            upstream_head: newer,
            targets: vec![FanoutTarget {
                key: key.clone(),
                branch: "main".into(),
            }],
        })
        .await
        .unwrap();
    assert_eq!(result.updated, 1);
    assert_eq!(engine.health().await.unwrap().fenced_facets, 0);
    let facets_backup = fixture.dir.path().join("facets.git.backup");
    std::fs::rename(fixture.facets.path(), &facets_backup).unwrap();
    let result = engine
        .publish_push_and_fanout(FanoutRequest {
            upstream_head: newer,
            targets: vec![FanoutTarget {
                key,
                branch: "main".into(),
            }],
        })
        .await
        .unwrap();
    assert_eq!(result.failed.len(), 1);
    assert_eq!(engine.health().await.unwrap().fenced_facets, 1);
    std::fs::rename(facets_backup, fixture.facets.path()).unwrap();
}

#[test]
fn branch_fence_clears_without_deadlock_when_upstream_advances() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("visible")).unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"one").unwrap();
    let first = fixture.commit("first");
    let periods = periods(&["visible/"], &[]);
    let key = key(&periods);
    project_request(
        &fixture,
        first,
        periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );

    let gate = FreshnessGate::new();
    gate.arm_branch_fence(&key, "main", first);
    assert_eq!(gate.fenced_facets(), 1);

    std::fs::write(fixture.work.join("visible/file"), b"two").unwrap();
    let second = fixture.commit("second");
    let decision = gate
        .check(
            fixture.main.path(),
            fixture.facets.path(),
            &FreshnessRequest {
                key,
                branch: "main".into(),
                remote_head: second,
                periods,
                identity_binding_version: 0,
                allow_content_lag: false,
            },
            &EngineConfig::default(),
        )
        .unwrap();
    assert!(matches!(decision, FreshnessDecision::UpdateFirst { .. }));
    assert_eq!(gate.fenced_facets(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_project_facet_and_fanout_serialize_without_conflict() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("visible")).unwrap();
    std::fs::write(fixture.work.join("visible/file"), b"one").unwrap();
    let head = fixture.commit("head");
    let periods = periods(&["visible/"], &[]);
    let key = key(&periods);
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        ..EngineConfig::default()
    });
    engine
        .project_facet(ProjectRequest {
            key: key.clone(),
            branch: "main".into(),
            target_head: head,
            periods: periods.clone(),
            checkpoint: None,
            mode: ProjectionMode::Rebuild,
        })
        .await
        .unwrap();

    std::fs::write(fixture.work.join("visible/file"), b"two").unwrap();
    let newer = fixture.commit("newer");
    let (proj, fan) = tokio::join!(
        engine.project_facet(ProjectRequest {
            key: key.clone(),
            branch: "main".into(),
            target_head: newer,
            periods,
            checkpoint: None,
            mode: ProjectionMode::Incremental,
        }),
        engine.publish_push_and_fanout(FanoutRequest {
            upstream_head: newer,
            targets: vec![FanoutTarget {
                key,
                branch: "main".into(),
            }],
        }),
    );
    let proj = proj.unwrap();
    let fan = fan.unwrap();
    assert_eq!(proj.upstream_tip, newer);
    assert!(fan.failed.is_empty());
    assert_eq!(fan.updated, 1);
}
