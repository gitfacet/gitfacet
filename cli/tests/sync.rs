use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT: AtomicU64 = AtomicU64::new(0);
fn temp_repo(tag: &str) -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "gfct-sync-{tag}-{id}-{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&p).unwrap();
    run(&p, &["init", "-b", "main"]);
    run(&p, &["config", "user.name", "Test"]);
    run(&p, &["config", "user.email", "test@example.test"]);
    fs::write(p.join("file.txt"), "base\n").unwrap();
    run(&p, &["add", "."]);
    run(&p, &["commit", "-m", "base"]);
    p
}
fn run(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
fn invoke(root: &Path, config: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_gfct"))
        .current_dir(root)
        .args(["sync", "--json"])
        .env("GF_CONFIG_DIR", config)
        .output()
        .unwrap()
}

#[test]
fn dirty_tree_refuses_before_fetch_and_has_stable_json() {
    let root = temp_repo("dirty");
    let config = root.join("config");
    fs::create_dir_all(&config).unwrap();
    fs::write(root.join("untracked.txt"), "keep\n").unwrap();
    let out = invoke(&root, &config);
    assert_eq!(
        out.status.code(),
        Some(3),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["status"], "dirty");
    assert_eq!(json["exit"], 3);
    assert_eq!(json["action"], "save_work");
    assert!(root.join("untracked.txt").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn no_profile_fails_closed_without_replacing_branch() {
    let root = temp_repo("profile");
    let bare = root.with_extension("bare");
    fs::create_dir_all(&bare).unwrap();
    run(&bare, &["init", "--bare"]);
    // Push to a local bare repo to populate refs, then point origin at an HTTPS URL with no stored profile.
    // Binding::load rejects the missing profile before any network I/O occurs.
    run(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run(&root, &["push", "-u", "origin", "main"]);
    run(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    run(
        &root,
        &[
            "remote",
            "set-url",
            "origin",
            "https://gitfacet.example/org/repo.git",
        ],
    );
    let config = root.join("config");
    fs::create_dir_all(&config).unwrap();
    let before = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let out = invoke(&root, &config);
    assert_eq!(
        out.status.code(),
        Some(6),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["status"], "access_unavailable");
    assert_eq!(json["exit"], 6);
    assert_eq!(json["action"], "check_access");
    let after = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(before, after);
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(bare).unwrap();
}

#[test]
fn missing_origin_head_returns_unsupported() {
    let root = temp_repo("no-origin-head");
    let bare = root.with_extension("bare");
    fs::create_dir_all(&bare).unwrap();
    run(&bare, &["init", "--bare"]);
    run(&root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run(&root, &["push", "-u", "origin", "main"]);
    let config = root.join("config");
    fs::create_dir_all(&config).unwrap();
    let out = invoke(&root, &config);
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["status"], "unsupported");
    assert_eq!(json["exit"], 2);
    assert_eq!(json["action"], "check_setup");
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(bare).unwrap();
}
