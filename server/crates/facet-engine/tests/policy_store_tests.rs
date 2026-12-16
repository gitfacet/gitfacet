use gitacl_core::acl_store::AclStore;
use gitacl_core::{PolicyStore, RepoSession, TenantContext, UpstreamAccess};
use gitfacet_engine::policy_store::NativePolicyStore;
use std::process::Command;
use std::sync::{atomic::AtomicU8, Arc};
use tempfile::tempdir;

fn run_git(work: &std::path::Path, args: &[&str]) {
    assert!(Command::new("git")
        .arg("-C")
        .arg(work)
        .args(args)
        .status()
        .unwrap()
        .success());
}

fn git_head(work: &std::path::Path) -> String {
    String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(work)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned()
}

fn session() -> RepoSession {
    RepoSession {
        tenant: TenantContext {
            id: "tenant".into(),
            repo: "org/repo".into(),
            branch: "main".into(),
        },
        upstream: UpstreamAccess::default(),
        josh: gitacl_core::JoshLease::new(
            "file:///unused".into(),
            Arc::new(AtomicU8::new(gitacl_core::JOSH_HARDENED)),
        ),
    }
}

fn commit_fixture(root: &std::path::Path) -> String {
    let work = root.join("work");
    Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap();
    for args in [
        ["config", "user.name", "tests"],
        ["config", "user.email", "tests@example.invalid"],
    ] {
        Command::new("git")
            .arg("-C")
            .arg(&work)
            .args(args)
            .status()
            .unwrap();
    }
    std::fs::create_dir_all(work.join("a/b/c")).unwrap();
    std::fs::create_dir_all(work.join(".org")).unwrap();
    std::fs::write(work.join(".permissions"), b"root").unwrap();
    std::fs::write(work.join("a/b/c/.permissions"), b"nested").unwrap();
    std::fs::write(
        work.join(".org/identities.yaml"),
        b"version: 2\nusers:\n  alice:\n    email: alice@example.invalid\n",
    )
    .unwrap();
    std::fs::write(work.join("binary"), [0, 159, 146, 150]).unwrap();
    std::fs::write(work.join("README"), b"readme").unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["add", "."])
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["commit", "-m", "fixture"])
        .status()
        .unwrap();
    let remote = root.join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&work)
        .args(["push", remote.to_str().unwrap(), "main"])
        .status()
        .unwrap();
    String::from_utf8(
        Command::new("git")
            .args([
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/heads/main",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .into()
}

#[test]
fn policy_store_keeps_repository_root() {
    let dir = tempdir().unwrap();
    let store = NativePolicyStore::new(dir.path());
    assert_eq!(store.root, dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn local_policy_store_reads_rules_and_history_deterministically() {
    let dir = tempdir().unwrap();
    let head = commit_fixture(dir.path());
    let store = NativePolicyStore::new(dir.path()).local_only();
    let session = session();
    assert_eq!(store.branches(&session).await.unwrap().heads["main"], head);
    assert_eq!(store.head(&session).await.unwrap(), head);
    assert_eq!(store.head_only(&session).await.unwrap(), head);
    assert_eq!(store.head_locked(&session).await.unwrap(), head);
    assert_eq!(
        store.branches_only(&session).await.unwrap().heads["main"],
        head
    );
    assert_eq!(
        store.branches_locked(&session).await.unwrap().heads["main"],
        head
    );
    assert_eq!(
        store.sync_head(&session, &head, "test").await.unwrap(),
        head
    );
    assert_eq!(
        store.try_sync_head(&session, &head, "test").await.unwrap(),
        Some(head.clone())
    );
    let (digest, files) = store.rules_files(&session, &head).await.unwrap();
    assert!(!digest.is_empty());
    assert!(files.iter().any(|(path, _)| path == ".permissions"));
    assert!(files.iter().any(|(path, _)| path == "a/b/c/.permissions"));
    assert!(files.iter().any(|(path, _)| path == ".org/identities.yaml"));
    assert!(!files.iter().any(|(path, _)| path == "binary"));
    assert!(!store
        .rights_log(&session, &head, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(!store
        .first_parent_history(&session, &head, 10)
        .await
        .unwrap()
        .is_empty());
    assert!(store
        .all_paths_at(&session, &head)
        .await
        .unwrap()
        .contains(&"binary".into()));
    assert!(!store
        .permissions_changed(&session, &head, &head)
        .await
        .unwrap());
    assert!(Arc::ptr_eq(
        &store.push_lock(&session),
        &store.push_lock(&session)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn native_policy_store_syncs_file_remote_and_reads_locked_policy_history() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap();
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::create_dir_all(work.join(".org")).unwrap();
    std::fs::write(
        work.join(".permissions"),
        b"version: 2\ngrants:\n  \"@all\": read\n",
    )
    .unwrap();
    std::fs::write(
        work.join(".org/identities.yaml"),
        b"version: 3\nidentities:\n",
    )
    .unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "policy"]);
    let remote = dir.path().join("org/repo.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    run_git(
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&work, &["push", "origin", "main"]);
    let store = NativePolicyStore::new(dir.path().join("cache"))
        .with_upstream_base(format!("file://{}", dir.path().display()))
        .with_sync_options(gitfacet_engine::sync::SyncOptions {
            allow_local_file_protocol: true,
            ..Default::default()
        });
    let mut remote_session = session();
    remote_session.josh = gitacl_core::JoshLease::new(
        format!("file://{}", dir.path().display()),
        Arc::new(AtomicU8::new(gitacl_core::JOSH_HARDENED)),
    );
    let head = git_head(&work);
    assert_eq!(store.head_locked(&remote_session).await.unwrap(), head);
    assert_eq!(
        store.branches_locked(&remote_session).await.unwrap().heads["main"],
        head
    );
    let (_, files) = store.rules_files(&remote_session, &head).await.unwrap();
    assert!(files.iter().any(|(path, _)| path == ".permissions"));
    let rules = AclStore::new(store.clone())
        .rules_at(&remote_session, &head)
        .await;
    assert!(rules.is_ok(), "rules_at failed: {rules:?}");
    let log = store.rights_log(&remote_session, &head, 10).await.unwrap();
    assert!(!log.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn exact_renames_at_reports_exact_content_renames() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap();
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::write(work.join("old.txt"), b"same content").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "old"]);
    std::fs::rename(work.join("old.txt"), work.join("new.txt")).unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "rename"]);
    let head = git_head(&work);
    let remote = dir.path().join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
    let store = NativePolicyStore::new(dir.path()).local_only();
    let renames = store.exact_renames_at(&session(), &head, 10).await.unwrap();
    assert!(renames.iter().any(|commit| {
        commit
            .renames
            .iter()
            .any(|(from, to)| from == "old.txt" && to == "new.txt")
    }));
}

#[tokio::test(flavor = "multi_thread")]
async fn permissions_changed_only_tracks_policy_paths() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap();
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::write(work.join("foo.permissions"), b"a").unwrap();
    std::fs::write(work.join(".permissions"), b"a").unwrap();
    std::fs::write(work.join("sub/.permissions"), b"a").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "before"]);
    let before = git_head(&work);
    std::fs::write(work.join("foo.permissions"), b"b").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "foo"]);
    let foo = git_head(&work);
    std::fs::write(work.join(".permissions"), b"b").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "root permissions"]);
    let root_permissions = git_head(&work);
    std::fs::write(work.join("sub/.permissions"), b"b").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "nested permissions"]);
    let nested_permissions = git_head(&work);
    let remote = dir.path().join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
    let store = NativePolicyStore::new(dir.path()).local_only();
    assert!(!store
        .permissions_changed(&session(), &before, &foo)
        .await
        .unwrap());
    assert!(store
        .permissions_changed(&session(), &foo, &root_permissions)
        .await
        .unwrap());
    assert!(store
        .permissions_changed(&session(), &root_permissions, &nested_permissions)
        .await
        .unwrap());
}
