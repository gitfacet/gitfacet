//! Exercise the recovery commands against actual repositories and Git hooks.
#[path = "sync/fixture.rs"]
mod fixture;

use fixture::{commit, git, Fixture};
use serde_json::{json, Value};
use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::Ordering::SeqCst;

const GFCT: &str = env!("CARGO_BIN_EXE_gfct");
const BLOCK: &str = "gitfacet: remote history was rewritten (permissions changed).\nRebase stopped before touching your files.\nRun: gfct sync\n";
const TRACK: &str = "refs/remotes/origin/main";

fn command(f: &Fixture, exe: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(&f.client)
        .envs(
            f.command()
                .get_envs()
                .filter_map(|(k, v)| v.map(|v| (k, v))),
        )
        .env_remove("GITFACET_ALLOW_RAW_REBASE")
        .env_remove("GIT_REFLOG_ACTION");
    cmd
}

fn run(cmd: &mut Command, code: i32) -> Output {
    let output = cmd.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{cmd:?}: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn cli(f: &Fixture, args: &[&str]) -> String {
    String::from_utf8(run(command(f, GFCT).args(args), 0).stdout).unwrap()
}

fn json(f: &Fixture, args: &[&str]) -> Value {
    let o = run(command(f, GFCT).args(args).arg("--json"), 0);
    assert!(
        o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let text = String::from_utf8(o.stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    for forbidden in [
        f.root.to_str().unwrap(),
        "user@test",
        "initial",
        "rotated",
        "id_token",
        "refresh_token",
        "client_secret",
        "sensitive diagnostic",
        "PRIVATE_MARKER",
        "http://",
    ] {
        assert!(!text.contains(forbidden), "{text}");
    }
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["version"], 1);
    value
}

fn guard(f: &Fixture, args: &[&str], block: bool) {
    let output = run(
        command(f, GFCT)
            .args(["internal", "pre-rebase-guard"])
            .args(args),
        i32::from(block),
    );
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, if block { BLOCK.as_bytes() } else { b"" });
}

fn fetch(f: &Fixture) {
    git(
        &f.client,
        &[
            "fetch",
            "../upstream.git",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
}

#[test]
fn unrelated_roots_require_opt_in_and_resolve_explicit_sources() {
    let f = Fixture::new();
    assert!(!cli(&f, &["--help"]).contains("internal"));
    let new = f.rewrite();
    fetch(&f);
    git(&f.client, &["branch", "other", &new]);
    guard(&f, &[&new], true);
    guard(&f, &[&new, ""], true);
    guard(&f, &[&new, "other"], false);
    guard(&f, &[&new, "does-not-exist"], false);
    guard(&f, &["unknown"], false);
    guard(&f, &[], false);
    git(&f.client, &["switch", "--detach", &new]);
    guard(&f, &[&new, "main"], true);
    guard(&f, &[&new, "refs/heads/main"], true);
    guard(&f, &[&new], false);
    let mut cmd = command(&f, GFCT);
    cmd.args(["internal", "pre-rebase-guard", &new, "main"]);
    assert!(run(cmd.env("GITFACET_ALLOW_RAW_REBASE", "1"), 0)
        .stderr
        .is_empty());
    assert!(run(
        cmd.env_remove("GITFACET_ALLOW_RAW_REBASE")
            .current_dir(&f.root),
        0
    )
    .stderr
    .is_empty());
    git(
        &f.client,
        &["remote", "set-url", "origin", "../upstream.git"],
    );
    guard(&f, &[&new, "main"], false);
    git(&f.client, &["config", "gitfacet.guard", "true"]);
    guard(&f, &[&new, "main"], true);
    git(&f.client, &["switch", "--orphan", "unborn"]);
    guard(&f, &[&new], false);
}

#[test]
fn older_local_base_is_not_a_rewrite_of_a_still_current_sync_anchor() {
    let f = Fixture::new();
    commit(&f.seed, "advance", "upstream edit");
    f.publish();
    f.run(false, 0, "fast_forwarded");
    f.local();
    guard(&f, &["HEAD~2"], false);

    // After a subsequent normal fast-forward on origin/main, the earlier sync
    // anchor is still on the tracking line and must not block a local rebase
    // or mark status as rewrite_suspected.
    commit(&f.seed, "advance2", "second upstream edit");
    f.publish();
    fetch(&f);
    guard(&f, &["HEAD~2"], false);
    assert_eq!(branch(&json(&f, &["status"]), "main")["state"], "diverged");

    // An anchor belonging to another branch that was merged locally must not
    // trigger a false rewrite on main.
    git(&f.seed, &["switch", "-c", "other", &f.old]);
    commit(&f.seed, "other-file", "other branch");
    let other_oid = git(&f.seed, &["rev-parse", "HEAD"]);
    git(
        &f.seed,
        &["push", "../upstream.git", "other:refs/heads/other"],
    );
    git(
        &f.client,
        &[
            "fetch",
            "../upstream.git",
            "+refs/heads/other:refs/remotes/origin/other",
        ],
    );
    git(
        &f.client,
        &["switch", "-c", "other", "--track", "origin/other"],
    );
    f.run(false, 0, "unchanged");
    // Rebasing a synced feature branch onto an advancing origin/main must not
    // be mistaken for a rewrite of origin/other.
    guard(&f, &["origin/main"], false);
    git(&f.client, &["switch", "main"]);
    git(
        &f.client,
        &["merge", "--no-ff", "-m", "merge other", &other_oid],
    );
    guard(&f, &["HEAD~1"], false);
}

#[test]
fn partial_rewrite_uses_tracking_log_then_anchor_then_ledger() {
    let f = Fixture::new();
    commit(&f.seed, "old", "old remote");
    let old = f.publish();
    f.run(false, 0, "fast_forwarded");
    f.local();
    git(&f.seed, &["reset", "--hard", &f.old]);
    commit(&f.seed, "new", "replacement");
    f.publish();
    fetch(&f);
    commit(&f.seed, "tail", "fast forward after rewrite");
    let new = f.publish();
    fetch(&f);
    assert_eq!(git(&f.client, &["merge-base", "HEAD", &new]), f.old);
    guard(&f, &[&new], true);
    git(&f.client, &["switch", "--detach"]);
    guard(&f, &[&new], true);
    git(&f.client, &["switch", "main"]);
    fs::remove_file(f.client.join(".git/logs").join(TRACK)).unwrap();
    let ledger = f.client.join(".git/gitfacet/rewrites.json");
    let _ = fs::remove_file(&ledger);
    // Track-scoped anchor from the real sync above catches the partial rewrite.
    guard(&f, &[&new], true);
    assert_eq!(
        branch(&json(&f, &["status"]), "main")["state"],
        "rewrite_suspected"
    );
    // Removing track-anchor leaves only the legacy binding anchor, which still matches.
    let state_dir = f.client.join(".git/gfct-sync");
    for entry in fs::read_dir(&state_dir).unwrap().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("track-anchor-")
        {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    guard(&f, &[&new], true);
    // Removing all anchors clears anchor proof; ledger alone still catches it for main only.
    for entry in fs::read_dir(&state_dir).unwrap().flatten() {
        if entry.file_name().to_string_lossy().starts_with("anchor-") {
            fs::remove_file(entry.path()).unwrap();
        }
    }
    guard(&f, &[&new], false);
    let dir = f.client.join(".git/gitfacet");
    fs::create_dir_all(&dir).unwrap();
    for (name, block) in [("other", false), ("main", true)] {
        fs::write(&ledger, json!([{"old_remote":old,"new_remote":new,"remote_branch":format!("refs/heads/{name}"),"binding":"test","timestamp":1}]).to_string()).unwrap();
        guard(&f, &[&new], block);
    }
}

#[test]
fn installed_hook_intercepts_a_real_pull_before_checkout_and_allows_ordinary_rebase() {
    let f = Fixture::new();
    cli(&f, &["setup"]);
    git(&f.client, &["config", "gitfacet.guard", "true"]);
    git(
        &f.client,
        &["remote", "set-url", "origin", "../upstream.git"],
    );
    let local = f.local();
    commit(&f.seed, "advance", "remote edit");
    let new = f.publish();
    run(command(&f, "git").args(["pull", "--rebase"]), 0);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_ne!(git(&f.client, &["rev-parse", "HEAD"]), local);
    run(command(&f, "git").args(["rebase", "origin/main"]), 0);
    let head = git(&f.client, &["rev-parse", "HEAD"]);
    git(&f.seed, &["reset", "--hard", &f.old]);
    commit(&f.seed, "new", "replacement");
    f.publish();
    let output = command(&f, "git")
        .args(["pull", "--rebase"])
        .output()
        .unwrap();
    assert!(
        matches!(output.status.code(), Some(1 | 128)),
        "expected hook-aborted pull exit 1 or 128, got {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(BLOCK));
    f.assert_clean(&head);
    assert_eq!(
        fs::read_to_string(f.client.join("file")).unwrap(),
        "local edit"
    );
    assert!(!f.client.join("new").exists());
}

#[cfg(unix)]
#[test]
fn hook_embeds_quoted_executable_falls_back_to_path_and_survives_uninstall() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;
    let f = Fixture::new();
    let new = f.rewrite();
    fetch(&f);
    let exe = f.root.join("tool's copy");
    // Keep the writable executable descriptor out of concurrent test forks
    // (otherwise a just-copied executable can fail with ETXTBSY).
    run(Command::new("cp").arg(GFCT).arg(&exe), 0);
    let bin = f.root.join("bin");
    fs::create_dir(&bin).unwrap();
    let git_exe = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|path| path.is_file())
        .unwrap();
    symlink(git_exe.canonicalize().unwrap(), bin.join("git")).unwrap();
    let hook = f.client.join(".git/hooks/pre-rebase");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let directory_mode = mode(hook.parent().unwrap());
    for _ in 0..2 {
        run(command(&f, exe.to_str().unwrap()).arg("setup"), 0);
        assert!(fs::read_to_string(&hook)
            .unwrap()
            .contains("# managed-by: gfct pre-rebase-guard"));
        assert_eq!(mode(&hook), 0o755);
        assert_eq!(mode(hook.parent().unwrap()), directory_mode);
    }
    let mut hook_cmd = command(&f, hook.to_str().unwrap());
    hook_cmd.arg(&new).env("PATH", &bin);
    let index = fs::read(f.client.join(".git/index")).unwrap();
    assert_eq!(run(&mut hook_cmd, 1).stderr, BLOCK.as_bytes());
    assert_eq!(fs::read(f.client.join(".git/index")).unwrap(), index);
    fs::remove_file(exe).unwrap();
    assert!(run(&mut hook_cmd, 0).stderr.is_empty());
    symlink(GFCT, bin.join("gfct")).unwrap();
    assert_eq!(run(&mut hook_cmd, 1).stderr, BLOCK.as_bytes());
}

#[test]
fn setup_preserves_unowned_chained_and_custom_hooks_without_force() {
    let f = Fixture::new();
    let hook = f.client.join(".git/hooks/pre-rebase");
    let manual = |label: &str| {
        let o = run(command(&f, GFCT).arg("setup"), 1);
        let text = String::from_utf8(o.stderr).unwrap();
        assert!(
            text.contains(label)
                && text.contains("GFCT='/")
                && text.contains("command -v gfct")
                && !text.contains("exec ")
        );
    };
    fs::write(&hook, "existing").unwrap();
    manual("unowned");
    assert_eq!(fs::read_to_string(&hook).unwrap(), "existing");
    let chained = "gfct internal pre-rebase-guard \"$@\"";
    fs::write(&hook, chained).unwrap();
    assert!(cli(&f, &["setup"]).contains("already configured"));
    assert_eq!(fs::read_to_string(&hook).unwrap(), chained);
    fs::write(&hook, "existing").unwrap();
    cli(&f, &["setup", "--force"]);
    assert!(fs::read_to_string(&hook).unwrap().contains("managed-by"));
    git(&f.client, &["config", "core.hooksPath", ".custom"]);
    manual("core.hooksPath");
    assert!(!f.client.join(".custom").exists());
    assert_eq!(json(&f, &["status"])["guard"], "custom_hooks_path");
    fs::create_dir(f.client.join("nested")).unwrap();
    run(
        command(&f, GFCT)
            .current_dir(f.client.join("nested"))
            .args(["setup", "--force"]),
        0,
    );
    assert!(fs::read_to_string(f.client.join(".custom/pre-rebase"))
        .unwrap()
        .contains("managed-by"));
    // Second setup without --force is idempotent once gfct owns the hook,
    // and status reports it as installed.
    assert_eq!(json(&f, &["status"])["guard"], "installed");
    run(
        command(&f, GFCT)
            .current_dir(f.client.join("nested"))
            .arg("setup"),
        0,
    );
    run(command(&f, GFCT).current_dir(&f.root).arg("setup"), 1);
}

#[test]
fn clone_installs_guard_handles_custom_and_bare_and_skips_shallow_rewrites() {
    let f = Fixture::new();
    let url = format!("file://{}/upstream.git/", f.root.display());
    let clone = |args: &[&str], code| {
        run(
            command(&f, GFCT)
                .current_dir(&f.root)
                .arg("clone")
                .args(args),
            code,
        )
    };
    clone(&[&url, "--", "--depth=1"], 0);
    let shallow = f.root.join("upstream");
    assert!(shallow.join(".git/hooks/pre-rebase").is_file());
    assert_eq!(
        git(&shallow, &["rev-parse", "--is-shallow-repository"]),
        "true"
    );
    git(&shallow, &["config", "gitfacet.guard", "true"]);
    f.rewrite();
    git(&shallow, &["fetch", "--depth=1", "origin"]);
    assert!(run(
        command(&f, GFCT).current_dir(&shallow).args([
            "internal",
            "pre-rebase-guard",
            "origin/main"
        ]),
        0
    )
    .stderr
    .is_empty());
    let o = clone(&[&url, "custom", "--", "-c", "core.hooksPath=my-hooks"], 0);
    assert!(String::from_utf8_lossy(&o.stderr).contains("core.hooksPath"));
    assert!(!f.root.join("custom/my-hooks").exists());
    clone(&[&url, "explicit"], 0);
    assert!(f.root.join("explicit/.git/hooks/pre-rebase").is_file());
    clone(&[&url, "explicit"], 128);
    for mode in ["--bare", "--mirror"] {
        clone(&[&url, &mode[2..], "--", mode], 0);
        assert!(!f.root.join(&mode[2..]).join("hooks/pre-rebase").exists());
    }
}

fn branch<'a>(status: &'a Value, name: &str) -> &'a Value {
    status["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["branch"] == name)
        .unwrap()
}

#[test]
fn status_is_offline_and_reports_dirt_worktrees_and_operation_markers() {
    let f = Fixture::new();
    assert!(cli(&f, &["status"]).contains("Tip: run gfct setup"));
    cli(&f, &["setup"]);
    git(&f.client, &["branch", "local"]);
    git(&f.client, &["branch", "bad"]);
    git(&f.client, &["config", "branch.bad.remote", "other"]);
    let linked = f.root.join("PRIVATE_MARKER");
    git(
        &f.client,
        &["worktree", "add", "-b", "busy", linked.to_str().unwrap()],
    );
    git(&f.client, &["mv", "second", "renamed"]);
    fs::write(f.client.join("file"), "edit").unwrap();
    fs::write(f.client.join("PRIVATE_MARKER"), "private").unwrap();
    let dir = f.client.join(".git");
    let index = fs::read(dir.join("index")).unwrap();
    let refs = git(&f.client, &["show-ref"]);
    let status = json(&f, &["status"]);
    assert_eq!(status["guard"], "installed");
    assert_eq!(status["operation"], Value::Null);
    assert_eq!(status["recovery_required"], false);
    assert_eq!(
        status["dirty"],
        json!({"clean":false,"staged":1,"unstaged":1,"untracked":1})
    );
    assert_eq!(
        status["auth"],
        json!({"configured":true,"profile":"user","status":"expired"})
    );
    assert_eq!(branch(&status, "main")["current"], true);
    assert_eq!(branch(&status, "main")["state"], "up_to_date");
    assert_eq!(branch(&status, "main")["remote_checked"], false);
    assert_eq!(branch(&status, "local")["state"], "local_only");
    assert_eq!(branch(&status, "local")["base"], "main");
    assert_eq!(branch(&status, "bad")["state"], "unsupported");
    assert_eq!(branch(&status, "busy")["state"], "worktree");
    assert_eq!(fs::read(dir.join("index")).unwrap(), index);
    assert_eq!(git(&f.client, &["show-ref"]), refs);
    fs::create_dir(dir.join("gfct-sync")).unwrap();
    fs::write(dir.join("gfct-sync/journal.json"), "{}").unwrap();
    for (marker, operation, abort) in [
        ("rebase-apply", "rebase", "git rebase --abort"),
        ("rebase-merge", "rebase", "git rebase --abort"),
        ("MERGE_HEAD", "merge", "git merge --abort"),
        ("CHERRY_PICK_HEAD", "cherry_pick", "git cherry-pick --abort"),
        ("REVERT_HEAD", "revert", "git revert --abort"),
        ("BISECT_LOG", "bisect", "git bisect reset"),
        ("sequencer", "sequencer", ""),
        ("index.lock", "index_lock", ""),
    ] {
        let path = dir.join(marker);
        fs::write(&path, &f.old).unwrap();
        let status = json(&f, &["status"]);
        assert_eq!(status["operation"], operation);
        assert_eq!(status["recovery_required"], true);
        if !abort.is_empty() {
            assert!(cli(&f, &["status"]).contains(&format!("{abort} && gfct sync")));
        }
        fs::remove_file(path).unwrap();
    }
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    assert!(f.gateway.checks.lock().unwrap().is_empty());
    assert_eq!(fs::read(dir.join("index")).unwrap(), index);
}

#[test]
fn status_distinguishes_local_and_advertised_tips_without_mutation() {
    let f = Fixture::new();
    let check = |remote: bool| {
        let refs = git(&f.client, &["show-ref"]);
        let index = fs::read(f.client.join(".git/index")).unwrap();
        let status = if remote {
            json(&f, &["status", "--remote"])
        } else {
            json(&f, &["status"])
        };
        assert_eq!(git(&f.client, &["show-ref"]), refs);
        assert_eq!(fs::read(f.client.join(".git/index")).unwrap(), index);
        let row = branch(&status, "main");
        assert_eq!(row["remote_checked"], remote);
        row.clone()
    };
    commit(&f.seed, "advance", "upstream");
    f.publish();
    assert_eq!(check(false)["state"], "up_to_date");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    let behind = check(true);
    assert_eq!(behind["state"], "behind");
    assert!(behind["behind"].is_null());
    assert!(f.gateway.fetches.load(SeqCst) > 0);
    assert_eq!(json(&f, &["status"])["auth"]["status"], "valid");
    let local = f.local();
    let ahead = check(false);
    assert_eq!(ahead["state"], "ahead");
    assert_eq!(ahead["ahead"], 1);
    assert_eq!(check(true)["state"], "diverged");
    fetch(&f);
    let diverged = check(false);
    assert_eq!(diverged["state"], "diverged");
    assert_eq!(diverged["ahead"], 1);
    assert_eq!(diverged["behind"], 1);
    git(&f.client, &["reset", "--hard", &f.old]);
    assert_eq!(check(false)["state"], "behind");
    assert_eq!(check(true)["behind"], 1);
    git(&f.client, &["reset", "--hard", &local]);
    f.rewrite();
    git(
        &f.client,
        &["fetch", "../upstream.git", "main:refs/heads/advertised"],
    );
    assert_eq!(check(true)["state"], "rewrite_suspected");
    fetch(&f);
    assert_eq!(check(false)["state"], "rewrite_suspected");
    git(
        &f.root.join("upstream.git"),
        &["config", "uploadpack.hideRefs", "refs/heads/main"],
    );
    assert_eq!(check(true)["state"], "diverged");
}

#[test]
fn status_omits_raw_credentials_and_detects_missing_or_expiring_sessions() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let f = Fixture::new();
    let path = f.root.join("hosts.json");
    let mut store: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let payload = URL_SAFE_NO_PAD.encode(json!({"exp":now+90}).to_string());
    for (token, status) in [
        (json!(format!("PRIVATE_MARKER.{payload}.s")), "expiring"),
        (Value::Null, "missing"),
    ] {
        let entry = store["hosts"]
            .as_object_mut()
            .unwrap()
            .values_mut()
            .next()
            .unwrap();
        let profile = &mut entry["profiles"]["user"];
        profile["id_token"] = token;
        profile["client_secret"] = json!("PRIVATE_MARKER");
        fs::write(&path, store.to_string()).unwrap();
        assert_eq!(json(&f, &["status"])["auth"]["status"], status);
    }
    git(
        &f.client,
        &[
            "remote",
            "set-url",
            "origin",
            "https://user:PRIVATE_MARKER@example.org/repo",
        ],
    );
    assert_eq!(json(&f, &["status"])["auth"]["status"], "unconfigured");
}

fn quarantine(f: &Fixture) -> (String, String) {
    git(&f.client, &["branch", "-m", "feat/review"]);
    f.local();
    let head = commit(&f.client, "second", "another edit");
    f.rewrite();
    f.gateway.deny.store(true, SeqCst);
    let result = f.run(false, 4, "quarantined");
    let id = result["quarantine_ref"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    (id, head)
}

#[test]
fn quarantine_review_and_drop_releases_only_verified_pins_and_matching_pauses() {
    let f = Fixture::new();
    let (id, head) = quarantine(&f);
    let short = &id[..12];
    let dir = f.client.join(".git/gfct-sync");
    let pause = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("pause-")
        })
        .unwrap();
    let mut other: Value = serde_json::from_slice(&fs::read(&pause).unwrap()).unwrap();
    other["binding"] = json!("a".repeat(64));
    let unrelated = dir.join("pause-other.json");
    fs::write(&unrelated, other.to_string()).unwrap();
    let status = json(&f, &["status"]);
    assert_eq!(branch(&status, "feat/review")["state"], "quarantined");
    assert_eq!(status["quarantine_count"], 1);
    assert_eq!(status["quarantines"][0]["commits"], 2);
    assert!(cli(&f, &["status"]).contains("gfct quarantine list"));
    let list = json(&f, &["quarantine", "list"]);
    let row = &list["quarantines"][0];
    assert_eq!(row["id"], id);
    assert_eq!(row["short_id"], short);
    assert_eq!(row["branch"], "refs/heads/feat/review");
    assert_eq!(row["commits"], 2);
    assert_eq!(row["blocked_positions"], json!([1]));
    assert_eq!(
        row["reason_summary"],
        "commit is not eligible for automatic replay"
    );
    assert!(
        cli(&f, &["quarantine", "list"]).contains(&format!("Next: gfct quarantine show {short}"))
    );
    for target in [
        &id[..],
        &short.to_uppercase(),
        "feat/review",
        "refs/heads/feat/review",
    ] {
        let show = json(&f, &["quarantine", "show", target]);
        assert_eq!(show["id"], id);
        assert_eq!(show["commits"][0]["subject"], "local edit");
        assert_eq!(show["commits"][0]["paths"], json!(["file"]));
        assert_eq!(show["commits"][0]["blocked"], true);
        assert_eq!(show["commits"][1]["blocked"], false);
        assert_eq!(show["commits"][1]["oid"], head);
    }
    let patch = cli(&f, &["quarantine", "show", short, "--patch"]);
    for expected in [
        "[BLOCKED]",
        "diff --git",
        "git cherry-pick",
        "git branch private-review",
        "gfct quarantine drop",
        "Old remote",
        "New remote",
    ] {
        assert!(patch.contains(expected), "{patch}");
    }
    run(
        command(&f, GFCT).args(["quarantine", "show", short, "--patch", "--json"]),
        2,
    );
    run(command(&f, GFCT).args(["quarantine", "drop"]), 2);
    run(
        command(&f, GFCT).args(["quarantine", "drop", short, "--all"]),
        2,
    );
    let lock = fs::File::open(f.client.join(".git/gfct-sync.lock")).unwrap();
    lock.try_lock().unwrap();
    run(command(&f, GFCT).args(["quarantine", "drop", short]), 1);
    drop(lock);
    fs::write(dir.join("journal.json"), "{}").unwrap();
    run(command(&f, GFCT).args(["quarantine", "drop", "--all"]), 1);
    fs::remove_file(dir.join("journal.json")).unwrap();
    assert_eq!(
        json(&f, &["quarantine", "drop", "feat/review"])["dropped"],
        json!([id])
    );
    assert!(!pause.exists());
    assert!(unrelated.exists());
    assert!(!f
        .client
        .join(format!(".git/gitfacet/quarantine/{id}.json"))
        .exists());
    assert!(git(
        &f.client,
        &[
            "for-each-ref",
            "refs/gitfacet/quarantine",
            "refs/gitfacet/quarantine-base"
        ]
    )
    .is_empty());
    f.assert_clean(&head);
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/heads/feat/review"]),
        head
    );
    f.gateway.deny.store(false, SeqCst);
    f.run(false, 0, "rebased");
}

#[test]
fn legacy_ambiguous_stale_and_symbolic_quarantines_protect_user_branches() {
    let f = Fixture::new();
    let (id, head) = quarantine(&f);
    let dir = f.client.join(".git/gitfacet/quarantine");
    let manifest = dir.join(format!("{id}.json"));
    let mut data: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let second = format!(
        "{}{}",
        &id[..4],
        if id.ends_with('a') {
            "b".repeat(60)
        } else {
            "a".repeat(60)
        }
    );
    let second_path = dir.join(format!("{second}.json"));
    let reference = format!("refs/gitfacet/quarantine/{second}");
    data["quarantine_ref"] = json!("refs/heads/feat/review");
    fs::write(&second_path, data.to_string()).unwrap();
    let count = || {
        json(&f, &["quarantine", "list"])["quarantines"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(count(), 1);
    git(&f.client, &["update-ref", &reference, &f.old]);
    assert_eq!(count(), 1);
    git(
        &f.client,
        &["symbolic-ref", &reference, "refs/heads/feat/review"],
    );
    assert_eq!(count(), 1);
    run(command(&f, GFCT).args(["quarantine", "drop", &second]), 1);
    git(&f.client, &["symbolic-ref", "--delete", &reference]);
    git(&f.client, &["update-ref", &reference, &head]);
    for target in ["feat/review", &id[..4]] {
        for action in ["show", "drop"] {
            let o = run(command(&f, GFCT).args(["quarantine", action, target]), 1);
            let error = String::from_utf8(o.stderr).unwrap();
            assert!(
                error.contains("ambiguous")
                    && error.contains(&id[..12])
                    && error.contains(&second[..12])
            );
        }
    }
    data.as_object_mut().unwrap().remove("branch");
    fs::write(&second_path, data.to_string()).unwrap();
    assert_eq!(count(), 2);
    assert!(json(&f, &["quarantine", "show", &second])["branch"].is_null());
    assert!(cli(&f, &["quarantine", "list"]).contains("(unknown)"));
    let base = format!("refs/gitfacet/quarantine-base/{second}");
    git(
        &f.client,
        &["symbolic-ref", &base, "refs/heads/feat/review"],
    );
    run(command(&f, GFCT).args(["quarantine", "drop", "--all"]), 1);
    assert_eq!(count(), 2);
    git(&f.client, &["symbolic-ref", "--delete", &base]);
    git(&f.client, &["update-ref", &base, &head]);
    run(command(&f, GFCT).args(["quarantine", "drop", "--all"]), 1);
    assert_eq!(count(), 2);
    git(&f.client, &["update-ref", "-d", &base]);
    assert_eq!(
        json(&f, &["quarantine", "drop", "--all"])["dropped"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(count(), 0);
    f.assert_clean(&head);
}

#[cfg(unix)]
fn marker_script(path: &std::path::Path, marker: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn clone_masks_hooks_monitor_and_filters_but_keeps_checkout_attributes() {
    let f = Fixture::new();
    let marker = f.root.join("executed");
    let hooks = f.root.join("template/hooks");
    fs::create_dir_all(&hooks).unwrap();
    marker_script(&hooks.join("post-checkout"), &marker);
    let monitor = f.root.join("monitor");
    marker_script(&monitor, &marker);
    let config = f.root.join("global");
    fs::write(
        &config,
        format!(
            r#"[core]
    fsmonitor = {monitor}
    autocrlf = true
[filter "example"]
    smudge = {monitor}
    required = true
[diff]
    external = {monitor}
"#,
            monitor = monitor.display()
        ),
    )
    .unwrap();
    commit(
        &f.seed,
        ".gitattributes",
        "second text eol=lf filter=example\n",
    );
    f.publish();
    run(
        command(&f, GFCT)
            .current_dir(&f.root)
            .env("GIT_CONFIG_GLOBAL", config)
            .env("GIT_TEMPLATE_DIR", f.root.join("template"))
            .args(["clone", "upstream.git", "checkout"]),
        0,
    );
    let checkout = f.root.join("checkout");
    assert!(checkout.join(".git/hooks/post-checkout").exists());
    assert!(checkout.join(".git/hooks/pre-rebase").exists());
    assert_eq!(fs::read(checkout.join("second")).unwrap(), b"another\n");
    assert!(!marker.exists());
}

#[cfg(unix)]
#[test]
fn sync_masks_repository_hooks_and_monitor_during_replay() {
    let f = Fixture::new();
    f.local();
    commit(&f.seed, "remote", "upstream");
    f.publish();
    let marker = f.root.join("executed");
    let hooks = f.root.join("custom");
    fs::create_dir(&hooks).unwrap();
    for hook in [
        "pre-rebase",
        "reference-transaction",
        "post-checkout",
        "monitor",
    ] {
        marker_script(&hooks.join(hook), &marker);
    }
    git(
        &f.client,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    git(
        &f.client,
        &[
            "config",
            "core.fsmonitor",
            hooks.join("monitor").to_str().unwrap(),
        ],
    );
    f.run(false, 0, "rebased");
    assert!(!marker.exists());
}

#[test]
fn clone_blocks_implicit_file_and_ext_and_honors_explicit_override() {
    let f = Fixture::new();
    let config = f.root.join("global");
    let url = "https://example.invalid/repo.git";
    fs::write(
        &config,
        format!(
            r#"[url "file://{}/upstream.git"]
    insteadOf = {url}
[protocol "file"]
    allow = always
[protocol "ext"]
    allow = always
"#,
            f.root.display()
        ),
    )
    .unwrap();
    let clone = |source: &str| {
        let mut cmd = command(&f, GFCT);
        cmd.current_dir(&f.root)
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_GLOBAL", &config)
            .args(["clone", source, "checkout"]);
        cmd
    };
    for (source, protocol) in [(url, "file"), ("ext::touch executed", "ext")] {
        for cmd in [
            &mut clone(source),
            clone(source).env("GIT_ALLOW_PROTOCOL", "file:ext"),
        ] {
            let output = run(cmd, 128);
            assert!(String::from_utf8_lossy(&output.stderr)
                .contains(&format!("transport '{protocol}' not allowed")));
        }
    }
    assert!(!f.root.join("executed").exists());
    run(clone(url).args(["--", "-c", "protocol.file.allow=user"]), 0);
    let checkout = f.root.join("checkout");
    assert!(checkout.join(".git/hooks/pre-rebase").exists());
    assert_eq!(
        git(&checkout, &["config", "--local", "protocol.file.allow"]),
        "user"
    );
}

fn gateway_clone(f: &Fixture, url: &str) -> Command {
    let mut cmd = command(f, GFCT);
    cmd.current_dir(&f.root)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "credential.helper")
        .env(
            "GIT_CONFIG_VALUE_0",
            git(&f.client, &["config", "credential.helper"]),
        )
        .args(["clone", url, "checkout"]);
    cmd
}

#[test]
fn recursive_clone_refuses_file_submodules_for_http_and_local_sources() {
    let f = Fixture::new();
    git(
        &f.seed,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &f.old,
            "nested",
        ],
    );
    let local = format!("file://{}/upstream.git", f.root.display());
    fs::write(
        f.seed.join(".gitmodules"),
        format!("[submodule \"nested\"]\npath = nested\nurl = {local}\n"),
    )
    .unwrap();
    git(&f.seed, &["add", ".gitmodules"]);
    git(&f.seed, &["commit", "-qm", "add submodule"]);
    f.publish();
    let http = git(&f.client, &["remote", "get-url", "origin"]);
    for source in [http, local] {
        let output = gateway_clone(&f, &source)
            .args(["--", "--recurse-submodules"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(stderr.contains("transport 'file' not allowed"), "{stderr}");
        assert!(f.root.join("checkout/.gitmodules").exists());
        assert!(!f.root.join("checkout/nested/.git").exists());
        fs::remove_dir_all(f.root.join("checkout")).unwrap();
    }
}

#[test]
fn clone_and_sync_decline_even_url_specific_redirects() {
    let f = Fixture::new();
    let url =
        git(&f.client, &["remote", "get-url", "origin"]).replace("upstream.git", "redirect.git");
    let config = f.root.join("global");
    let key = format!("http.{url}.followRedirects");
    git(
        &f.root,
        &["config", "--file", config.to_str().unwrap(), &key, "true"],
    );
    let output = gateway_clone(&f, &url)
        .env("GIT_CONFIG_GLOBAL", &config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(f.gateway.redirects.load(SeqCst), 1);
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);

    git(&f.client, &["remote", "set-url", "origin", &url]);
    git(&f.client, &["config", &key, "true"]);
    f.run(false, 7, "retry_later");
    assert_eq!(f.gateway.redirects.load(SeqCst), 2);
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);

    run(
        gateway_clone(&f, &url)
            .env("GIT_CONFIG_GLOBAL", &config)
            .args(["--", "-c", "http.followRedirects=initial"]),
        0,
    );
    assert_eq!(f.gateway.fetches.load(SeqCst), 1);
}
