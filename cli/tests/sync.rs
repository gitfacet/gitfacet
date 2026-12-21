#[path = "sync/fixture.rs"]
mod fixture;

use fixture::{commit, git, Fixture};
use serde_json::{json, Value};
use std::fs;
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn dirty_tree_refuses_before_fetch_and_has_stable_json() {
    let f = Fixture::new();
    fs::write(f.client.join("untracked.txt"), "keep\n").unwrap();
    let mut cmd = f.command();
    cmd.args(["--current", "--no-autostash"]);
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["status"], "dirty");
    assert!(f.client.join("untracked.txt").exists());
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
}

#[test]
fn no_profile_fails_closed_without_replacing_branch() {
    let f = Fixture::new();
    fs::remove_file(f.root.join("hosts.json")).unwrap();
    f.run(false, 6, "access_unavailable");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    f.assert_clean(&f.old);
}

const FEATURE: &str = "refs/heads/feature/x";
const TRACK: &str = "refs/remotes/origin/feature/x";

fn publish_feature(f: &Fixture) -> String {
    git(
        &f.seed,
        &[
            "push",
            "--force",
            "../upstream.git",
            "HEAD:refs/heads/feature/x",
        ],
    );
    git(&f.seed, &["rev-parse", "HEAD"])
}

fn feature_checkout() -> (Fixture, String) {
    let f = Fixture::new();
    git(&f.seed, &["switch", "-c", "feature/x"]);
    commit(&f.seed, "feature", "old feature");
    let old = publish_feature(&f);
    git(
        &f.client,
        &["fetch", "../upstream.git", &format!("{FEATURE}:{TRACK}")],
    );
    git(&f.client, &["switch", "--track", "origin/feature/x"]);
    assert_eq!(
        git(&f.client, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
    (f, old)
}

fn rewrite_both(f: &Fixture, conflict: bool) -> String {
    git(&f.seed, &["switch", "main"]);
    let main = f.rewrite();
    commit(&f.seed, "feature", "new feature");
    if conflict {
        commit(&f.seed, "file", "conflicting edit");
    }
    let new = publish_feature(f);
    assert_ne!(main, f.old);
    assert_ne!(main, new);
    new
}

#[test]
fn fast_forward_fetches_only_the_tracked_feature() {
    let (f, old) = feature_checkout();
    commit(&f.seed, "feature", "updated feature");
    let new = publish_feature(&f);
    f.publish();
    // Configured extra mappings must not update other refs as a side effect.
    git(
        &f.client,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/heads/feature/x:refs/remotes/extra/x",
        ],
    );
    let result = f.run(false, 0, "fast_forwarded");
    assert_eq!(result["transition"], "fast_forward");
    assert_eq!(result["old_remote"], old);
    assert_eq!(result["new_remote"], new);
    assert_eq!(git(&f.client, &["symbolic-ref", "HEAD"]), FEATURE);
    assert_eq!(git(&f.client, &["rev-parse", TRACK]), new);
    assert_eq!(git(&f.client, &["rev-parse", "origin/main"]), f.old);
    assert!(git(&f.client, &["for-each-ref", "refs/remotes/extra"]).is_empty());
    assert_eq!(
        fs::read_to_string(f.client.join("feature")).unwrap(),
        "updated feature"
    );
    f.assert_clean(&new);
}

#[test]
fn renamed_local_branch_needs_no_origin_head() {
    let (f, old) = feature_checkout();
    git(&f.client, &["branch", "-m", "work"]);
    git(
        &f.client,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    f.run(false, 0, "unchanged");
    assert_eq!(git(&f.client, &["symbolic-ref", "HEAD"]), "refs/heads/work");
    assert_eq!(
        git(
            &f.client,
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        TRACK
    );
    f.assert_clean(&old);
}

#[test]
fn invalid_checkouts_are_unsupported_before_fetch() {
    let (f, old) = feature_checkout();
    for args in [
        &["config", "--unset", "branch.feature/x.merge"][..],
        &["config", "branch.feature/x.merge", "refs/tags/x"],
        &["config", "branch.feature/x.merge", "refs/heads/bad..name"],
        &["config", "branch.feature/x.remote", "other"],
    ] {
        git(&f.client, args);
        f.run(false, 2, "unsupported");
        git(&f.client, &["config", "branch.feature/x.merge", FEATURE]);
    }
    git(&f.client, &["config", "branch.feature/x.remote", "origin"]);
    git(
        &f.client,
        &[
            "config",
            "--add",
            "branch.feature/x.merge",
            "refs/heads/main",
        ],
    );
    f.run(false, 2, "unsupported");
    git(
        &f.client,
        &[
            "config",
            "--replace-all",
            "branch.feature/x.merge",
            "refs/heads/HEAD",
        ],
    );
    f.run(false, 2, "unsupported");
    git(&f.client, &["config", "branch.feature/x.merge", FEATURE]);
    git(&f.client, &["switch", "--detach"]);
    f.run(false, 2, "unsupported");
    git(&f.client, &["tag", "nonbranch", &old]);
    git(&f.client, &["symbolic-ref", "HEAD", "refs/tags/nonbranch"]);
    f.run(false, 2, "unsupported");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
}

#[test]
fn main_and_feature_rewrite_checks_and_replays_only_local_edits_on_feature() {
    let (f, old) = feature_checkout();
    let head = f.local();
    let new = rewrite_both(&f, false);
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["old_remote"], old);
    assert_eq!(result["new_remote"], new);
    assert_eq!(result["replayed"], 1);
    let check = json!({"version":1,"tip":new,"paths":["file"]});
    assert_eq!(*f.gateway.checks.lock().unwrap(), [check.clone(), check]);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_eq!(git(&f.client, &["rev-parse", TRACK]), new);
    assert_eq!(git(&f.client, &["rev-parse", "origin/main"]), f.old);
    assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
    assert_eq!(git(&f.client, &["show", "HEAD:feature"]), "new feature");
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
    let installed = git(&f.client, &["rev-parse", "HEAD"]);
    f.run(false, 0, "ahead");
    f.assert_clean(&installed);
}

#[test]
fn feature_rewrite_quarantines_denied_conflicting_or_unrelated_work() {
    for reason in ["replay_not_eligible", "replay_conflict", "unknown_ancestry"] {
        let (f, old) = feature_checkout();
        if reason == "unknown_ancestry" {
            git(&f.client, &["checkout", "--orphan", "unrelated"]);
            commit(&f.client, "file", "unrelated root");
            git(&f.client, &["branch", "-M", "feature/x"]);
            git(&f.client, &["branch", "--set-upstream-to=origin/feature/x"]);
        }
        let head = f.local();
        let new = rewrite_both(&f, reason == "replay_conflict");
        f.gateway
            .deny
            .store(reason == "replay_not_eligible", SeqCst);
        let result = f.run(false, 4, "quarantined");
        let reference = result["quarantine_ref"].as_str().unwrap();
        let id = reference.strip_prefix("refs/gitfacet/quarantine/").unwrap();
        assert_eq!(git(&f.client, &["rev-parse", reference]), head);
        assert_eq!(
            git(
                &f.client,
                &["rev-parse", &format!("refs/gitfacet/quarantine-base/{id}")]
            ),
            old
        );
        let manifest: Value = serde_json::from_slice(
            &fs::read(f.client.join(format!(".git/gitfacet/quarantine/{id}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["reason"], reason);
        assert_eq!(manifest["new_remote"], new);
        assert_eq!(
            manifest["commits"].as_array().unwrap().last().unwrap(),
            &head
        );
        assert_eq!(
            f.gateway.checks.lock().unwrap().len(),
            usize::from(reason != "unknown_ancestry")
        );
        f.assert_clean(&head);
    }
}

#[test]
fn unadvertised_feature_preserves_local_work_tracking_and_evidence() {
    for deleted in [true, false] {
        let (f, old) = feature_checkout();
        f.run(false, 0, "unchanged");
        let head = f.local();
        let remote = f.root.join("upstream.git");
        if deleted {
            git(&remote, &["update-ref", "-d", FEATURE]);
        } else {
            // Hidden and suspended heads both disappear from advertisement.
            git(&remote, &["config", "uploadpack.hideRefs", FEATURE]);
        }
        let refs = git(&remote, &["show-ref"]);
        let log = f.client.join(".git/logs").join(TRACK);
        let before = fs::read(&log).unwrap();
        let dir = f.client.join(".git/gfct-sync");
        let anchor = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("anchor-")
            })
            .unwrap();
        let evidence = fs::read(&anchor).unwrap();
        let result = f.run(true, 6, "access_unavailable");
        assert_eq!(result["purge"], "skipped");
        assert_eq!(result["old_remote"], old);
        assert!(result["new_remote"].is_null());
        assert_eq!(git(&f.client, &["rev-parse", TRACK]), old);
        assert_eq!(git(&f.client, &["symbolic-ref", "HEAD"]), FEATURE);
        assert_eq!(
            fs::read_to_string(f.client.join("file")).unwrap(),
            "local edit"
        );
        assert_eq!(fs::read(log).unwrap(), before);
        assert_eq!(fs::read(anchor).unwrap(), evidence);
        assert_eq!(git(&remote, &["show-ref"]), refs);
        assert_eq!(f.gateway.checks.lock().unwrap().len(), 1);
        f.assert_clean(&head);
    }
}

#[test]
fn feature_fetch_distinguishes_http_outage_from_rejected_credentials() {
    for (http, exit, status) in [
        (503, 7, "retry_later"),
        (401, 6, "access_unavailable"),
        (403, 6, "access_unavailable"),
    ] {
        let (f, old) = feature_checkout();
        let head = f.local();
        f.gateway.fetch_status.store(http, SeqCst);
        f.run(false, exit, status);
        assert_eq!(git(&f.client, &["rev-parse", TRACK]), old);
        assert!(f.gateway.checks.lock().unwrap().is_empty());
        f.assert_clean(&head);
    }
}

#[test]
fn unreachable_gateway_is_retryable_and_keeps_feature_work() {
    let (mut f, old) = feature_checkout();
    let head = f.local();
    f.stop_gateway();
    f.run(false, 7, "retry_later");
    assert_eq!(git(&f.client, &["rev-parse", TRACK]), old);
    f.assert_clean(&head);
}

#[test]
fn manual_fetch_of_both_rewritten_heads_recovers_the_old_feature_line() {
    let (f, old) = feature_checkout();
    f.local();
    let new = rewrite_both(&f, false);
    git(
        &f.client,
        &[
            "fetch",
            "../upstream.git",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    assert_ne!(git(&f.client, &["rev-parse", "origin/main"]), f.old);
    assert_eq!(git(&f.client, &["rev-parse", TRACK]), new);
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["transition"], "rewrite");
    assert_eq!(result["old_remote"], old);
    assert_eq!(result["new_remote"], new);
    assert_eq!(result["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
}

fn run_all(f: &Fixture, purge: bool, exit: i32) -> Value {
    let mut cmd = f.command();
    cmd.arg("--all");
    if purge {
        cmd.arg("--purge-local");
    }
    let output = cmd.output().unwrap();
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(exit), "{text}");
    assert_eq!(text.lines().count(), 1);
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result.as_object().unwrap().len(), 6);
    assert_eq!(result["version"], 1);
    assert_eq!(result["mode"], "all");
    assert_eq!(result["exit"], exit);
    assert!(result["status"].is_string());
    for row in result["branches"].as_array().unwrap() {
        let fields = row.as_object().unwrap();
        assert_eq!(fields.len(), 10);
        for key in [
            "branch",
            "kind",
            "status",
            "exit",
            "transition",
            "old_remote",
            "new_remote",
            "replayed",
            "quarantine_ref",
            "action",
        ] {
            assert!(fields.contains_key(key), "{row}");
        }
    }
    result
}

fn assert_local_only(f: &Fixture) {
    assert_eq!(
        git(
            &f.client,
            &[
                "for-each-ref",
                "--format=%(upstream)",
                "refs/heads/feat/local"
            ]
        ),
        ""
    );
    assert_eq!(
        git(
            &f.root.join("upstream.git"),
            &["for-each-ref", "refs/heads/feat/local"]
        ),
        ""
    );
    assert_eq!(
        git(
            &f.client,
            &["for-each-ref", "refs/remotes/origin/feat/local"]
        ),
        ""
    );
}

#[test]
fn local_only_replays_just_the_linear_suffix_after_a_rewrite_or_manual_fetch() {
    for manual in [false, true] {
        let f = Fixture::new();
        git(&f.client, &["switch", "-c", "feat/local"]);
        f.local();
        commit(&f.client, "second", "another edit");
        let new = f.rewrite();
        if manual {
            git(
                &f.client,
                &[
                    "fetch",
                    "../upstream.git",
                    "+refs/heads/main:refs/remotes/origin/main",
                ],
            );
        }
        let result = f.run(false, 0, "rebased");
        assert_eq!(result["replayed"], 2);
        assert_eq!(result["old_remote"], f.old);
        assert_eq!(result["new_remote"], new);
        assert_eq!(result["transition"], "rewrite");
        assert_eq!(git(&f.client, &["rev-parse", "HEAD~2"]), new);
        assert_eq!(git(&f.client, &["rev-parse", "main"]), f.old);
        assert_eq!(
            git(&f.client, &["log", "-2", "--format=%s"]),
            "another edit\nlocal edit"
        );
        let file = json!({"version":1,"tip":new,"paths":["file"]});
        let second = json!({"version":1,"tip":new,"paths":["second"]});
        assert_eq!(
            *f.gateway.checks.lock().unwrap(),
            [file.clone(), second.clone(), file, second]
        );
        let head = git(&f.client, &["rev-parse", "HEAD"]);
        f.run(false, 0, "ahead");
        f.assert_clean(&head);
        assert_local_only(&f);
    }
}

#[test]
fn ledger_survives_expired_reflogs_and_proves_a_fork_before_the_old_remote_tip() {
    let f = Fixture::new();
    git(&f.client, &["switch", "-c", "feat/local"]);
    f.local();
    git(&f.client, &["switch", "main"]);
    let old_tip = commit(&f.seed, "old_tail", "retired upstream work");
    f.publish();
    f.run(false, 0, "fast_forwarded");
    let new = f.rewrite();
    f.run(false, 0, "realigned");
    let path = f.client.join(".git/gitfacet/rewrites.json");
    let ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(ledger.as_array().unwrap().len(), 2);
    assert_eq!(ledger[0]["old_remote"], f.old);
    assert_eq!(ledger[0]["new_remote"], old_tip);
    assert_eq!(ledger[1]["remote_branch"], "refs/heads/main");
    assert_eq!(ledger[1]["old_remote"], old_tip);
    assert_eq!(ledger[1]["new_remote"], new);
    assert_eq!(ledger[1]["binding"], ledger[0]["binding"]);
    assert_eq!(ledger[1]["binding"].as_str().unwrap().len(), 64);
    assert!(ledger[1]["timestamp"].is_number());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Keep only the rewrite, proving the fork by merge-base with its old tip.
    fs::write(&path, json!([ledger[1]]).to_string()).unwrap();
    git(&f.client, &["reflog", "expire", "--expire=now", "--all"]);
    git(&f.client, &["switch", "feat/local"]);
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], f.old);
    assert_eq!(result["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_local_only(&f);
}

#[test]
fn local_only_rewind_excludes_retired_commits_even_when_new_tip_is_an_ancestor() {
    let f = Fixture::new();
    commit(&f.seed, "second", "retired edit");
    let retired = f.publish();
    f.run(false, 0, "fast_forwarded");
    git(&f.client, &["switch", "-c", "feat/local"]);
    f.local();
    git(&f.seed, &["reset", "--hard", &f.old]);
    f.publish();
    let result = f.run(false, 0, "rebased");
    assert_eq!(result["old_remote"], retired);
    assert_eq!(result["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), f.old);
    assert_eq!(git(&f.client, &["show", "HEAD:second"]), "another");
}

#[test]
fn local_only_quarantines_denied_missing_and_conflicting_edits() {
    for reason in ["denied", "missing", "conflict"] {
        let f = Fixture::new();
        git(&f.client, &["switch", "-c", "feat/local"]);
        let head = f.local();
        git(&f.seed, &["checkout", "--orphan", "new"]);
        match reason {
            "missing" => {
                git(&f.seed, &["rm", "-f", "file"]);
            }
            "conflict" => {
                fs::write(f.seed.join("file"), "remote edit").unwrap();
            }
            _ => f.gateway.deny.store(true, SeqCst),
        }
        commit(&f.seed, "remote", "rewritten");
        f.publish();
        let result = f.run(true, 4, "quarantined");
        let reference = result["quarantine_ref"].as_str().unwrap();
        assert_eq!(git(&f.client, &["rev-parse", reference]), head);
        assert_eq!(result["purge"], "skipped");
        assert_eq!(
            f.gateway.checks.lock().unwrap().len(),
            usize::from(reason != "missing")
        );
        assert_eq!(f.run(false, 4, "quarantined")["quarantine_ref"], reference);
        f.assert_clean(&head);
        assert_local_only(&f);
    }
}

#[test]
fn local_only_orphans_and_merged_work_fail_without_replay() {
    for orphan in [true, false] {
        let f = Fixture::new();
        if orphan {
            git(&f.client, &["switch", "--orphan", "feat/local"]);
            f.local();
        } else {
            git(&f.client, &["switch", "-c", "side"]);
            f.local();
            git(&f.client, &["switch", "-c", "feat/local", "main"]);
            commit(&f.client, "second", "local second");
            git(&f.client, &["merge", "--no-edit", "side"]);
        }
        let head = git(&f.client, &["rev-parse", "HEAD"]);
        f.rewrite();
        assert_eq!(f.run(true, 5, "base_unknown")["purge"], "skipped");
        assert!(f.gateway.checks.lock().unwrap().is_empty());
        f.assert_clean(&head);
    }
}

#[test]
fn all_syncs_default_then_tracked_then_local_without_switching_checkout() {
    let (f, _) = feature_checkout();
    git(&f.client, &["branch", "-m", "feat/pushed"]);
    f.local();
    git(&f.client, &["switch", "-c", "feat/local", "main"]);
    commit(&f.client, "second", "local only");
    let new_feature = rewrite_both(&f, false);
    let new_main = git(&f.seed, &["rev-parse", "HEAD^"]);
    let result = run_all(&f, false, 0);
    assert_eq!(result["status"], "ok");
    assert_eq!(result["purge"], "not_requested");
    let rows = &result["branches"];
    assert_eq!(rows.as_array().unwrap().len(), 3);
    for (i, (name, kind, base, count)) in [
        ("main", "tracked", &new_main, 0),
        ("feat/pushed", "tracked", &new_feature, 1),
        ("feat/local", "local_only", &new_main, 1),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(rows[i]["branch"], name);
        assert_eq!(rows[i]["kind"], kind);
        assert_eq!(rows[i]["exit"], 0);
        assert_eq!(rows[i]["transition"], "rewrite");
        assert_eq!(rows[i]["new_remote"], *base);
        assert_eq!(rows[i]["replayed"], count);
        assert_eq!(
            git(&f.client, &["rev-parse", &format!("{name}~{count}")]),
            *base
        );
    }
    assert_eq!(git(&f.client, &["branch", "--show-current"]), "feat/local");
    assert_eq!(git(&f.client, &["show", "feat/pushed:file"]), "local edit");
    assert_eq!(git(&f.client, &["show", "HEAD:second"]), "local only");
    assert_eq!(git(&f.client, &["show", "HEAD:file"]), "base");
    assert_local_only(&f);
    f.assert_clean(&git(&f.client, &["rev-parse", "HEAD"]));
}

#[test]
fn all_skips_linked_worktree_and_continues_other_branches() {
    let f = Fixture::new();
    let linked = f.root.join("linked tree");
    git(
        &f.client,
        &[
            "worktree",
            "add",
            "-b",
            "feat/busy",
            linked.to_str().unwrap(),
        ],
    );
    fs::write(linked.join("file"), "unsaved work").unwrap();
    git(&f.client, &["branch", "feat/free"]);
    let new = f.rewrite();
    let result = run_all(&f, true, 2);
    assert_eq!(result["purge"], "skipped");
    assert_eq!(result["branches"][1]["branch"], "feat/busy");
    assert_eq!(result["branches"][1]["status"], "skipped_worktree");
    assert_eq!(result["branches"][1]["action"], "sync_in_worktree");
    assert_eq!(result["branches"][2]["exit"], 0);
    assert_eq!(git(&f.client, &["rev-parse", "feat/free"]), new);
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), f.old);
    assert_eq!(
        fs::read_to_string(linked.join("file")).unwrap(),
        "unsaved work"
    );
    git(
        &f.client,
        &["worktree", "remove", "--force", linked.to_str().unwrap()],
    );
    f.assert_clean(&new);
}

#[test]
fn all_quarantine_retains_evidence_skips_purge_and_continues() {
    let f = Fixture::new();
    git(&f.client, &["switch", "-c", "feat/denied"]);
    let head = f.local();
    git(&f.client, &["switch", "main"]);
    git(&f.client, &["branch", "feat/free"]);
    git(&f.seed, &["checkout", "--orphan", "new"]);
    git(&f.seed, &["rm", "-f", "file"]);
    commit(&f.seed, "remote", "rewritten");
    let new = f.publish();
    let result = run_all(&f, true, 4);
    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["purge"], "skipped");
    let row = &result["branches"][1];
    assert_eq!(row["branch"], "feat/denied");
    assert_eq!(row["status"], "quarantined");
    assert_eq!(row["action"], "review_local");
    assert_eq!(row["exit"], 4);
    assert_eq!(
        git(
            &f.client,
            &["rev-parse", row["quarantine_ref"].as_str().unwrap()]
        ),
        head
    );
    assert_eq!(git(&f.client, &["rev-parse", "feat/denied"]), head);
    assert_eq!(git(&f.client, &["rev-parse", "feat/free"]), new);
    assert!(!git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).is_empty());
    f.assert_clean(&new);
}

#[test]
fn all_requires_clean_checkout_then_purges_only_after_complete_success() {
    let f = Fixture::new();
    git(&f.client, &["branch", "feat/local"]);
    let new = f.rewrite();
    fs::write(f.client.join("untracked"), "work").unwrap();
    let mut dirty_cmd = f.command();
    dirty_cmd.args(["--all", "--no-autostash", "--purge-local"]);
    let dirty_output = dirty_cmd.output().unwrap();
    assert_eq!(dirty_output.status.code(), Some(3));
    let dirty: Value = serde_json::from_slice(&dirty_output.stdout).unwrap();
    assert_eq!(dirty["status"], "dirty");
    assert_eq!(dirty["branches"], json!([]));
    assert_eq!(dirty["purge"], "skipped");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    fs::remove_file(f.client.join("untracked")).unwrap();
    assert_eq!(run_all(&f, true, 0)["purge"], "completed");
    assert!(git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).is_empty());
    f.assert_clean(&new);
    assert_local_only(&f);
    run_all(&f, false, 0);
}

#[test]
fn fallback_main_fast_forward_and_non_main_default_are_both_supported() {
    for default in ["main", "trunk"] {
        let f = Fixture::new();
        git(&f.client, &["switch", "-c", "feat/local"]);
        f.local();
        commit(&f.seed, "remote", "advanced");
        let new = if default == "main" {
            git(
                &f.client,
                &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
            );
            f.publish()
        } else {
            git(
                &f.client,
                &["update-ref", "refs/remotes/origin/trunk", &f.old],
            );
            git(
                &f.client,
                &[
                    "symbolic-ref",
                    "refs/remotes/origin/HEAD",
                    "refs/remotes/origin/trunk",
                ],
            );
            git(&f.seed, &["push", "../upstream.git", "HEAD:trunk"]);
            git(&f.seed, &["rev-parse", "HEAD"])
        };
        let row = f.run(false, 0, "rebased");
        assert_eq!(row["transition"], "fast_forward");
        assert_eq!(row["replayed"], 1);
        assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
        assert_local_only(&f);
    }
}

#[test]
fn all_uses_highest_exit_and_does_not_treat_partial_upstreams_as_local() {
    let f = Fixture::new();
    git(&f.client, &["branch", "invalid"]);
    git(&f.client, &["config", "branch.invalid.remote", "origin"]);
    git(&f.client, &["switch", "--orphan", "unknown"]);
    let head = f.local();
    git(&f.client, &["switch", "main"]);
    let new = f.rewrite();
    let result = run_all(&f, true, 5);
    assert_eq!(result["branches"][1]["exit"], 2);
    assert_eq!(result["branches"][2]["exit"], 5);
    assert_eq!(result["purge"], "skipped");
    assert_eq!(git(&f.client, &["rev-parse", "unknown"]), head);
    assert_eq!(git(&f.client, &["rev-parse", "invalid"]), f.old);
    f.assert_clean(&new);
}

#[test]
fn unrelated_ledger_binding_cannot_supply_a_fork_after_reflog_expiry() {
    let f = Fixture::new();
    git(&f.client, &["switch", "-c", "feat/local"]);
    let head = f.local();
    git(&f.client, &["switch", "main"]);
    f.rewrite();
    f.run(false, 0, "realigned");
    let path = f.client.join(".git/gitfacet/rewrites.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ledger[0]["binding"] = json!("f".repeat(64));
    fs::write(&path, ledger.to_string()).unwrap();
    git(&f.client, &["reflog", "expire", "--expire=now", "--all"]);
    git(&f.client, &["switch", "feat/local"]);
    f.run(false, 5, "base_unknown");
    f.assert_clean(&head);
}

#[test]
fn human_summaries_and_quarantine_commands_are_actionable() {
    let f = Fixture::new();
    let run = |extra: &[&str]| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_gfct"));
        cmd.current_dir(&f.client)
            .envs(
                f.command()
                    .get_envs()
                    .filter_map(|(k, v)| v.map(|v| (k, v))),
            )
            .arg("sync")
            .args(extra);
        let output = cmd.output().unwrap();
        (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    assert_eq!(run(&[]).0.trim(), "✓ main — unchanged");
    git(&f.client, &["switch", "-c", "feat/local"]);
    // Touch a file that disappears on the rewritten remote tip so default
    // all-mode sync aligns main and quarantines feat/local with actionable guidance.
    commit(&f.client, "vanished", "local work on soon-removed file");
    f.rewrite();
    let (summary, advice) = run(&[]);
    assert!(summary.contains("✓ main"), "summary={summary}");
    let reference = git(
        &f.client,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/gitfacet/quarantine",
        ],
    );
    assert!(!reference.is_empty(), "expected quarantine ref");
    assert!(
        summary.contains(&format!("! feat/local — quarantined ({reference})")),
        "summary={summary}"
    );
    assert!(
        advice.contains(&format!("git log {}..{reference}", f.old)),
        "advice={advice}"
    );
    assert!(
        advice.contains(&format!("git branch private-review {reference}")),
        "advice={advice}"
    );
    // Repeated run in --all alias mode returns the same actionable quarantine guidance.
    let (summary, advice) = run(&["--all"]);
    assert!(summary.contains("✓ main"));
    assert!(summary.contains(&format!("! feat/local — quarantined ({reference})")));
    assert!(advice.contains(&format!("git branch private-review {reference}")));
}

fn paused_batch(f: &Fixture) -> std::process::Child {
    use std::time::{Duration, Instant};
    f.gateway.pause.store(true, SeqCst);
    let mut child = f
        .command()
        .arg("--all")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    while f.gateway.checks.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline && child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    child
}

#[test]
fn interrupted_detached_replay_resumes_and_preserves_the_current_checkout() {
    let f = Fixture::new();
    git(&f.client, &["switch", "-c", "feat/local"]);
    let old = f.local();
    git(&f.client, &["switch", "main"]);
    let new = f.rewrite();
    let mut child = paused_batch(&f);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD"]), new);
    assert_eq!(git(&f.client, &["rev-parse", "feat/local"]), old);
    assert!(f.client.join(".git/gfct-sync/replay").is_dir());
    run_all(&f, true, 7);
    child.kill().unwrap();
    child.wait().unwrap();
    f.gateway.pause.store(false, SeqCst);
    let resumed = run_all(&f, false, 0);
    assert_eq!(resumed["branches"][0]["branch"], "main");
    assert_eq!(git(&f.client, &["rev-parse", "feat/local^"]), new);
    assert_eq!(git(&f.client, &["show", "feat/local:file"]), "local edit");
    assert_eq!(git(&f.client, &["branch", "--show-current"]), "main");
    f.assert_clean(&new);
}

#[test]
fn all_rechecks_linked_checkout_and_branch_tip_before_publication() {
    for linked in [true, false] {
        let f = Fixture::new();
        git(&f.client, &["switch", "-c", "feat/local"]);
        let old = f.local();
        git(&f.client, &["switch", "main"]);
        let new = f.rewrite();
        let child = paused_batch(&f);
        let tree = f.root.join("late-checkout");
        if linked {
            git(
                &f.client,
                &["worktree", "add", tree.to_str().unwrap(), "feat/local"],
            );
        } else {
            git(
                &f.client,
                &["update-ref", "refs/heads/feat/local", &f.old, &old],
            );
        }
        f.gateway.pause.store(false, SeqCst);
        let output = child.wait_with_output().unwrap();
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        let status = &result["branches"][1]["status"];
        if linked {
            if status == "skipped_worktree" {
                assert_eq!(git(&tree, &["rev-parse", "HEAD"]), old);
            } else {
                assert_eq!(status, "rebased");
            }
            if status == "skipped_worktree" {
                assert!(git(&tree, &["status", "--porcelain"]).is_empty());
            }
            git(
                &f.client,
                &["worktree", "remove", "--force", tree.to_str().unwrap()],
            );
        } else {
            assert_eq!(status, "retry_later");
            assert_eq!(git(&f.client, &["rev-parse", "feat/local"]), f.old);
        }
        f.assert_clean(&new);
    }
}

#[test]
fn criss_cross_fork_with_two_merge_bases_is_never_replayed() {
    let f = Fixture::new();
    git(&f.client, &["switch", "-c", "feat/local"]);
    let a = f.local();
    git(&f.client, &["switch", "-c", "side", "main"]);
    let b = commit(&f.client, "second", "side edit");
    git(&f.client, &["merge", "--no-edit", &a]);
    let remote = git(&f.client, &["rev-parse", "HEAD"]);
    git(&f.client, &["push", "../upstream.git", "HEAD:main"]);
    git(&f.client, &["switch", "feat/local"]);
    git(&f.client, &["merge", "--no-edit", &b]);
    let head = git(&f.client, &["rev-parse", "HEAD"]);
    assert_eq!(
        git(&f.client, &["merge-base", "--all", &head, &remote])
            .lines()
            .count(),
        2
    );
    let result = f.run(false, 5, "base_unknown");
    assert!(result["transition"].is_null());
    assert!(f.gateway.checks.lock().unwrap().is_empty());
    f.assert_clean(&head);
}
