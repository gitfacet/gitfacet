use gitacl_core::{
    FacetKey, FacetPeriods, FacetStore, FreshnessDecision, FreshnessRequest, ProjectRequest,
    ProjectionMode, TenantContext,
};
use gitfacet_engine::{
    layout::{FacetRepository, MainRepository},
    periods_codec, refs, EngineConfig, FacetEngine, Oid, PeriodRule, Sha256,
};
use std::collections::HashSet;
use std::process::Command;
use tempfile::tempdir;

#[tokio::test]
async fn busy_purge_clears_retryable_state_and_deletes_after_reader_release() {
    let dir = tempdir().unwrap();
    let engine = FacetEngine::new(EngineConfig {
        cache_root: dir.path().join("cache"),
        ..Default::default()
    });
    let tenant = TenantContext {
        id: "tenant".into(),
        repo: "org/repo".into(),
        branch: "main".into(),
    };
    let key = tenant.cache_key();
    let main = engine.main_repo_path(&key).await.unwrap();
    let reader = engine.acquire_reader_guard(&key).await.unwrap();
    assert_eq!(
        engine.purge_repo("tenant", "org/repo").await,
        Err(gitacl_core::EngineError::Busy)
    );
    assert!(main.exists());
    drop(reader);
    engine.purge_repo("tenant", "org/repo").await.unwrap();
    assert!(!main.exists());
}

#[tokio::test]
async fn busy_purge_recovers_and_deletes_disk_after_active_reader_drops() {
    let dir = tempdir().unwrap();
    let engine = FacetEngine::new(EngineConfig {
        cache_root: dir.path().join("cache"),
        ..Default::default()
    });
    let tenant = TenantContext {
        id: "tenant".into(),
        repo: "org/repo".into(),
        branch: "main".into(),
    };
    let key = tenant.cache_key();
    let main = engine.main_repo_path(&key).await.unwrap();
    let sentinel = main.join("stale-marker");
    std::fs::write(&sentinel, b"old").unwrap();

    let reader = engine.acquire_reader_guard(&key).await.unwrap();
    assert_eq!(
        engine.purge_repo("tenant", "org/repo").await,
        Err(gitacl_core::EngineError::Busy)
    );
    assert!(sentinel.exists());
    drop(reader);

    // Without issuing a second purge call, background drain removes the stale tree and live
    // requests recover cleanly without returning Busy forever.
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while sentinel.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("deferred purge must drain disk after reader drops");

    let reopened = engine.main_repo_path(&key).await.unwrap();
    assert!(reopened.join("HEAD").exists());
    assert!(!sentinel.exists());
}

#[test]
fn layout_is_private_and_rejects_traversal() {
    let dir = tempdir().unwrap();
    let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
    assert!(main.path().join("HEAD").exists());
    assert!(MainRepository::new(dir.path(), "tenant", "../escape").is_err());
}

#[test]
fn periods_preserve_chronological_order_independent_of_oid_bytes() {
    let rules = vec![
        PeriodRule {
            rule_id: gitfacet_engine::Sha256([0; 32]),
            start_main: None,
            include_dirs: vec!["".into()],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: false,
        },
        PeriodRule {
            rule_id: gitfacet_engine::Sha256([0; 32]),
            start_main: Some(Oid([0xff; 20])),
            include_dirs: vec!["src/".into()],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: true,
        },
        PeriodRule {
            rule_id: gitfacet_engine::Sha256([0; 32]),
            start_main: Some(Oid([0x01; 20])),
            include_dirs: vec!["src/".into()],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: false,
        },
    ];
    let (blob, hash) = periods_codec::encode(&rules);
    let decoded = periods_codec::decode_and_verify(&blob, hash, 10, 4096).unwrap();
    assert_eq!(decoded.rules[1].start_main, Some(Oid([0xff; 20])));
    assert_eq!(decoded.rules[2].start_main, Some(Oid([0x01; 20])));
}

#[test]
fn mapping_lookup_and_incremental_updates_preserve_untouched_buckets() {
    use gitfacet_engine::mapping;

    let dir = tempdir().unwrap();
    let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
    let first_key = Oid([0x10; 20]);
    let second_key = Oid([0x20; 20]);
    let first_value = Oid([0xa0; 20]);
    let second_value = Oid([0xb0; 20]);
    let root =
        mapping::stage_mapping_updates(main.path(), None, &[(first_key, first_value)]).unwrap();
    assert_eq!(
        mapping::lookup(main.path(), root, Oid([0x30; 20])).unwrap(),
        None
    );
    assert_eq!(
        mapping::lookup(main.path(), root, first_key).unwrap(),
        Some(first_value)
    );
    let next =
        mapping::stage_mapping_updates(main.path(), Some(root), &[(second_key, second_value)])
            .unwrap();
    assert_eq!(
        mapping::lookup(main.path(), next, first_key).unwrap(),
        Some(first_value)
    );
    assert_eq!(
        mapping::lookup(main.path(), next, second_key).unwrap(),
        Some(second_value)
    );
    assert_eq!(mapping::enumerate(main.path(), next).unwrap().len(), 2);
    mapping::validate_with_repo(&main.open().unwrap(), next, &mut HashSet::new()).unwrap();
}

#[test]
fn facet_transaction_has_atomic_cas_and_namespace_deletion() {
    let dir = tempdir().unwrap();
    let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
    let facets = FacetRepository::new(&main).unwrap();
    let commit = git_commit(main.path());
    let hash = Sha256([0x44; 32]);
    let repo = facets.open().unwrap();
    let periods = repo.write_blob(b"periods").unwrap().detach();
    let periods = Oid::from_hex(&periods.to_string()).unwrap();
    let root =
        gitfacet_engine::mapping::stage_mapping_updates(facets.path(), None, &[(commit, commit)])
            .unwrap();
    refs::commit_facet_transaction(
        main.path(),
        facets.path(),
        &hash,
        "main",
        Some(commit),
        commit,
        periods,
        root,
        root,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        refs::ref_oid(facets.path(), &refs::branch_ref(&hash, "main")).unwrap(),
        Some(commit)
    );
    assert_eq!(
        refs::commit_facet_transaction(
            main.path(),
            facets.path(),
            &hash,
            "main",
            Some(commit),
            commit,
            periods,
            root,
            root,
            None,
            None,
            None,
            None,
            None,
        ),
        Err(gitfacet_engine::EngineError::ConcurrentConflict)
    );
    std::process::Command::new("git")
        .arg("--git-dir")
        .arg(facets.path())
        .args(["pack-refs", "--all"])
        .status()
        .unwrap();
    assert_eq!(refs::delete_namespace(facets.path(), &hash).unwrap(), 5);
    assert!(
        refs::ref_oid(facets.path(), &refs::branch_ref(&hash, "main"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn ref_oid_distinguishes_missing_packed_and_failed_reads() {
    let dir = tempdir().unwrap();
    let repo = dir.path().join("refs.git");
    assert!(Command::new("git")
        .args(["init", "--bare", repo.to_str().unwrap()])
        .status()
        .unwrap()
        .success());

    assert_eq!(refs::ref_oid(&repo, "refs/heads/missing").unwrap(), None);
    let commit = git_commit(&repo);
    assert!(Command::new("git")
        .args([
            "--git-dir",
            repo.to_str().unwrap(),
            "update-ref",
            "refs/heads/loose",
            &commit.to_string(),
        ])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/loose").unwrap(),
        Some(commit)
    );
    assert!(Command::new("git")
        .args(["--git-dir", repo.to_str().unwrap(), "pack-refs", "--all"])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/loose").unwrap(),
        Some(commit)
    );

    std::fs::create_dir_all(repo.join("refs/heads")).unwrap();
    std::fs::write(repo.join("refs/heads/corrupt"), b"not-an-object-id\n").unwrap();
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/corrupt"),
        Err(gitfacet_engine::EngineError::CorruptMetadata)
    );
    assert!(matches!(
        refs::ref_oid(&dir.path().join("does-not-exist.git"), "refs/heads/main"),
        Err(gitfacet_engine::EngineError::Internal)
    ));
}

/// The gateway logs the engine error text: a read the operating system refused must not be
/// reported as corruption. A self-referencing symlink and a directory in place of the file fail
/// to read even for root.
#[cfg(unix)]
#[test]
fn ref_oid_reports_io_failures_apart_from_corruption() {
    use gitfacet_engine::EngineError;
    use std::os::unix::fs::symlink;

    let dir = tempdir().unwrap();
    let repo = dir.path().join("refs.git");
    assert!(Command::new("git")
        .args(["init", "--bare", repo.to_str().unwrap()])
        .status()
        .unwrap()
        .success());

    std::fs::write(repo.join("refs/heads/corrupt"), b"not-an-object-id\n").unwrap();
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/corrupt"),
        Err(EngineError::CorruptMetadata)
    );

    symlink("unreadable", repo.join("refs/heads/unreadable")).unwrap();
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/unreadable"),
        Err(EngineError::Unavailable)
    );

    std::fs::write(repo.join("packed-refs"), b"not a packed ref line\n").unwrap();
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/absent"),
        Err(EngineError::CorruptMetadata)
    );

    std::fs::remove_file(repo.join("packed-refs")).unwrap();
    std::fs::create_dir(repo.join("packed-refs")).unwrap();
    assert_eq!(
        refs::ref_oid(&repo, "refs/heads/absent"),
        Err(EngineError::Unavailable)
    );
}

fn git_commit(repo: &std::path::Path) -> Oid {
    let tree = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(["mktree"])
        .output()
        .unwrap();
    let tree = String::from_utf8_lossy(&tree.stdout).trim().to_string();
    let commit = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(["commit-tree", &tree, "-m", "root"])
        .env("GIT_AUTHOR_NAME", "tests")
        .env("GIT_AUTHOR_EMAIL", "tests@example.invalid")
        .env("GIT_COMMITTER_NAME", "tests")
        .env("GIT_COMMITTER_EMAIL", "tests@example.invalid")
        .output()
        .unwrap();
    let commit = String::from_utf8_lossy(&commit.stdout).trim().to_string();
    std::process::Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(["update-ref", "refs/heads/main", &commit])
        .status()
        .unwrap();
    Oid::from_hex(&commit).unwrap()
}

fn namespace_fixture(dir: &std::path::Path) -> (MainRepository, FacetRepository, Oid, Oid, Sha256) {
    let main = MainRepository::new(dir, "tenant", "org/repo").unwrap();
    let facets = FacetRepository::new(&main).unwrap();
    let commit = git_commit(main.path());
    let rule = PeriodRule {
        rule_id: Sha256([0; 32]),
        start_main: None,
        include_dirs: vec![String::new()],
        include_files: Vec::new(),
        exclude_paths: Vec::new(),
        history_no_splice: false,
    };
    let (bytes, computed_hash) = periods_codec::encode(&[rule]);
    let periods = facets.open().unwrap().write_blob(&bytes).unwrap().detach();
    let periods = Oid::from_hex(&periods.to_string()).unwrap();
    let mapping =
        gitfacet_engine::mapping::stage_mapping_updates(facets.path(), None, &[(commit, commit)])
            .unwrap();
    refs::commit_facet_transaction(
        main.path(),
        facets.path(),
        &computed_hash,
        "main",
        Some(commit),
        commit,
        periods,
        mapping,
        mapping,
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    (main, facets, commit, periods, computed_hash)
}

#[test]
fn scan_and_validate_namespaces_rejects_corrupt_periods() {
    let dir = tempdir().unwrap();
    let (main, facets, _, _, hash) = namespace_fixture(dir.path());
    let corrupt = facets
        .open()
        .unwrap()
        .write_blob(b"corrupt")
        .unwrap()
        .detach();
    let corrupt = Oid::from_hex(&corrupt.to_string()).unwrap();
    Command::new("git")
        .args(["--git-dir"])
        .arg(facets.path())
        .args(["update-ref", &refs::periods_ref(&hash), &corrupt.to_hex()])
        .status()
        .unwrap();
    let bad = refs::scan_and_validate_namespaces(main.path(), facets.path(), 32, 4096).unwrap();
    assert!(bad.contains(&hash.to_hex()));
}

#[test]
fn scan_and_validate_namespaces_rejects_missing_upstream() {
    let dir = tempdir().unwrap();
    let (main, facets, _, _, hash) = namespace_fixture(dir.path());
    Command::new("git")
        .args(["--git-dir"])
        .arg(facets.path())
        .args(["update-ref", "-d", &refs::upstream_ref(&hash, "main")])
        .status()
        .unwrap();
    let bad = refs::scan_and_validate_namespaces(main.path(), facets.path(), 32, 4096).unwrap();
    assert!(bad.contains(&hash.to_hex()));
}

#[test]
fn scan_and_validate_namespaces_rejects_corrupt_mapping_trees() {
    for mapping_ref in [true, false] {
        let dir = tempdir().unwrap();
        let (main, facets, _, periods, hash) = namespace_fixture(dir.path());
        let corrupt = facets
            .open()
            .unwrap()
            .write_blob(b"not a mapping tree")
            .unwrap()
            .detach();
        let corrupt = Oid::from_hex(&corrupt.to_string()).unwrap();
        let name = if mapping_ref {
            refs::m2f_ref(&hash)
        } else {
            refs::f2m_ref(&hash)
        };
        Command::new("git")
            .args(["--git-dir"])
            .arg(facets.path())
            .args(["update-ref", &name, &corrupt.to_hex()])
            .status()
            .unwrap();
        let bad = refs::scan_and_validate_namespaces(main.path(), facets.path(), 32, 4096).unwrap();
        assert!(
            bad.contains(&hash.to_hex()),
            "periods object was {periods:?}"
        );
    }
}

#[tokio::test]
async fn maintain_repack_does_not_duplicate_main_blobs() {
    let dir = tempdir().unwrap();
    let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
    let facets = FacetRepository::new(&main).unwrap();
    let main_repo = main.open().unwrap();
    let blob = main_repo.write_blob(b"main blob").unwrap().detach();
    let blob_hex = blob.to_string();
    facets
        .open()
        .unwrap()
        .write_object(gix::objs::Tree {
            entries: vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryMode::try_from(0o100644).unwrap(),
                filename: "README".into(),
                oid: blob,
            }],
        })
        .unwrap();
    let report = gitfacet_engine::maintenance::maintain_report(facets.path(), 0).await;
    assert!(report.repack_ok || !facets.path().join("objects/pack").exists());
    let packed = std::fs::read_dir(facets.path().join("objects/pack"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "idx"))
        .any(|entry| {
            Command::new("git")
                .args(["verify-pack", "-v"])
                .arg(entry.path())
                .output()
                .ok()
                .is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains(&blob_hex))
        });
    assert!(!packed);
}

#[tokio::test(flavor = "multi_thread")]
async fn maintain_defers_repack_for_active_readers() {
    let dir = tempdir().unwrap();
    let main = MainRepository::new(dir.path(), "tenant", "org/repo").unwrap();
    let facets = FacetRepository::new(&main).unwrap();
    let _reader = facets.reader_guard();
    let report =
        gitfacet_engine::maintenance::maintain_report(facets.path(), facets.active_readers()).await;
    assert!(report.deferred_due_to_readers);
    assert!(report.prune_skipped_readers);
}

#[test]
fn purge_orphaned_facets_removes_packed_namespace_refs() {
    let dir = tempdir().unwrap();
    let (main, facets, _, _, hash) = namespace_fixture(dir.path());
    Command::new("git")
        .args(["--git-dir"])
        .arg(facets.path())
        .args(["pack-refs", "--all"])
        .status()
        .unwrap();
    let removed =
        gitfacet_engine::maintenance::purge_orphaned_facets(&facets, &HashSet::new()).unwrap();
    assert!(removed > 0);
    assert!(
        refs::ref_oid(facets.path(), &refs::branch_ref(&hash, "main"))
            .unwrap()
            .is_none()
    );
    assert!(main.path().join("HEAD").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn syncs_a_local_bare_remote_and_reports_current_head() {
    use gitfacet_engine::sync::{self, SyncOptions};
    use std::process::Command;

    let dir = tempdir().unwrap();
    let remote = dir.path().join("upstream.git");
    let work = dir.path().join("work");
    assert!(Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap()
        .success());
    for args in [
        ["config", "user.email", "tests@example.invalid"],
        ["config", "user.name", "tests"],
    ] {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(work.join("README"), b"first").unwrap();
    assert!(Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["commit", "-m", "first"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["remote", "add", "origin"])
        .arg(format!("file://{}", remote.display()))
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["push", "origin", "main"])
        .status()
        .unwrap()
        .success());

    let main = MainRepository::new(dir.path().join("cache"), "tenant", "org/repo").unwrap();
    let options = SyncOptions {
        allow_local_file_protocol: true,
        ..SyncOptions::default()
    };
    let remote_url = format!("file://{}", remote.display());
    let heads = sync::ls_remote_heads(&remote_url, "main", &options)
        .await
        .unwrap();
    let expected = heads["main"];
    let report = sync::sync_main_with_options(&main, &remote_url, "main", &options)
        .await
        .unwrap();
    assert_eq!(report.head, expected);
    let graphs = main.path().join("objects/info/commit-graphs");
    assert!(graphs.join("commit-graph-chain").is_file());
    assert!(std::fs::read_dir(graphs).unwrap().flatten().any(|entry| {
        let bytes = std::fs::read(entry.path()).unwrap();
        bytes.windows(4).any(|chunk| chunk == b"BDAT")
    }));
    let lock = main.fetch_lock.clone();
    let _held = lock.lock().await;
    assert!(
        sync::try_sync_main_with_options(&main, &remote_url, "main", &options)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn runtime_facets_deletion_rebuilds_deterministically_without_restart() {
    let dir = tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let main = MainRepository::new(&cache_root, "tenant", "org/repo").unwrap();

    let work = dir.path().join("work");
    std::fs::create_dir_all(work.join("visible")).unwrap();
    std::fs::create_dir_all(work.join("hidden")).unwrap();
    std::fs::write(work.join("visible/file.txt"), b"visible-content").unwrap();
    std::fs::write(work.join("hidden/secret.txt"), b"hidden-content").unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.name", "Test"][..],
        &["config", "user.email", "test@example.invalid"][..],
        &["add", "."][..],
        &["commit", "-m", "seed"][..],
    ] {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let head_hex = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let head = Oid::from_hex(head_hex.trim()).unwrap();
    assert!(Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["push", main.path().to_str().unwrap(), "main"])
        .status()
        .unwrap()
        .success());

    let rule = PeriodRule {
        rule_id: Sha256([9; 32]),
        start_main: None,
        include_dirs: vec!["visible/".into()],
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
    let repo_key = TenantContext {
        id: "tenant".into(),
        repo: "org/repo".into(),
        branch: "main".into(),
    }
    .cache_key();
    let key = FacetKey {
        repo: repo_key.clone(),
        filter_hash,
    };

    let engine = FacetEngine::new(EngineConfig {
        cache_root,
        ..EngineConfig::default()
    });
    let policy = engine.policy_store(None, Default::default()).local_only();

    let first = engine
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
    let tip_before = first.facet_tip.expect("initial facet tip");

    let facets_path = engine.facets_repo_path(&repo_key).await.unwrap();
    assert!(facets_path.join("HEAD").exists());
    std::fs::remove_dir_all(&facets_path).unwrap();
    assert!(!facets_path.exists());

    let session = gitacl_core::RepoSession::native(
        TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        Default::default(),
        String::new(),
    );
    // Policy store and freshness must recover without restarting the engine.
    let acl_head = gitacl_core::PolicyStore::head(&policy, &session)
        .await
        .unwrap();
    assert_eq!(acl_head, head.to_hex());

    let decision = engine
        .freshness(FreshnessRequest {
            key: key.clone(),
            branch: "main".into(),
            remote_head: head,
            periods: periods.clone(),
            allow_content_lag: false,
        })
        .await
        .unwrap();
    assert!(
        matches!(decision, FreshnessDecision::UpdateFirst { .. }),
        "expected UpdateFirst after runtime facets.git deletion, got {decision:?}"
    );

    let rebuilt = engine
        .project_facet(ProjectRequest {
            key,
            branch: "main".into(),
            target_head: head,
            periods,
            checkpoint: None,
            mode: ProjectionMode::Incremental,
        })
        .await
        .unwrap();
    assert_eq!(rebuilt.facet_tip, Some(tip_before));
    assert!(facets_path.join("objects/info/alternates").exists());
}
