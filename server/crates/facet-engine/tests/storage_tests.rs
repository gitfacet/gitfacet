use gitfacet_engine::{layout::MainRepository, periods_codec, Oid, PeriodRule};
use tempfile::tempdir;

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
    mapping::validate(main.path(), next).unwrap();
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
    let heads = sync::ls_remote_heads(&remote_url, &options).await.unwrap();
    let expected = heads["main"];
    let report = sync::sync_main_with_options(&main, &remote_url, "main", &options)
        .await
        .unwrap();
    assert_eq!(report.head, expected);
    let lock = main.fetch_lock.clone();
    let _held = lock.lock().await;
    assert!(
        sync::try_sync_main_with_options(&main, &remote_url, "main", &options)
            .await
            .unwrap()
            .is_none()
    );
}
