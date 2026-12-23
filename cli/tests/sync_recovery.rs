#[path = "sync/fixture.rs"]
mod fixture;

use fixture::{commit, git, Fixture};
use serde_json::{json, Value};
use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering::SeqCst;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn fast_forward_then_ordinary_divergence() {
    let f = Fixture::new();
    commit(&f.seed, "remote", "first");
    let new = f.publish();
    assert_eq!(
        f.run(false, 0, "fast_forwarded")["transition"],
        "fast_forward"
    );
    f.assert_clean(&new);
    f.local();
    commit(&f.seed, "remote", "second");
    let new = f.publish();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "fast_forward");
    assert_eq!(result["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
}

#[test]
fn forced_rewrite_installs_two_verified_commits_once_with_rotated_token() {
    let f = Fixture::new();
    f.local();
    let head = commit(&f.client, "second", "two");
    let new = f.rewrite();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(result["new_remote"], new);
    assert_eq!(result["replayed"], 2);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD~2"]), new);
    assert_eq!(
        git(&f.client, &["log", "-2", "--format=%s"]),
        "two\nlocal edit"
    );
    assert_eq!(
        git(
            &f.client,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/gitfacet/backup"
            ]
        ),
        head
    );
    assert_eq!(git(&f.client, &["show", "HEAD:second"]), "two");
    let installed = git(&f.client, &["rev-parse", "HEAD"]);
    f.assert_clean(&installed);
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 4);
    assert!(fs::read_to_string(f.root.join("hosts.json"))
        .unwrap()
        .contains("rotated"));
    assert_eq!(f.run(false, 0, "ahead")["replayed"], 0);
    f.assert_clean(&installed);
}

#[test]
fn rename_source_and_destination_checked_and_quarantine_is_durable() {
    let f = Fixture::new();
    git(&f.client, &["mv", "file", "renamed"]);
    git(&f.client, &["commit", "-m", "rename"]);
    let head = git(&f.client, &["rev-parse", "HEAD"]);
    git(&f.seed, &["checkout", "--orphan", "replacement"]);
    commit(&f.seed, "remote", "independent");
    let new = f.publish();
    f.gateway.deny.store(true, SeqCst);
    let result = f.run(true, 4, "quarantined");
    assert_eq!(result["purge"], "skipped");
    assert_eq!(
        f.gateway.checks.lock().unwrap()[0]["paths"],
        json!(["file", "renamed"])
    );
    let reference = result["quarantine_ref"].as_str().unwrap();
    let id = reference.strip_prefix("refs/gitfacet/quarantine/").unwrap();
    assert_eq!(id.len(), 64);
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
    let path = f.client.join(format!(".git/gitfacet/quarantine/{id}.json"));
    let manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(manifest["commits"], json!([head]));
    assert_eq!(manifest["new_remote"], new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    f.assert_clean(&head);
    assert_eq!(f.run(false, 4, "quarantined")["quarantine_ref"], reference);
    assert_eq!(f.gateway.fetches.load(SeqCst), 1);
    git(&f.client, &["reset", "--hard", &new]);
    f.gateway.deny.store(false, SeqCst);
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
}

#[test]
fn http_errors_never_quarantine_or_install() {
    for (status, exit, expected) in [
        (409, 7, "retry_later"),
        (401, 6, "access_unavailable"),
        (403, 6, "access_unavailable"),
        (503, 7, "retry_later"),
        (404, 2, "unsupported"),
    ] {
        let f = Fixture::new();
        let head = f.local();
        f.rewrite();
        f.gateway.status.store(status, SeqCst);
        let result = f.run(true, exit, expected);
        assert!(result["quarantine_ref"].is_null());
        assert_eq!(result["purge"], "skipped");
        assert_eq!(result["replayed"], 0);
        f.assert_clean(&head);
        assert!(git(&f.client, &["for-each-ref", "refs/gitfacet"]).is_empty());
        assert_eq!(f.gateway.checks.lock().unwrap().len(), 1);
    }
}

#[test]
fn concurrent_fetch_during_final_check_cannot_install() {
    let f = Fixture::new();
    let head = f.local();
    f.rewrite();
    f.gateway.race.store(true, SeqCst);
    let result = f.run(false, 7, "retry_later");
    assert_eq!(result["replayed"], 0);
    assert_eq!(git(&f.client, &["rev-parse", "origin/main"]), head);
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 2);
    f.assert_clean(&head);
}

#[test]
fn hidden_path_preserves_whole_series_without_sending_missing_name() {
    let f = Fixture::new();
    let first = f.local();
    let head = commit(&f.client, "second", "sensitive");
    git(&f.seed, &["checkout", "--orphan", "replacement"]);
    git(&f.seed, &["rm", "-f", "second"]);
    commit(&f.seed, "remote", "replacement");
    f.publish();
    let result = f.run(false, 4, "quarantined");
    let reference = result["quarantine_ref"].as_str().unwrap();
    assert_eq!(git(&f.client, &["rev-parse", reference]), head);
    assert_eq!(
        git(&f.client, &["rev-parse", &format!("{reference}^")]),
        first
    );
    assert_eq!(f.gateway.checks.lock().unwrap().len(), 0);
    f.assert_clean(&head);
}

#[test]
fn protecting_work_must_succeed_before_reporting_quarantine() {
    for path in ["refs/gitfacet/quarantine", "gitfacet/quarantine"] {
        let f = Fixture::new();
        let head = f.local();
        f.rewrite();
        f.gateway.deny.store(true, SeqCst);
        let obstruction = f.client.join(".git").join(path);
        fs::create_dir_all(obstruction.parent().unwrap()).unwrap();
        if path.starts_with("refs/") {
            git(&f.client, &["update-ref", path, &head]);
        } else {
            fs::write(obstruction, "occupied").unwrap();
        }
        let result = f.run(false, 1, "error");
        assert!(result["quarantine_ref"].is_null());
        assert_eq!(git(&f.client, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
    }
}

#[test]
fn killed_replay_releases_lock_and_resumes_with_original_snapshot() {
    let f = Fixture::new();
    f.local();
    let new = f.rewrite();
    f.gateway.pause.store(true, SeqCst);
    let mut child = f.command().stdout(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    while f.gateway.checks.lock().unwrap().len() < 2 {
        assert!(
            Instant::now() < deadline && child.try_wait().unwrap().is_none(),
            "replay did not reach final preflight"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let dir = f.client.join(".git/gfct-sync");
    assert!(dir.join("replay").is_dir());
    assert!(dir.join("journal.json").is_file());
    f.run(false, 7, "retry_later");
    child.kill().unwrap();
    child.wait().unwrap();
    f.gateway.pause.store(false, SeqCst);
    // Losing access during recovery must not unpin the original snapshot.
    let remote = f.root.join("upstream.git");
    git(
        &remote,
        &["config", "uploadpack.hideRefs", "refs/heads/main"],
    );
    f.run(false, 6, "access_unavailable");
    assert!(dir.join("journal.json").is_file());
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/gitfacet/sync/tracking"]),
        f.old
    );
    git(&remote, &["config", "--unset", "uploadpack.hideRefs"]);
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    f.assert_clean(&git(&f.client, &["rev-parse", "HEAD"]));
}

#[test]
fn pending_install_keeps_pins_and_intervening_edits() {
    let f = Fixture::new();
    let head = f.local();
    f.rewrite();
    f.run(false, 0, "rebased");
    let candidate = git(&f.client, &["rev-parse", "HEAD"]);
    let dir = f.client.join(".git/gfct-sync");
    let path = fs::read_dir(dir.join("completed"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    record["phase"] = json!("files_installed");
    fs::write(dir.join("journal.json"), record.to_string()).unwrap();
    git(&f.client, &["update-ref", "refs/gitfacet/sync/head", &head]);
    git(
        &f.client,
        &["update-ref", "refs/gitfacet/sync/candidate", &candidate],
    );
    git(&f.client, &["update-ref", "refs/heads/main", &head]);
    fs::write(f.client.join("file"), "intervening edit").unwrap();
    assert_eq!(f.run(true, 8, "recovery_required")["purge"], "skipped");
    assert_eq!(
        fs::read_to_string(f.client.join("file")).unwrap(),
        "intervening edit"
    );
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/gitfacet/sync/head"]),
        head
    );
    assert_eq!(
        git(&f.client, &["rev-parse", "refs/gitfacet/sync/candidate"]),
        candidate
    );
    assert!(dir.join("journal.json").exists());
}

#[test]
fn purge_refuses_other_worktrees_and_shared_stores() {
    let mut f = Fixture::new();
    let linked = f.root.join("linked");
    git(
        &f.client,
        &[
            "worktree",
            "add",
            "-b",
            "other",
            linked.to_str().unwrap(),
            "origin/main",
        ],
    );
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    let primary = std::mem::replace(&mut f.client, linked.clone());
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    f.client = primary;
    git(&f.client, &["worktree", "remove", linked.to_str().unwrap()]);
    fs::write(
        f.client.join(".git/objects/info/alternates"),
        format!("{}\n", f.root.join("upstream.git/objects").display()),
    )
    .unwrap();
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
}

#[test]
fn purge_releases_completed_backup_and_prunes_retired_history_only() {
    let f = Fixture::new();
    let head = f.local();
    let new = f.rewrite();
    f.run(false, 0, "rebased");
    git(&f.client, &["branch", "user-owned", &new]);
    assert_eq!(
        git(
            &f.client,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/gitfacet/backup"
            ]
        ),
        head
    );
    assert_eq!(f.run(true, 0, "ahead")["purge"], "completed");
    assert!(git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).is_empty());
    assert_eq!(git(&f.client, &["rev-parse", "user-owned"]), new);
    // Scoped purge releases the verified backup ref and expires synchronized
    // reflog entries. Object retention remains cooperative and best effort.
    assert!(!git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).contains(&head));
}

#[test]
fn purge_preserves_unverified_pins() {
    let f = Fixture::new();
    let reference = "refs/gitfacet/backup/user-owned";
    git(&f.client, &["update-ref", reference, &f.old]);
    assert_eq!(f.run(true, 9, "purge_incomplete")["purge"], "skipped");
    assert_eq!(git(&f.client, &["rev-parse", reference]), f.old);
}

#[test]
fn setup_dirty_and_missing_base_have_distinct_actions() {
    let f = Fixture::new();
    fs::write(f.client.join("untracked"), "keep").unwrap();
    let mut dirty = f.command();
    dirty.args(["--current", "--no-autostash"]);
    let dirty_output = dirty.output().unwrap();
    assert_eq!(dirty_output.status.code(), Some(3));
    fs::remove_file(f.client.join("untracked")).unwrap();
    git(&f.client, &["switch", "--detach"]);
    f.run(false, 2, "unsupported");
    git(&f.client, &["switch", "main"]);
    git(&f.client, &["update-ref", "-d", "refs/remotes/origin/main"]);
    f.run(false, 5, "base_unknown");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
}

#[test]
fn retry_after_stale_tip_recovers_first_fetch_old_oid() {
    let f = Fixture::new();
    f.local();
    f.rewrite();
    f.gateway.status.store(409, SeqCst);
    f.run(false, 7, "retry_later");
    f.gateway.status.store(200, SeqCst);
    commit(&f.seed, "remote", "continued");
    let new = f.publish();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
}

/// The gateway records a pushed commit under the authenticated identity (Q-67), so its id differs
/// from the one `git push` left in the tracking ref.
#[test]
fn pushed_commit_recorded_under_another_author_is_never_replayed() {
    for later_edit in [false, true] {
        let f = Fixture::new();
        let pushed = commit(&f.client, "added", "local edit");
        git(
            &f.client,
            &["update-ref", "refs/remotes/origin/main", &pushed],
        );
        git(&f.seed, &["fetch", "-q", "../client", "main"]);
        git(&f.seed, &["reset", "-q", "--hard", "FETCH_HEAD"]);
        git(
            &f.seed,
            &[
                "commit",
                "-q",
                "--amend",
                "--no-edit",
                "--author=user <user@test>",
            ],
        );
        let recorded = f.publish();
        assert_ne!(recorded, pushed);
        if later_edit {
            commit(&f.client, "added", "second edit");
            assert_eq!(f.run(false, 0, "rebased")["replayed"], 1);
            assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), recorded);
            assert_eq!(git(&f.client, &["show", "HEAD:added"]), "second edit");
        } else {
            assert_eq!(f.run(false, 0, "realigned")["replayed"], 0);
            f.assert_clean(&recorded);
        }
    }
}

#[test]
fn rewind_with_no_local_work_realigns_and_purges_in_one_run() {
    let f = Fixture::new();
    commit(&f.seed, "retired", "retired");
    let remote = f.publish();
    f.run(false, 0, "fast_forwarded");
    git(&f.seed, &["reset", "--hard", &f.old]);
    f.publish();
    let result = f.run(true, 0, "realigned");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["purge"], "completed");
    assert_eq!(result["replayed"], 0);
    f.assert_clean(&f.old);
    assert!(!Command::new("git")
        .current_dir(&f.client)
        .args(["cat-file", "-e", &remote])
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn conflicts_and_empty_replacements_pause_the_original_series() {
    for content in ["conflicting edit", "local edit"] {
        let f = Fixture::new();
        let head = f.local();
        git(&f.seed, &["checkout", "--orphan", "replacement"]);
        commit(&f.seed, "file", content);
        f.publish();
        let result = f.run(false, 4, "quarantined");
        let reference = result["quarantine_ref"].as_str().unwrap();
        assert_eq!(git(&f.client, &["rev-parse", reference]), head);
        f.assert_clean(&head);
    }
}

#[test]
fn ignored_checkout_collision_preserves_local_bytes() {
    let f = Fixture::new();
    fs::write(f.client.join(".git/info/exclude"), "remote\n").unwrap();
    fs::write(f.client.join("remote"), "keep ignored bytes").unwrap();
    commit(&f.seed, "remote", "new remote file");
    f.publish();
    f.run(false, 3, "dirty");
    assert_eq!(
        fs::read_to_string(f.client.join("remote")).unwrap(),
        "keep ignored bytes"
    );
    f.assert_clean(&f.old);
}

#[test]
fn legacy_lock_file_and_untouched_before_fetch_snapshot_are_recoverable() {
    let f = Fixture::new();
    let dir = f.client.join(".git");
    fs::write(dir.join("gfct-sync.lock"), "").unwrap();
    fs::create_dir(dir.join("gfct-sync")).unwrap();
    fs::write(
        dir.join("gfct-sync/journal.json"),
        json!({"phase":"before_fetch","head":f.old,"tracking":f.old,"branch":"main"}).to_string(),
    )
    .unwrap();
    let new = f.rewrite();
    f.run(false, 0, "realigned");
    f.assert_clean(&new);
}
