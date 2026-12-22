use gitacl_core::acl_store::{AclStore, RulesError};
use gitacl_core::{
    FacetPeriods, Oid, PeriodRule, PolicyStore, RepoSession, Sha256, TenantContext, UpstreamAccess,
};
use gitfacet_engine::policy_store::NativePolicyStore;
use std::io::Write;
use std::process::Command;
use std::sync::Arc;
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

fn run_git_bytes(work: &std::path::Path, args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(work)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {:?}: {:?}", args, output);
    output.stdout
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
        upstream_base: "file:///unused".into(),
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
async fn merge_base_without_common_ancestor_is_a_hidden_branch() {
    let dir = tempdir().unwrap();
    let main = commit_fixture(dir.path());
    let remote = dir.path().join("tenant/org/repo/main.git");
    let tree = String::from_utf8(
        Command::new("git")
            .args([
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                &format!("{main}^{{tree}}"),
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let orphan = Command::new("git")
        .env("GIT_AUTHOR_NAME", "tests")
        .env("GIT_AUTHOR_EMAIL", "tests@example.invalid")
        .env("GIT_COMMITTER_NAME", "tests")
        .env("GIT_COMMITTER_EMAIL", "tests@example.invalid")
        .args([
            "--git-dir",
            remote.to_str().unwrap(),
            "commit-tree",
            tree.trim(),
            "-m",
            "orphan",
        ])
        .output()
        .unwrap();
    assert!(orphan.status.success());
    let orphan = String::from_utf8(orphan.stdout).unwrap().trim().to_owned();
    run_git(&remote, &["update-ref", "refs/heads/orphan", &orphan]);
    let store = NativePolicyStore::new(dir.path()).local_only();
    assert!(!store
        .has_common_ancestor(&session(), &main, &orphan)
        .await
        .unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn visible_source_probe_uses_rule_active_at_branch_head() {
    let dir = tempdir().unwrap();
    let base = commit_fixture(dir.path());
    let work = dir.path().join("work");
    let remote = dir.path().join("tenant/org/repo/main.git");

    run_git(&work, &["checkout", "-b", "feature"]);
    std::fs::create_dir_all(work.join("public")).unwrap();
    std::fs::write(work.join("public/feature.txt"), b"feature").unwrap();
    run_git(&work, &["add", "public/feature.txt"]);
    run_git(&work, &["commit", "-m", "feature"]);
    let feature = git_head(&work);
    run_git(&work, &["push", remote.to_str().unwrap(), "feature"]);

    run_git(&work, &["checkout", "main"]);
    std::fs::create_dir_all(work.join("later")).unwrap();
    std::fs::write(work.join("later/main.txt"), b"main").unwrap();
    run_git(&work, &["add", "later/main.txt"]);
    run_git(&work, &["commit", "-m", "later"]);
    let later = git_head(&work);
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);

    let periods = FacetPeriods {
        rules: vec![
            PeriodRule {
                rule_id: Sha256::from_hex(&"11".repeat(32)).unwrap(),
                start_main: None,
                include_dirs: vec!["public".into()],
                include_files: Vec::new(),
                exclude_paths: Vec::new(),
                history_no_splice: false,
            },
            PeriodRule {
                rule_id: Sha256::from_hex(&"22".repeat(32)).unwrap(),
                start_main: Some(Oid::from_hex(&later).unwrap()),
                include_dirs: vec!["later".into()],
                include_files: Vec::new(),
                exclude_paths: Vec::new(),
                history_no_splice: false,
            },
        ],
        canonical_blob: Vec::new(),
        canonical_blob_oid: Oid::from_hex(&base).unwrap(),
        filter_hash: Sha256::from_hex(&"33".repeat(32)).unwrap(),
    };
    let store = NativePolicyStore::new(dir.path()).local_only();
    assert!(store
        .has_visible_source_path(&session(), &feature, &periods)
        .await
        .unwrap());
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
    remote_session.upstream_base = format!("file://{}", dir.path().display());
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
async fn exact_renames_ignore_copy_of_an_old_blob_when_the_source_is_modified() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-b", "main"]);
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::write(work.join("A"), b"old content").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "initial"]);
    std::fs::write(work.join("A"), b"new content").unwrap();
    std::fs::write(work.join("B"), b"old content").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "modify and copy"]);
    let head = git_head(&work);
    let remote = dir.path().join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap();
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);

    let renames = NativePolicyStore::new(dir.path())
        .local_only()
        .exact_renames_at(&session(), &head, 10)
        .await
        .unwrap();
    assert!(!renames.iter().any(|commit| {
        commit
            .renames
            .iter()
            .any(|(from, to)| from == "A" && to == "B")
    }));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn non_utf8_history_paths_do_not_fail_rename_scans_or_views() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-b", "main"]);
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::write(work.join(".permissions"), b"version: 2\ngrants:\n").unwrap();
    std::fs::create_dir_all(work.join(".org")).unwrap();
    std::fs::write(
        work.join(".org/identities.yaml"),
        b"version: 3\nidentities:\n  alice:\n    sub: alice\n",
    )
    .unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "non utf8 path"]);

    // macOS filesystems reject ill-formed UTF-8 names, so insert the historical
    // path directly into the Git index. This keeps the fixture portable while
    // exercising the same object-level path that a Linux checkout can contain.
    let old_blob = run_git_bytes(&work, &["hash-object", "-w", "--stdin"], b"old");
    let old_blob = String::from_utf8(old_blob).unwrap();
    let mut index_info = format!("100644 {}\t", old_blob.trim()).into_bytes();
    index_info.extend_from_slice(b"history-\xff.txt\0");
    run_git_bytes(
        &work,
        &["update-index", "--add", "-z", "--index-info"],
        &index_info,
    );
    run_git(&work, &["commit", "-m", "non utf8 history path"]);
    let tree = run_git_bytes(&work, &["ls-tree", "-r", "-z", "HEAD"], &[]);
    assert!(tree
        .windows(b"history-\xff.txt".len())
        .any(|path| path == b"history-\xff.txt"));
    std::fs::write(work.join("ordinary.txt"), b"new").unwrap();
    // Keep the historical non-UTF-8 entry in HEAD. `git add .` would stage its
    // deletion because the fixture is represented directly in the index.
    run_git(&work, &["add", "ordinary.txt"]);
    run_git(&work, &["commit", "-m", "follow up"]);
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
    assert!(store.dag_renames_at(&session(), &head, 10).await.is_ok());
    assert!(AclStore::new(store)
        .view_at(&session(), &head, "alice")
        .await
        .is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn dag_renames_keeps_merge_edges_separate_for_main_side_filtering() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-b", "main"]);
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::write(work.join("old.txt"), b"same content").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "root"]);
    run_git(&work, &["checkout", "-b", "feat"]);
    std::fs::write(work.join("side.txt"), b"side").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "side"]);
    run_git(&work, &["checkout", "main"]);
    run_git(&work, &["mv", "old.txt", "new.txt"]);
    run_git(&work, &["commit", "-am", "main rename"]);
    run_git(&work, &["merge", "--no-ff", "-m", "merge", "feat"]);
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
    let merge = store
        .dag_renames_at(&session(), &head, 20)
        .await
        .unwrap()
        .into_iter()
        .find(|entry| entry.parents.len() == 2)
        .expect("merge observation");
    assert!(!merge.edge_renames[0]
        .iter()
        .any(|(from, to)| from == "old.txt" && to == "new.txt"));
    assert!(merge.edge_renames[1]
        .iter()
        .any(|(from, to)| from == "old.txt" && to == "new.txt"));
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

fn push_policy_commits(root: &std::path::Path, commits: Vec<Vec<(&str, &[u8])>>) -> String {
    let work = root.join("work");
    assert!(Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap()
        .success());
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    for (idx, files) in commits.into_iter().enumerate() {
        for (rel, content) in files {
            let full = work.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(full, content).unwrap();
        }
        run_git(&work, &["add", "."]);
        run_git(&work, &["commit", "-m", &format!("commit {idx}")]);
    }
    let remote = root.join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    assert!(Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap()
        .success());
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
    git_head(&work)
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_store_accepts_64kib_and_rejects_oversized_or_non_utf8_head() {
    let identities = b"version: 3\nidentities:\n  alice:\n    sub: alice\n";
    let base_perm = "version: 2\ngrants:\n  alice: admin\n";

    // Exact 65,536-byte limit succeeds at HEAD.
    let mut exact = base_perm.to_string();
    let pad = acl::MAX_RIGHTS_FILE_BYTES as usize - exact.len() - 2;
    exact.push('#');
    exact.extend(std::iter::repeat_n('x', pad));
    exact.push('\n');
    assert_eq!(exact.len(), acl::MAX_RIGHTS_FILE_BYTES as usize);

    let dir_ok = tempdir().unwrap();
    let head_ok = push_policy_commits(
        dir_ok.path(),
        vec![vec![
            (".org/identities.yaml", identities.as_slice()),
            (".permissions", exact.as_bytes()),
        ]],
    );
    let acl_ok = AclStore::new(NativePolicyStore::new(dir_ok.path()).local_only());
    assert!(acl_ok.rules_at(&session(), &head_ok).await.is_ok());

    // 65,537 bytes fails at HEAD with RulesError::Invalid mentioning path and limit.
    let mut over = exact;
    over.push('x');
    assert_eq!(over.len(), acl::MAX_RIGHTS_FILE_BYTES as usize + 1);
    let dir_over = tempdir().unwrap();
    let head_over = push_policy_commits(
        dir_over.path(),
        vec![vec![
            (".org/identities.yaml", identities.as_slice()),
            (".permissions", over.as_bytes()),
        ]],
    );
    let acl_over = AclStore::new(NativePolicyStore::new(dir_over.path()).local_only());
    match acl_over.rules_at(&session(), &head_over).await {
        Err(RulesError::Invalid { reason, .. }) => {
            assert!(reason.contains(".permissions"), "{reason}");
            assert!(reason.contains("65536"), "{reason}");
        }
        other => panic!("expected RulesError::Invalid for 65537 bytes, got {other:?}"),
    }
    assert!(matches!(
        acl_over.rights_files_at(&session(), &head_over).await,
        Err(RulesError::Invalid { .. })
    ));

    // Non-UTF-8 .permissions fails at HEAD with RulesError::Invalid mentioning path and UTF-8.
    let dir_utf8 = tempdir().unwrap();
    let head_utf8 = push_policy_commits(
        dir_utf8.path(),
        vec![vec![
            (".org/identities.yaml", identities.as_slice()),
            (".permissions", b"\xff\xfe\x00\x20"),
        ]],
    );
    let acl_utf8 = AclStore::new(NativePolicyStore::new(dir_utf8.path()).local_only());
    match acl_utf8.rules_at(&session(), &head_utf8).await {
        Err(RulesError::Invalid { reason, .. }) => {
            assert!(reason.contains(".permissions"), "{reason}");
            assert!(reason.contains("UTF-8"), "{reason}");
        }
        other => panic!("expected RulesError::Invalid for non-UTF-8, got {other:?}"),
    }
    assert!(matches!(
        acl_utf8.rights_files_at(&session(), &head_utf8).await,
        Err(RulesError::Invalid { .. })
    ));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn policy_store_rejects_symlink_policy_file_at_head() {
    let dir = tempdir().unwrap();
    let work = dir.path().join("work");
    assert!(Command::new("git")
        .args(["init", "-b", "main"])
        .arg(&work)
        .status()
        .unwrap()
        .success());
    run_git(&work, &["config", "user.name", "tests"]);
    run_git(&work, &["config", "user.email", "tests@example.invalid"]);
    std::fs::create_dir_all(work.join(".org")).unwrap();
    std::fs::write(
        work.join(".org/identities.yaml"),
        b"version: 3\nidentities:\n  alice:\n    sub: alice\n",
    )
    .unwrap();
    std::fs::write(
        work.join("fake.yaml"),
        b"version: 2\ngrants:\n  alice: admin\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("fake.yaml", work.join(".permissions")).unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-m", "symlink policy"]);
    let remote = dir.path().join("tenant/org/repo/main.git");
    std::fs::create_dir_all(remote.parent().unwrap()).unwrap();
    assert!(Command::new("git")
        .args(["init", "--bare"])
        .arg(&remote)
        .status()
        .unwrap()
        .success());
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
    let head = git_head(&work);

    let store = AclStore::new(NativePolicyStore::new(dir.path()).local_only());
    match store.rules_at(&session(), &head).await {
        Err(RulesError::Invalid { reason, .. }) => {
            assert!(reason.contains(".permissions"), "{reason}");
            assert!(reason.contains("symlink"), "{reason}");
        }
        other => panic!("expected RulesError::Invalid for symlinked policy, got {other:?}"),
    }
    assert!(matches!(
        store.rights_files_at(&session(), &head).await,
        Err(RulesError::Invalid { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_store_treats_historical_oversized_and_non_utf8_states_under_rule_d12() {
    let identities = b"version: 3\nidentities:\n  alice:\n    sub: alice\n";
    let oversized = "x".repeat(acl::MAX_RIGHTS_FILE_BYTES as usize + 1);
    let valid_perm = b"version: 2\ngrants:\n  alice: admin\n";

    let dir = tempdir().unwrap();
    let head = push_policy_commits(
        dir.path(),
        vec![
            vec![
                (".org/identities.yaml", identities.as_slice()),
                (".permissions", oversized.as_bytes()),
            ],
            vec![(".permissions", b"\xff\xfe\x00\x20")],
            vec![(".permissions", valid_perm.as_slice())],
        ],
    );
    let acl_store = AclStore::new(NativePolicyStore::new(dir.path()).local_only());
    let view = acl_store
        .view_native_at(&session(), &head, "alice")
        .await
        .expect("historical invalid policy commits must be treated as absent under rule D12");
    assert!(view.is_some());
}

#[tokio::test]
async fn cached_linear_policy_and_moves_match_fresh_reads_across_grant_and_revoke() {
    let dir = tempdir().unwrap();
    let root = push_policy_commits(
        dir.path(),
        vec![vec![
            (
                ".org/identities.yaml",
                b"version: 3\nidentities:\n  alice:\n    sub: alice\n",
            ),
            (".permissions", b"version: 2\ngrants:\n  alice: read\n"),
            ("closed/.permissions", b"version: 2\ninherit: false\n"),
            ("visible", b"moved"),
        ]],
    );
    let work = dir.path().join("work");
    let remote = dir.path().join("tenant/org/repo/main.git");
    let store = NativePolicyStore::new(dir.path()).local_only();
    let views = AclStore::new(store.clone());
    let s = session();
    let mut old = views
        .view_native_at(&s, &root, "alice")
        .await
        .unwrap()
        .unwrap();
    for step in ["content", "grant", "revoke", "move", "after move"] {
        match step {
            "grant" => std::fs::write(
                work.join("closed/.permissions"),
                "version: 2\ninherit: false\ngrants:\n  alice: read\n",
            )
            .unwrap(),
            "revoke" => std::fs::write(
                work.join("closed/.permissions"),
                "version: 2\ninherit: false\n",
            )
            .unwrap(),
            "move" => run_git(&work, &["mv", "visible", "closed/hidden"]),
            _ => std::fs::write(work.join("other"), step).unwrap(),
        }
        run_git(&work, &["add", "."]);
        run_git(&work, &["commit", "-m", step]);
        run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
        let head = git_head(&work);
        let fresh = NativePolicyStore::new(dir.path()).local_only();
        let log = store.rights_log(&s, &head, 5001).await.unwrap();
        assert_eq!(log, fresh.rights_log(&s, &head, 5001).await.unwrap());
        let next = views
            .view_native_at(&s, &head, "alice")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            next,
            AclStore::new(fresh)
                .view_native_at(&s, &head, "alice")
                .await
                .unwrap()
                .unwrap()
        );
        if step == "grant" {
            assert_eq!(next.periods.len(), 2);
            assert_eq!(old.periods, next.periods[..1]);
        }
        if step == "after move" {
            assert!(!next.periods[0].matches_path("visible"));
        }
        old = next;
    }
}

#[tokio::test]
async fn diff_trees_respects_git_directory_sort_order_for_sibling_prefix() {
    let dir = tempdir().unwrap();
    let _root = push_policy_commits(
        dir.path(),
        vec![vec![
            (
                ".org/identities.yaml",
                b"version: 3\nidentities:\n  alice:\n    sub: alice\n",
            ),
            (".permissions", b"version: 2\ngrants:\n  alice: admin\n"),
            // In Git tree order, blob "foo.txt" sorts before directory "foo/".
            ("foo/stay.txt", b"unchanged subtree content\n"),
            ("foo.txt", b"moved into foo directory\n"),
        ]],
    );
    let work = dir.path().join("work");
    let remote = dir.path().join("tenant/org/repo/main.git");

    // Move foo.txt into foo/moved.txt while leaving foo/stay.txt untouched.
    run_git(&work, &["mv", "foo.txt", "foo/moved.txt"]);
    run_git(&work, &["commit", "-m", "move sibling into dir"]);
    run_git(&work, &["push", remote.to_str().unwrap(), "main"]);
    let head = git_head(&work);

    let store = NativePolicyStore::new(dir.path()).local_only();
    let s = session();
    let moves = store.dag_renames_at(&s, &head, 100).await.unwrap();
    let head_renames: Vec<&(String, String)> = moves
        .iter()
        .find(|obs| obs.commit == head)
        .map(|obs| obs.renames.iter().collect())
        .unwrap_or_default();
    assert_eq!(
        head_renames,
        vec![&("foo.txt".to_string(), "foo/moved.txt".to_string())]
    );
}
