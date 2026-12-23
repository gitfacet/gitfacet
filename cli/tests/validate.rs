use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn fixture() -> PathBuf {
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock is after epoch")
        .as_nanos();
    let unique = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("gfct-validate-{id}-{unique}"));
    fs::create_dir_all(root.join(".org")).expect("create fixture");
    fs::write(
        root.join(".org/users.yaml"),
        "version: 2\nusers:\n  alice:\n    sub: alice\n",
    )
    .expect("write users");
    fs::write(
        root.join(".permissions"),
        "version: 2\ngrants:\n  alice: admin\n",
    )
    .expect("write permissions");
    root
}

#[test]
fn validates_plain_directory_as_text_and_json() {
    let root = fixture();
    let text = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run validator");
    assert!(
        text.status.success(),
        "{}",
        String::from_utf8_lossy(&text.stderr)
    );
    assert!(String::from_utf8_lossy(&text.stdout).contains("ok:"));
    let json = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap(), "--json"])
        .output()
        .expect("run validator");
    assert!(json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("valid validate json");
    assert_eq!(parsed["valid"], serde_json::json!(true));
    assert_eq!(parsed["mode"], serde_json::json!("strict"));
    assert_eq!(parsed["files_checked"], serde_json::json!(2));
    assert_eq!(parsed["identities"], serde_json::json!(1));
    assert_eq!(parsed["groups"], serde_json::json!(0));
    assert_eq!(parsed["permissions_files"], serde_json::json!(1));
    assert_eq!(parsed["repository_admins"], serde_json::json!(["alice"]));
    assert_eq!(parsed["issues"], serde_json::json!([]));
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn reports_invalid_policy_with_failure_status() {
    let root = fixture();
    fs::write(root.join(".permissions"), "version: 1\n").expect("break permissions");
    let output = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run validator");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("validation failed:"));
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn empty_directory_and_missing_path_fail_cleanly() {
    let root = std::env::temp_dir().join(format!("gfct-empty-{}", std::process::id()));
    fs::create_dir_all(&root).expect("create empty fixture");
    let empty = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap(), "--json"])
        .output()
        .expect("run validator");
    assert!(!empty.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&empty.stdout).expect("empty dir validate json");
    assert_eq!(parsed["valid"], serde_json::json!(false));
    assert_eq!(
        parsed["issues"][0]["path"],
        serde_json::json!(".org/identities.yaml")
    );
    assert_eq!(parsed["issues"][0]["code"], serde_json::json!("format"));
    let missing = root.join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", missing.to_str().unwrap()])
        .output()
        .expect("run validator");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("gfct:"));
    fs::remove_dir_all(root).expect("remove fixture");
}

fn run_git(root: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn read_compat_accepts_legacy_v2_files_and_rejects_v1_with_files() {
    let root = fixture();
    fs::write(
        root.join(".permissions"),
        "version: 2\nfiles:\n  secret.txt:\n    grants:\n      alice: read\ngrants:\n  alice: admin\n",
    )
    .expect("write legacy permissions");
    let strict = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run strict validator");
    assert!(!strict.status.success());
    let compat = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap(), "--read-compat"])
        .output()
        .expect("run compatibility validator");
    assert!(
        compat.status.success(),
        "{}",
        String::from_utf8_lossy(&compat.stderr)
    );

    fs::write(
        root.join(".permissions"),
        "version: 1\nfiles: {}\ngrants:\n  alice: admin\n",
    )
    .expect("write invalid v1+files permissions");
    for extra in [&[][..], &["--read-compat"][..]] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
        cmd.args(["validate", root.to_str().unwrap()]);
        cmd.args(extra);
        let out = cmd.output().expect("run validator");
        assert!(!out.status.success());
    }
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn git_worktree_excludes_gitignored_files_and_flags_untracked_invalid_policy() {
    let root = fixture();
    run_git(&root, &["init", "-b", "main"]);
    fs::write(root.join(".gitignore"), "node_modules/\n").expect("write gitignore");
    fs::create_dir_all(root.join("node_modules")).expect("create node_modules");
    fs::write(root.join("node_modules/.Permissions"), "ignored").expect("write ignored file");
    run_git(
        &root,
        &["add", ".org/users.yaml", ".permissions", ".gitignore"],
    );

    let clean = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run validator on git repo");
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );

    fs::create_dir_all(root.join("dev")).expect("create dev dir");
    fs::write(root.join("dev/.permissions"), "version: 1\n").expect("write untracked invalid");
    let failed = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run validator with untracked invalid policy");
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("dev/.permissions"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn rejects_oversized_and_undefined_user_policies() {
    let root_big = fixture();
    fs::write(root_big.join(".permissions"), "x".repeat(65_537)).expect("write oversized policy");
    let big_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_big.to_str().unwrap()])
        .output()
        .expect("run validator on oversized policy");
    assert!(!big_out.status.success());
    let big_err = String::from_utf8_lossy(&big_out.stderr);
    assert!(big_err.contains("65536"), "{big_err}");
    fs::remove_dir_all(root_big).expect("remove fixture");

    let root_undef = fixture();
    fs::write(
        root_undef.join(".permissions"),
        "version: 2\ngrants:\n  alice: admin\n  ghost: read\n",
    )
    .expect("write policy with undefined user");
    let undef_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_undef.to_str().unwrap()])
        .output()
        .expect("run validator on undefined user");
    assert!(!undef_out.status.success());
    let undef_err = String::from_utf8_lossy(&undef_out.stderr);
    assert!(undef_err.contains("ghost"), "{undef_err}");
    fs::remove_dir_all(root_undef).expect("remove fixture");
}

#[cfg(unix)]
#[test]
fn rejects_symlinks() {
    let root = fixture();
    std::os::unix::fs::symlink(root.join(".permissions"), root.join("link.txt"))
        .expect("create symlink");
    let output = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root.to_str().unwrap()])
        .output()
        .expect("run validator on symlink fixture");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("link.txt") && stderr.contains("symlink"),
        "{stderr}"
    );
    fs::remove_dir_all(root).expect("remove fixture");
}

#[cfg(unix)]
#[test]
fn accepts_only_intra_facet_symlinks_once_the_root_opts_in() {
    let root = fixture();
    let policy = fs::read_to_string(root.join(".permissions")).expect("read policy");
    fs::write(
        root.join(".permissions"),
        format!("{policy}symlinks: intra-facet\n"),
    )
    .expect("opt in");
    fs::write(root.join("target.txt"), "text\n").expect("write target");
    for (file, text) in [
        ("skills/review/SKILL.md", "text\n"),
        ("skills/review/references/a.md", "text\n"),
        ("ruled/f.md", "text\n"),
        ("ruled/sub/.permissions", "version: 2\ninherit: true\n"),
        ("linked/f.md", "text\n"),
    ] {
        fs::create_dir_all(root.join(file).parent().unwrap()).expect("create folder");
        fs::write(root.join(file), text).expect("write file");
    }
    std::os::unix::fs::symlink("f.md", root.join("linked/inner")).expect("link in a folder");
    fs::create_dir(root.join("empty")).expect("create empty folder");
    let link = root.join("link.txt");
    for (target, accepted) in [
        ("target.txt", true),
        ("missing.txt", false),
        ("../outside.txt", false),
        ("/etc/passwd", false),
        (".permissions", false),
        ("skills/review", true),
        ("skills", true),
        ("skills/", false),
        ("ruled", false),
        ("ruled/sub", false),
        ("linked", false),
        ("linked/inner", true),
        ("empty", false),
        (".org", false),
        (".", false),
    ] {
        std::os::unix::fs::symlink(target, &link).expect("create symlink");
        let output = Command::new(env!("CARGO_BIN_EXE_gfct"))
            .args(["validate", root.to_str().unwrap()])
            .output()
            .expect("run validator on symlink fixture");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), accepted, "{target}: {stderr}");
        assert_eq!(stderr.contains("link.txt"), !accepted, "{target}: {stderr}");
        fs::remove_file(&link).expect("remove symlink");
    }
    fs::remove_dir_all(root).expect("remove fixture");
}

#[test]
fn rejects_non_utf8_empty_group_admin_undefined_member_and_git_submodule() {
    // Non-UTF-8 policy file.
    let root_utf8 = fixture();
    fs::write(root_utf8.join(".permissions"), [0xff, 0xfe, 0x00, 0x20]).expect("write bad bytes");
    let utf8_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_utf8.to_str().unwrap()])
        .output()
        .expect("run validator on non-utf8 policy");
    assert!(!utf8_out.status.success());
    let utf8_err = String::from_utf8_lossy(&utf8_out.stderr);
    assert!(
        utf8_err.contains(".permissions") && utf8_err.contains("UTF-8"),
        "{utf8_err}"
    );
    fs::remove_dir_all(root_utf8).expect("remove fixture");

    // Closed folder with empty admin group.
    let root_closed = fixture();
    fs::create_dir_all(root_closed.join(".org/groups")).expect("create groups");
    fs::create_dir_all(root_closed.join("secret")).expect("create secret");
    fs::write(
        root_closed.join(".org/groups/empty.yaml"),
        "version: 1\nmembers: []\n",
    )
    .expect("write empty group");
    fs::write(
        root_closed.join("secret/.permissions"),
        "version: 2\ninherit: false\ngrants:\n  \"@empty\": admin\n",
    )
    .expect("write closed folder policy");
    let closed_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_closed.to_str().unwrap()])
        .output()
        .expect("run validator on closed folder with empty group");
    assert!(!closed_out.status.success());
    let closed_err = String::from_utf8_lossy(&closed_out.stderr);
    assert!(
        closed_err.contains("secret/.permissions") && closed_err.contains("at least one admin"),
        "{closed_err}"
    );
    fs::remove_dir_all(root_closed).expect("remove fixture");

    // Group referencing undefined user.
    let root_group = fixture();
    fs::create_dir_all(root_group.join(".org/groups")).expect("create groups");
    fs::write(
        root_group.join(".org/groups/dev.yaml"),
        "version: 1\nmembers:\n  - ghost\n",
    )
    .expect("write dev group");
    let group_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_group.to_str().unwrap()])
        .output()
        .expect("run validator on undefined group member");
    assert!(!group_out.status.success());
    let group_err = String::from_utf8_lossy(&group_out.stderr);
    assert!(
        group_err.contains(".org/groups/dev.yaml") && group_err.contains("\"ghost\" missing from"),
        "{group_err}"
    );
    fs::remove_dir_all(root_group).expect("remove fixture");

    // Git index gitlink (uninitialized submodule without directory on disk).
    let root_git = fixture();
    run_git(&root_git, &["init", "-b", "main"]);
    run_git(&root_git, &["config", "user.name", "tests"]);
    run_git(
        &root_git,
        &["config", "user.email", "tests@example.invalid"],
    );
    run_git(&root_git, &["add", ".org/users.yaml", ".permissions"]);
    run_git(&root_git, &["commit", "-m", "base"]);
    let head_oid = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&root_git)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("rev-parse head")
            .stdout,
    )
    .expect("utf8 oid")
    .trim()
    .to_string();
    let cacheinfo = format!("160000,{head_oid},vendor/sub");
    run_git(
        &root_git,
        &["update-index", "--add", "--cacheinfo", &cacheinfo],
    );
    let sub_out = Command::new(env!("CARGO_BIN_EXE_gfct"))
        .args(["validate", root_git.to_str().unwrap()])
        .output()
        .expect("run validator on submodule index entry");
    assert!(!sub_out.status.success());
    let sub_err = String::from_utf8_lossy(&sub_out.stderr);
    assert!(
        sub_err.contains("vendor/sub") && sub_err.contains("submodule"),
        "{sub_err}"
    );
    fs::remove_dir_all(root_git).expect("remove fixture");
}
