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
    std::fs::write(
        fixture.work.join(".permissions"),
        "version: 2\nsymlinks: intra-facet\n",
    )
    .unwrap();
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
    run(&fixture.work, &["add", "run", "link", ".permissions"]);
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
fn project_keeps_readable_sibling_next_to_excluded_underscore_directory() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.work.join("docs/_")).unwrap();
    std::fs::write(fixture.work.join("docs/_/secret"), b"hidden").unwrap();
    std::fs::write(fixture.work.join("docs/item"), b"visible").unwrap();
    std::fs::write(fixture.work.join("root"), b"visible").unwrap();
    let head = fixture.commit("underscore exclusion");

    let mut native_rule = rule(&[""], &[]);
    native_rule.exclude_paths = vec!["docs/_".into()];
    let outcome = project_request(
        &fixture,
        head,
        with_rules(vec![native_rule]),
        ProjectionMode::Rebuild,
        None,
    );
    let tip = outcome
        .facet_tip
        .expect("projection should contain visible files");
    let tree = Command::new("git")
        .arg("-C")
        .arg(fixture.facets.path())
        .args(["ls-tree", "-r", "--name-only", &tip.to_hex()])
        .output()
        .unwrap();
    assert!(tree.status.success());
    let paths = String::from_utf8(tree.stdout).unwrap();
    let paths: Vec<_> = paths.lines().collect();
    assert!(paths.contains(&"docs/item"));
    assert!(paths.contains(&"root"));
    assert!(!paths.contains(&"docs/_"));
    assert!(!paths.contains(&"docs/_/secret"));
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
    // The side fork joins the mapped root in a single period. With a
    // grant on main it predates the grant, so inheriting main's rule on
    // the fork would expose side history. A hidden root also lacks m2f.
    let mut widened = rule(&[""], &[]);
    widened.start_main = Some(hidden);
    for (policy, needs_full_walk) in [
        (periods(&[""], &[]), false),
        (with_rules(vec![rule(&[], &["visible"]), widened]), true),
        (periods(&[], &["hidden", "side"]), true),
    ] {
        project_request(
            &fixture,
            hidden,
            policy.clone(),
            ProjectionMode::Rebuild,
            None,
        );
        let resumed = project_request(
            &fixture,
            merge,
            policy.clone(),
            ProjectionMode::Incremental,
            None,
        );
        let full = project_request(&fixture, merge, policy, ProjectionMode::Rebuild, None);
        assert_eq!(resumed.rebuilt, needs_full_walk);
        assert_eq!(resumed.facet_tip, full.facet_tip);
    }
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
    // A caller cannot lend an older boundary with the newer mapping roots.
    let stale = project_request(
        &fixture,
        second,
        base_periods.clone(),
        ProjectionMode::Incremental,
        Some(checkpoint.clone()),
    );
    assert!(stale.rebuilt);
    assert_eq!(stale.facet_tip, advanced.facet_tip);
    // Restore the branch and both mapping roots to the boundary being lent.
    project_request(
        &fixture,
        first,
        base_periods.clone(),
        ProjectionMode::Rebuild,
        None,
    );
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
        allow_content_lag: false,
    };
    assert!(matches!(
        gate.check(fixture.main.path(), &fixture.facets, &request, &EngineConfig::default()).unwrap(),
        FreshnessDecision::ServeNow { facet_tip, .. } if facet_tip == outcome.facet_tip
    ));
    let mut invalid_rules = request.clone();
    invalid_rules.key.filter_hash = Sha256([9; 32]);
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            &fixture.facets,
            &invalid_rules,
            &EngineConfig::default()
        ),
        Ok(FreshnessDecision::NeverServe {
            reason: NeverServeReason::InvalidRules,
            ..
        })
    ));
    let mut update = request.clone();
    update.remote_head = newer_head;
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            &fixture.facets,
            &update,
            &EngineConfig::default()
        ),
        Ok(FreshnessDecision::UpdateFirst { .. })
    ));
    gate.arm_fence(&request.key);
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            &fixture.facets,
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
            &fixture.facets,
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

#[test]
fn freshness_gate_fails_on_corrupt_facet_ref_but_preserves_absent_ref_behavior() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("visible"), b"one").unwrap();
    let head = fixture.commit("head");
    let periods = periods(&[""], &[]);
    let request = FreshnessRequest {
        key: key(&periods),
        branch: "main".into(),
        remote_head: head,
        periods: periods.clone(),
        allow_content_lag: false,
    };
    let outcome = project_request(&fixture, head, periods, ProjectionMode::Rebuild, None);
    assert!(outcome.facet_tip.is_some());

    let facet_ref = gitfacet_engine::refs::branch_ref(&request.key.filter_hash, "main");
    let facet_ref_path = fixture.facets.path().join(&facet_ref);
    std::fs::write(&facet_ref_path, b"not-an-object-id\n").unwrap();
    let gate = FreshnessGate::new();
    assert_eq!(
        gate.check(
            fixture.main.path(),
            &fixture.facets,
            &request,
            &EngineConfig::default()
        ),
        Err(gitacl_core::EngineError::CorruptMetadata)
    );

    std::fs::remove_file(facet_ref_path).unwrap();
    assert!(matches!(
        gate.check(
            fixture.main.path(),
            &fixture.facets,
            &request,
            &EngineConfig::default()
        )
        .unwrap(),
        FreshnessDecision::ServeNow {
            facet_tip: None,
            ..
        }
    ));
}

fn point_ref_at_garbage(facets: &FacetRepository, name: &str) {
    let repo = facets.open().unwrap();
    let blob = repo.write_blob(b"garbage").unwrap();
    run(facets.path(), &["update-ref", name, &blob.to_string()]);
}

#[tokio::test]
async fn a_restarted_engine_checks_each_facet_at_its_first_use() {
    use gitfacet_engine::refs::{f2m_ref, m2f_ref, periods_ref, ref_oid};
    let fixture = Fixture::new();
    for dir in ["a", "b"] {
        std::fs::create_dir_all(fixture.work.join(dir)).unwrap();
        std::fs::write(fixture.work.join(dir).join("file"), dir).unwrap();
    }
    let head = fixture.commit("head");
    let rebuild = |periods: &gitacl_core::FacetPeriods| ProjectRequest {
        key: key(periods),
        branch: "main".into(),
        target_head: head,
        periods: periods.clone(),
        checkpoint: None,
        mode: ProjectionMode::Rebuild,
    };
    let read = |periods: &gitacl_core::FacetPeriods| FreshnessRequest {
        key: key(periods),
        branch: "main".into(),
        remote_head: head,
        periods: periods.clone(),
        allow_content_lag: false,
    };
    let config = EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        ..EngineConfig::default()
    };
    let (healthy, damaged) = (periods(&["a/"], &[]), periods(&["b/"], &[]));
    let engine = FacetEngine::new(config.clone());
    engine.project_facet(rebuild(&healthy)).await.unwrap();
    let tip = engine
        .project_facet(rebuild(&damaged))
        .await
        .unwrap()
        .facet_tip;

    for name in [periods_ref, f2m_ref, m2f_ref].map(|name| name(&damaged.filter_hash)) {
        point_ref_at_garbage(&fixture.facets, &name);
        let garbage = ref_oid(fixture.facets.path(), &name).unwrap();
        let engine = FacetEngine::new(config.clone());
        assert!(matches!(
            engine.freshness(read(&healthy)).await.unwrap(),
            FreshnessDecision::ServeNow { .. }
        ));
        // Opening the repository and reading one facet leaves the other one alone.
        assert_eq!(ref_oid(fixture.facets.path(), &name).unwrap(), garbage);
        assert!(matches!(
            engine.freshness(read(&damaged)).await.unwrap(),
            FreshnessDecision::NeverServe {
                reason: NeverServeReason::CorruptMetadata,
                requires_rebuild: true,
            }
        ));
        let rebuilt = engine.project_facet(rebuild(&damaged)).await.unwrap();
        assert_eq!(rebuilt.facet_tip, tip);
        assert!(matches!(
            engine.freshness(read(&damaged)).await.unwrap(),
            FreshnessDecision::ServeNow { facet_tip, .. } if facet_tip == tip
        ));
    }
}

#[tokio::test]
async fn a_mapping_is_checked_once_until_a_lookup_finds_damage() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("file"), "one").unwrap();
    let head = fixture.commit("head");
    let periods = periods(&[""], &[]);
    let tip = project_request(
        &fixture,
        head,
        periods.clone(),
        ProjectionMode::Rebuild,
        None,
    )
    .facet_tip
    .unwrap();
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        ..EngineConfig::default()
    });
    let request = FreshnessRequest {
        key: key(&periods),
        branch: "main".into(),
        remote_head: head,
        periods,
        allow_content_lag: false,
    };
    let served = |decision| matches!(decision, FreshnessDecision::ServeNow { .. });
    assert!(served(engine.freshness(request.clone()).await.unwrap()));
    assert_eq!(
        engine.read_f2m(&request.key, tip).await.unwrap(),
        Some(head)
    );

    let root = gitfacet_engine::refs::f2m_ref(&request.key.filter_hash);
    let root = gitfacet_engine::refs::ref_oid(fixture.facets.path(), &root);
    let root = gix::ObjectId::from_bytes_or_panic(root.unwrap().unwrap().as_bytes());
    let repo = fixture.facets.open().unwrap();
    let root = repo.find_tree(root).unwrap();
    let bucket = root
        .find_entry(&tip.to_hex()[..2])
        .unwrap()
        .id()
        .to_string();
    let object = fixture.facets.path().join("objects").join(&bucket[..2]);
    std::fs::remove_file(object.join(&bucket[2..])).unwrap();

    // The facet itself is intact and its mapping is not read again.
    assert!(served(engine.freshness(request.clone()).await.unwrap()));
    assert!(engine.read_f2m(&request.key, tip).await.is_err());
    assert!(matches!(
        engine.freshness(request).await.unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::CorruptMetadata,
            ..
        }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_that_meets_damage_makes_the_next_request_rebuild() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("file"), "one").unwrap();
    let first = fixture.commit("first");
    let bucket = first.0[0];
    let mut parent = first;
    while parent.0[0] == bucket {
        std::fs::write(fixture.work.join("file"), parent.to_hex()).unwrap();
        parent = fixture.commit("next");
    }
    let periods = periods(&[""], &[]);
    let request = |target_head, mode, checkpoint| ProjectRequest {
        key: key(&periods),
        branch: "main".into(),
        target_head,
        periods: periods.clone(),
        checkpoint,
        mode,
    };
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_path_buf(),
        ..EngineConfig::default()
    });
    let rebuild = request(parent, ProjectionMode::Rebuild, None);
    engine.project_facet(rebuild).await.unwrap();

    // A new upstream commit whose entry belongs to the same mapping bucket as the first one.
    use gix::prelude::Write;
    let main = fixture.main.open().unwrap();
    let tree = main
        .find_commit(gix::ObjectId::from_bytes_or_panic(parent.as_bytes()))
        .unwrap()
        .tree_id()
        .unwrap();
    let who = "tests <tests@example.invalid> 1700000000 +0000";
    let head = (0..)
        .map(|n| format!("tree {tree}\nparent {parent}\nauthor {who}\ncommitter {who}\n\n{n}\n"))
        .find_map(|text| {
            let kind = gix::object::Kind::Commit;
            let id = gix::objs::compute_hash(gix::hash::Kind::Sha1, kind, text.as_bytes()).unwrap();
            (id.as_bytes()[0] == bucket)
                .then(|| main.objects.write_buf(kind, text.as_bytes()).unwrap())
        })
        .unwrap();
    run(
        fixture.main.path(),
        &["update-ref", "refs/heads/main", &head.to_string()],
    );
    let head = Oid::from_hex(&head.to_string()).unwrap();

    let root = gitfacet_engine::refs::m2f_ref(&periods.filter_hash);
    let spec = format!("{root}^{{tree}}:{bucket:02x}");
    let damaged = Command::new("git")
        .arg("--git-dir")
        .arg(fixture.facets.path())
        .args(["rev-parse", &spec])
        .output()
        .unwrap();
    let damaged = String::from_utf8(damaged.stdout).unwrap();
    let (dir, file) = damaged.trim().split_at(2);
    std::fs::remove_file(fixture.facets.path().join("objects").join(dir).join(file)).unwrap();

    let read = || {
        engine.freshness(FreshnessRequest {
            key: key(&periods),
            branch: "main".into(),
            remote_head: head,
            periods: periods.clone(),
            allow_content_lag: false,
        })
    };
    let FreshnessDecision::UpdateFirst { checkpoint, .. } = read().await.unwrap() else {
        panic!("the facet is one commit behind");
    };
    let update = request(head, ProjectionMode::Incremental, checkpoint);
    assert!(engine.project_facet(update).await.is_err());
    assert!(matches!(
        read().await.unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::CorruptMetadata,
            requires_rebuild: true,
        }
    ));
    let rebuild = request(head, ProjectionMode::Rebuild, None);
    engine.project_facet(rebuild).await.unwrap();
    assert!(matches!(
        read().await.unwrap(),
        FreshnessDecision::ServeNow { .. }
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
                periods: None,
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
                periods: None,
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
            &fixture.facets,
            &FreshnessRequest {
                key,
                branch: "main".into(),
                remote_head: second,
                periods,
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
                periods: None,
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

fn with_rules(rules: Vec<PeriodRule>) -> gitacl_core::FacetPeriods {
    let (canonical, hash) = periods_codec::encode(&rules);
    periods_codec::decode_and_verify(&canonical, hash, 32, 65536).unwrap()
}

fn probe(periods: &gitacl_core::FacetPeriods, head: Oid) -> FreshnessRequest {
    FreshnessRequest {
        key: key(periods),
        branch: "main".into(),
        remote_head: head,
        periods: periods.clone(),
        allow_content_lag: false,
    }
}

#[tokio::test]
async fn fenced_admin_and_new_grant_fit_a_one_commit_budget() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("public"), "visible").unwrap();
    std::fs::write(fixture.work.join("secret"), "hidden").unwrap();
    fixture.commit("root");
    std::fs::write(fixture.work.join("public"), "visible again").unwrap();
    let before = fixture.commit("before");
    let admin = periods(&[""], &[]);
    let old = periods(&[], &["public"]);
    for policy in [&admin, &old] {
        project_request(
            &fixture,
            before,
            policy.clone(),
            ProjectionMode::Rebuild,
            None,
        );
    }
    let engine = FacetEngine::new(EngineConfig {
        cache_root: fixture.dir.path().to_owned(),
        max_history_commits: 1,
        ..Default::default()
    });
    std::fs::write(fixture.work.join(".permissions"), "grant").unwrap();
    let grant = fixture.commit("GRANT");
    for policy in [&admin, &old] {
        engine
            .arm_branch_revocation_fence(&key(policy), "main", grant)
            .await
            .unwrap();
        assert!(matches!(
            engine.freshness(probe(policy, grant)).await.unwrap(),
            FreshnessDecision::NeverServe {
                reason: NeverServeReason::FenceArmed,
                ..
            }
        ));
    }
    let mut next = rule(&[], &["public", "secret"]);
    next.start_main = Some(grant);
    next.history_no_splice = true;
    let granted = with_rules(vec![old.rules[0].clone(), next]);
    for policy in [&admin, &granted] {
        let projected = engine
            .project_facet(ProjectRequest {
                key: key(policy),
                branch: "main".into(),
                target_head: grant,
                periods: policy.clone(),
                mode: ProjectionMode::Incremental,
                checkpoint: None,
            })
            .await
            .unwrap();
        assert!(!projected.rebuilt);
        assert_eq!(projected.m2f.len(), 1);
        let full = project_request(
            &fixture,
            grant,
            policy.clone(),
            ProjectionMode::Rebuild,
            None,
        );
        assert_eq!(projected.facet_tip, full.facet_tip);
    }
    // Projector access alone never authorizes readers. Only publishing the
    // matching head clears the fence, even for an unrelated changed path.
    assert!(matches!(
        engine.freshness(probe(&admin, grant)).await.unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::FenceArmed,
            ..
        }
    ));
    let outcome = engine
        .publish_push_and_fanout(FanoutRequest {
            upstream_head: grant,
            targets: vec![FanoutTarget {
                key: key(&admin),
                branch: "main".into(),
                periods: Some(admin.clone()),
            }],
        })
        .await
        .unwrap();
    assert_eq!(outcome.updated, 1);
    assert!(matches!(
        engine.freshness(probe(&admin, grant)).await.unwrap(),
        FreshnessDecision::ServeNow { .. }
    ));
    assert!(matches!(
        engine.freshness(probe(&old, grant)).await.unwrap(),
        FreshnessDecision::NeverServe {
            reason: NeverServeReason::FenceArmed,
            ..
        }
    ));
    engine.prune_facet_branch(&key(&old), "main").await.unwrap();
    assert_eq!(engine.health().await.unwrap().fenced_facets, 1);
    assert_eq!(engine.facet_ref(&key(&old), "main").await.unwrap(), None);
}

#[test]
fn grant_probes_shorter_prefixes_and_rejects_corrupt_mappings() {
    let fixture = Fixture::new();
    std::fs::write(fixture.work.join("public"), "a").unwrap();
    let base = fixture.commit("root");
    let old = periods(&[], &["public"]);
    project_request(&fixture, base, old.clone(), ProjectionMode::Rebuild, None);
    std::fs::write(fixture.work.join("one"), "b").unwrap();
    let mut one = rule(&[], &["one", "public"]);
    one.start_main = Some(fixture.commit("first grant"));
    std::fs::write(fixture.work.join("two"), "c").unwrap();
    let tip = fixture.commit("second grant");
    let mut two = rule(&[], &["one", "public", "two"]);
    two.start_main = Some(tip);
    let new = with_rules(vec![old.rules[0].clone(), one, two]);
    let delta = project_request(
        &fixture,
        tip,
        new.clone(),
        ProjectionMode::Incremental,
        None,
    );
    assert!(!delta.rebuilt);
    assert_eq!(delta.m2f.len(), 2);
    assert_eq!(
        delta.facet_tip,
        project_request(&fixture, tip, new.clone(), ProjectionMode::Rebuild, None).facet_tip
    );
    // Neither the target nor a shorter prefix may supply a corrupt root.
    for hash in [new.filter_hash, old.filter_hash] {
        run(
            fixture.facets.path(),
            &[
                "update-ref",
                &gitfacet_engine::refs::m2f_ref(&hash),
                &tip.to_hex(),
            ],
        );
    }
    assert!(project_request(&fixture, tip, new, ProjectionMode::Incremental, None).rebuilt);
}

#[tokio::test]
async fn retroactive_revoke_and_retained_move_cannot_reuse_fenced_history() {
    for retained in [false, true] {
        let fixture = Fixture::new();
        std::fs::write(fixture.work.join("public"), "visible").unwrap();
        std::fs::write(fixture.work.join("secret"), "must disappear").unwrap();
        let base = fixture.commit("before");
        let old = periods(&[""], &[]);
        let original = project_request(&fixture, base, old.clone(), ProjectionMode::Rebuild, None);
        let cp = gitacl_core::Checkpoint {
            last_upstream: base,
            facet_tip: original.facet_tip,
            periods_hash: old.filter_hash,
            periods_blob_oid: gitfacet_engine::refs::ref_oid(
                fixture.facets.path(),
                &gitfacet_engine::refs::periods_ref(&old.filter_hash),
            )
            .unwrap()
            .unwrap(),
        };
        let narrow = if retained {
            run(&fixture.work, &["mv", "secret", "private"]);
            let mut r = rule(&[""], &[]);
            r.exclude_paths = vec!["secret".into(), "private".into()];
            r.history_no_splice = true;
            with_rules(vec![r])
        } else {
            std::fs::write(fixture.work.join(".permissions"), "revoke").unwrap();
            periods(&[], &["public"])
        };
        let head = fixture.commit("narrow");
        let engine = FacetEngine::new(EngineConfig {
            cache_root: fixture.dir.path().to_owned(),
            ..Default::default()
        });
        engine
            .arm_branch_revocation_fence(&key(&old), "main", head)
            .await
            .unwrap();
        let out = engine
            .project_facet(ProjectRequest {
                key: key(&narrow),
                branch: "main".into(),
                target_head: head,
                periods: narrow.clone(),
                mode: ProjectionMode::Incremental,
                checkpoint: Some(cp),
            })
            .await
            .unwrap();
        assert!(out.rebuilt);
        assert!(matches!(
            engine.freshness(probe(&old, head)).await.unwrap(),
            FreshnessDecision::NeverServe {
                reason: NeverServeReason::FenceArmed,
                ..
            }
        ));
        let objects = Command::new("git")
            .arg("-C")
            .arg(fixture.facets.path())
            .args(["rev-list", "--objects", &out.facet_tip.unwrap().to_hex()])
            .output()
            .unwrap();
        assert!(objects.status.success());
        let names = String::from_utf8(objects.stdout).unwrap();
        assert!(names.contains("public"));
        assert!(!names.contains("secret") && !names.contains("private"));
        engine.prune_facet_branch(&key(&old), "main").await.unwrap();
        assert_eq!(engine.health().await.unwrap().fenced_facets, 1);
        assert!(matches!(
            engine.freshness(probe(&narrow, head)).await.unwrap(),
            FreshnessDecision::ServeNow { .. }
        ));
    }
}

#[test]
fn passthrough_matches_general_filter_and_strips_signature_headers() {
    use std::io::Write;
    use std::process::Stdio;
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.work.join("nested")).unwrap();
    std::fs::write(fixture.work.join("nested/file"), "unchanged").unwrap();
    fixture.commit("root");
    std::fs::write(fixture.work.join("another"), "new").unwrap();
    let unsigned = fixture.commit("second");
    let raw = Command::new("git")
        .arg("-C")
        .arg(&fixture.work)
        .args(["cat-file", "commit", "HEAD"])
        .output()
        .unwrap();
    let signed = String::from_utf8(raw.stdout).unwrap().replacen(
        "\n\n",
        "\ngpgsig synthetic\n second line\ngpgsig-sha256 synthetic\n\n",
        1,
    );
    let mut child = Command::new("git")
        .arg("-C")
        .arg(fixture.main.path())
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(signed.as_bytes())
        .unwrap();
    let raw = child.wait_with_output().unwrap();
    assert!(raw.status.success());
    let tip = Oid::from_hex(String::from_utf8_lossy(&raw.stdout).trim()).unwrap();
    let mut general = rule(&[""], &[]);
    general.exclude_paths.push("absent".into());
    let baseline = project_request(
        &fixture,
        tip,
        with_rules(vec![general]),
        ProjectionMode::Rebuild,
        None,
    );
    let fast = project_request(
        &fixture,
        tip,
        periods(&[""], &[]),
        ProjectionMode::Rebuild,
        None,
    );
    assert_eq!(fast.facet_tip, Some(unsigned));
    assert_ne!(fast.facet_tip, Some(tip));
    assert_eq!(fast.facet_tip, baseline.facet_tip);
    assert_eq!(fast.m2f, baseline.m2f);
}
