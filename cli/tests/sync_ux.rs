//! Integration tests for default multi-branch sync, verified autostash,
//! stacked local-only branches, clean linked worktrees, active-operation and
//! shallow guidance, and targeted local purge.
#[allow(dead_code)]
#[path = "sync/fixture.rs"]
mod fixture;

use fixture::{commit, git, Fixture};
use serde_json::{json, Value};
use std::fs;
use std::process::Command;
use std::sync::atomic::Ordering::SeqCst;

fn sync_raw(f: &Fixture, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gfct"));
    cmd.current_dir(&f.client)
        .envs(
            f.command()
                .get_envs()
                .filter_map(|(k, v)| v.map(|v| (k, v))),
        )
        .arg("sync")
        .args(args);
    let output = cmd.output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn sync_json(f: &Fixture, args: &[&str], expected_exit: i32) -> Value {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let (code, stdout, stderr) = sync_raw(f, &full);
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert_eq!(code, expected_exit, "stdout={stdout}");
    assert_eq!(stdout.lines().count(), 1, "stdout={stdout}");
    assert!(
        !stdout.contains(f.root.to_str().unwrap()),
        "JSON leaked local path: {stdout}"
    );
    assert!(
        !stdout.contains("user@test") && !stdout.contains("sensitive diagnostic"),
        "JSON leaked identity or server text: {stdout}"
    );
    serde_json::from_str(&stdout).unwrap()
}

fn branch<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["branch"] == name)
        .unwrap_or_else(|| panic!("missing branch {name} in {report}"))
}

#[test]
fn autostash_restores_staged_unstaged_and_untracked_across_rewrite_and_no_autostash_refuses() {
    let f = Fixture::new();
    f.local();
    let new = f.rewrite();

    // Prepare staged, unstaged, and untracked changes simultaneously.
    fs::write(f.client.join("second"), "staged change\n").unwrap();
    git(&f.client, &["add", "second"]);
    fs::write(f.client.join("second"), "staged change\nunstaged tail\n").unwrap();
    fs::write(f.client.join("untracked.txt"), "brand new local note\n").unwrap();

    // --no-autostash must refuse before fetch and leave no stash behind.
    let refused = sync_json(&f, &["--no-autostash"], 3);
    assert_eq!(refused["status"], "dirty");
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    assert!(
        Command::new("git")
            .current_dir(&f.client)
            .args(["rev-parse", "--verify", "refs/stash"])
            .output()
            .unwrap()
            .status
            .code()
            != Some(0)
    );

    // Default sync stashes all three kinds of work, replays the local commit
    // onto the rewritten tip, restores staged + unstaged + untracked cleanly,
    // and drops its exact stash entry.
    let ok = sync_json(&f, &[], 0);
    assert_eq!(ok["mode"], "all");
    assert_eq!(ok["status"], "ok");
    assert_eq!(branch(&ok, "main")["transition"], "rewrite");
    assert_eq!(branch(&ok, "main")["replayed"], 1);
    assert_eq!(git(&f.client, &["rev-parse", "HEAD^"]), new);
    assert_eq!(git(&f.client, &["show", "HEAD:file"]), "local edit");
    assert_eq!(git(&f.client, &["show", ":second"]), "staged change");
    assert_eq!(
        fs::read_to_string(f.client.join("second")).unwrap(),
        "staged change\nunstaged tail\n"
    );
    assert_eq!(
        fs::read_to_string(f.client.join("untracked.txt")).unwrap(),
        "brand new local note\n"
    );
    assert!(
        Command::new("git")
            .current_dir(&f.client)
            .args(["rev-parse", "--verify", "refs/stash"])
            .output()
            .unwrap()
            .status
            .code()
            != Some(0)
    );

    // Repeating sync when unchanged also cleanly restores dirty changes.
    let unchanged = sync_json(&f, &[], 0);
    assert_eq!(branch(&unchanged, "main")["status"], "ahead");
    assert_eq!(
        fs::read_to_string(f.client.join("untracked.txt")).unwrap(),
        "brand new local note\n"
    );
}

#[test]
fn autostash_conflict_on_removed_file_leaves_checkout_clean_and_preserves_stash() {
    let f = Fixture::new();
    // Seed a file that disappears on the rewritten remote tip (simulating a
    // revoked path that the user also edited without committing).
    commit(&f.seed, "revoked.txt", "before revoke\n");
    let old_with_revoked = f.publish();
    git(
        &f.client,
        &[
            "fetch",
            "../upstream.git",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    git(&f.client, &["reset", "--hard", &old_with_revoked]);

    // Rewrite upstream without `revoked.txt`.
    let new = {
        git(&f.seed, &["checkout", "--orphan", "replacement-no-revoked"]);
        fs::remove_file(f.seed.join("revoked.txt")).unwrap();
        commit(&f.seed, "remote", "replacement without revoked");
        f.publish()
    };

    // Uncommitted local edit on the removed file causes a modify/delete conflict.
    fs::write(f.client.join("revoked.txt"), "local uncommitted edit\n").unwrap();

    let (code, _stdout, stderr) = sync_raw(&f, &[]);
    assert_eq!(code, 3, "stderr={stderr}");
    assert!(
        stderr.contains("git stash show -p") && stderr.contains("git stash pop"),
        "stderr={stderr}"
    );
    // Main checkout must remain clean at the new rewritten tip, with the exact
    // stash preserved in refs/stash.
    f.assert_clean(&new);
    let stash = git(&f.client, &["rev-parse", "--verify", "refs/stash"]);
    assert_eq!(stash.len(), 40);

    // JSON mode reports exit 3, dirty, action: apply_stash.
    git(&f.client, &["reset", "--hard", &old_with_revoked]);
    git(
        &f.client,
        &["update-ref", "refs/remotes/origin/main", &old_with_revoked],
    );
    fs::write(f.client.join("revoked.txt"), "another local edit\n").unwrap();
    let json = sync_json(&f, &["--current"], 3);
    assert_eq!(json["status"], "dirty");
    assert_eq!(json["action"], "apply_stash");
    f.assert_clean(&new);
}

#[test]
fn active_git_operations_and_shallow_clones_print_targeted_guidance_before_stashing() {
    let f = Fixture::new();
    fs::write(f.client.join("untracked.txt"), "keep untouched\n").unwrap();

    for (marker, dir, expected) in [
        ("rebase-merge", true, "git rebase --abort && gfct sync"),
        ("MERGE_HEAD", false, "git merge --abort && gfct sync"),
        (
            "CHERRY_PICK_HEAD",
            false,
            "git cherry-pick --abort && gfct sync",
        ),
        ("REVERT_HEAD", false, "git revert --abort && gfct sync"),
    ] {
        let path = f.client.join(".git").join(marker);
        if dir {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, &f.old).unwrap();
        }
        let (code, _stdout, stderr) = sync_raw(&f, &[]);
        assert_eq!(code, 3, "marker={marker} stderr={stderr}");
        assert!(
            stderr.contains(expected),
            "marker={marker} expected={expected} stderr={stderr}"
        );
        if dir {
            fs::remove_dir(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
    }
    assert_eq!(f.gateway.fetches.load(SeqCst), 0);
    assert!(f.client.join("untracked.txt").exists());
    fs::remove_file(f.client.join("untracked.txt")).unwrap();

    // Shallow clone gets targeted guidance on exit 2.
    fs::write(f.client.join(".git/shallow"), format!("{}\n", f.old)).unwrap();
    let (code, _stdout, stderr) = sync_raw(&f, &[]);
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(
        stderr.contains("git fetch --unshallow && gfct sync"),
        "stderr={stderr}"
    );
}

#[test]
fn divergent_additions_and_renames_replay_on_tracked_and_stacked_branches() {
    for name in ["main", "feat/child"] {
        let f = Fixture::new();
        fs::create_dir(f.seed.join("work")).unwrap();
        commit(&f.seed, "work/base", "visible");
        f.publish();
        f.run(false, 0, "fast_forwarded");
        f.gateway.checks.lock().unwrap().clear();
        let (source, content) = if name == "main" {
            ("file", "base")
        } else {
            // The child can rename a file created by its replayed parent
            // even though the published tip does not contain that source.
            commit(&f.client, "parent-file", "parent work");
            git(&f.client, &["switch", "-c", name]);
            ("parent-file", "parent work")
        };

        commit(&f.client, "work/new", "first version");
        commit(&f.client, "work/new", "second version");
        fs::create_dir_all(f.client.join("work/new-dir/deep")).unwrap();
        commit(&f.client, "work/new-dir/deep/note", "nested content");
        git(&f.client, &["mv", source, "renamed"]);
        git(&f.client, &["commit", "-m", "rename file"]);
        let metadata = || git(&f.client, &["log", "-4", "--format=%an %ae %aI %B"]);
        let original = metadata();
        commit(&f.seed, "second", "remote edit");
        let new = f.publish();

        let report = sync_json(&f, &[], 0);
        let row = branch(&report, name);
        assert_eq!(row["status"], "rebased");
        assert_eq!(row["replayed"], 4);
        assert!(row["quarantine_ref"].is_null());
        let base = if name == "main" {
            new.clone()
        } else {
            assert_eq!(git(&f.client, &["rev-parse", "main^"]), new);
            git(&f.client, &["rev-parse", "main"])
        };
        assert_eq!(git(&f.client, &["rev-parse", "HEAD~4"]), base);
        assert_eq!(metadata(), original);
        assert_eq!(
            git(&f.client, &["show", "HEAD~3:work/new"]),
            "first version"
        );
        assert_eq!(git(&f.client, &["show", "HEAD:work/new"]), "second version");
        assert_eq!(
            git(&f.client, &["show", "HEAD:work/new-dir/deep/note"]),
            "nested content"
        );
        assert_eq!(
            fs::read(f.client.join("renamed")).unwrap(),
            content.as_bytes()
        );
        assert!(!f.client.join(source).exists());
        assert_eq!(git(&f.client, &["show", "HEAD:second"]), "remote edit");
        f.assert_clean(&git(&f.client, &["rev-parse", "HEAD"]));
        let checks = f.gateway.checks.lock().unwrap();
        assert!(checks.iter().all(|request| request["tip"] == new));
        let expected = [
            json!(["work/new"]),
            json!(["work/new"]),
            json!(["work/new-dir/deep/note"]),
            json!([source, "renamed"]),
        ];
        let paths: Vec<_> = checks
            .iter()
            .filter(|r| r["paths"] != json!(["parent-file"]))
            .map(|r| &r["paths"])
            .collect();
        assert_eq!(paths, expected.iter().chain(&expected).collect::<Vec<_>>());
    }
}

#[test]
fn divergent_quarantines_distinguish_collisions_denials_policy_and_missing_sources() {
    for name in ["main", "feat/child"] {
        for (path, reason) in [
            ("collision", "replay_conflict"),
            ("identical", "replay_conflict"),
            ("denied", "replay_not_eligible"),
            (".permissions", "unsupported_change"),
            ("file", "unavailable_path"),
            ("destination", "unavailable_path"),
        ] {
            let f = Fixture::new();
            if name != "main" {
                git(&f.client, &["switch", "-c", name]);
            }
            if path == "destination" {
                git(&f.client, &["mv", "file", path]);
            }
            let head = commit(&f.client, path, "local bytes");
            match path {
                "collision" => {
                    commit(&f.seed, path, "remote bytes");
                }
                "identical" => {
                    // Keep the two commits distinct even with identical file contents.
                    fs::write(f.seed.join("second"), "remote edit").unwrap();
                    commit(&f.seed, path, "local bytes");
                }
                _ => {
                    if matches!(path, "file" | "destination") {
                        git(&f.seed, &["rm", "file"]);
                    }
                    if path == "destination" {
                        // The collision sorts before the missing rename source.
                        fs::write(f.seed.join(path), "remote bytes").unwrap();
                    }
                    commit(&f.seed, "second", "remote edit");
                }
            }
            f.publish();
            // The same opaque false covers a read-only parent and a v1
            // gateway that only supports existing paths.
            f.gateway.deny.store(path == "denied", SeqCst);
            let report = sync_json(&f, &[], 4);
            let row = branch(&report, name);
            assert_eq!(row["status"], "quarantined");
            let reference = row["quarantine_ref"].as_str().unwrap();
            assert_eq!(git(&f.client, &["rev-parse", reference]), head);
            let id = reference.rsplit('/').next().unwrap();
            let manifest: Value = serde_json::from_slice(
                &fs::read(f.client.join(format!(".git/gitfacet/quarantine/{id}.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(manifest["reason"], reason, "{name} {path}");
            f.assert_clean(&head);
            let checks = f.gateway.checks.lock().unwrap();
            let submitted = checks
                .iter()
                .filter(|req| req["paths"] != json!([]))
                .map(|req| req["paths"].clone())
                .collect::<Vec<_>>();
            if path == "denied" {
                assert_eq!(submitted, [json!([path])]);
            } else {
                assert!(submitted.is_empty(), "{submitted:?}");
            }
        }
    }
}

#[test]
fn stacked_local_branches_replay_only_suffix_with_published_tip_and_skip_failed_parent() {
    let f = Fixture::new();
    // Seed a third existing file so main, feat/a and feat/b each modify a distinct visible file.
    commit(&f.seed, "third", "third base\n");
    let base = f.publish();
    git(
        &f.client,
        &[
            "fetch",
            "../upstream.git",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    git(&f.client, &["reset", "--hard", &base]);

    // main has 1 local commit, feat/a stacks on main, feat/b stacks on feat/a.
    commit(&f.client, "file", "main local edit\n");
    git(&f.client, &["switch", "-c", "feat/a"]);
    commit(&f.client, "second", "feat a edit\n");
    git(&f.client, &["switch", "-c", "feat/b"]);
    commit(&f.client, "third", "feat b edit\n");

    // Also add a quarantined parent branch + its stacked child to prove skipped_parent.
    git(&f.client, &["switch", "main"]);
    git(&f.client, &["switch", "-c", "feat/bad"]);
    commit(&f.client, ".permissions", "policy changes require review\n");
    git(&f.client, &["switch", "-c", "feat/bad-child"]);
    let bad_child_before = commit(&f.client, "third", "child of bad\n");

    git(&f.client, &["switch", "main"]);
    let new = f.rewrite();

    let report = sync_json(&f, &[], 4);
    assert_eq!(report["mode"], "all");
    assert_eq!(report["status"], "incomplete");
    assert_eq!(branch(&report, "main")["exit"], 0);
    assert_eq!(branch(&report, "main")["replayed"], 1);
    assert_eq!(branch(&report, "feat/a")["exit"], 0);
    assert_eq!(branch(&report, "feat/a")["replayed"], 1);
    assert_eq!(branch(&report, "feat/b")["exit"], 0);
    assert_eq!(branch(&report, "feat/b")["replayed"], 1);
    assert_eq!(branch(&report, "feat/bad")["status"], "quarantined");
    assert_eq!(branch(&report, "feat/bad")["exit"], 4);
    assert_eq!(
        branch(&report, "feat/bad-child")["status"],
        "skipped_parent"
    );
    assert_eq!(branch(&report, "feat/bad-child")["exit"], 2);
    assert_eq!(branch(&report, "feat/bad-child")["action"], "fix_parent");

    // Exact linear chain without duplicate commits: new -> main -> feat/a -> feat/b.
    let main_tip = git(&f.client, &["rev-parse", "main"]);
    let a_tip = git(&f.client, &["rev-parse", "feat/a"]);
    let b_tip = git(&f.client, &["rev-parse", "feat/b"]);
    assert_eq!(git(&f.client, &["rev-parse", "main^"]), new);
    assert_eq!(git(&f.client, &["rev-parse", "feat/a^"]), main_tip);
    assert_eq!(git(&f.client, &["rev-parse", "feat/b^"]), a_tip);
    assert_eq!(git(&f.client, &["show", "feat/b:third"]), "feat b edit");
    assert_eq!(
        git(&f.client, &["rev-parse", "feat/bad-child"]),
        bad_child_before
    );
    assert_ne!(b_tip, a_tip);

    // Every replay-check request must carry ONLY the published server tip `new`,
    // never a local replayed commit OID like `main_tip` or `a_tip`.
    let checks = f.gateway.checks.lock().unwrap();
    assert!(!checks.is_empty());
    for req in checks.iter() {
        assert_eq!(
            req["tip"], new,
            "replay-check received unpublished tip: {req}"
        );
    }
}

#[test]
fn clean_linked_worktree_syncs_in_place_and_dirty_linked_worktree_skips_without_json_path_leak() {
    let f = Fixture::new();
    let clean_wt = f.root.join("wt-clean");
    let dirty_wt = f.root.join("wt-dirty");

    git(
        &f.client,
        &[
            "worktree",
            "add",
            "-b",
            "feat/clean",
            clean_wt.to_str().unwrap(),
            "main",
        ],
    );
    commit(&clean_wt, "file", "clean worktree edit\n");

    git(
        &f.client,
        &[
            "worktree",
            "add",
            "-b",
            "feat/dirty",
            dirty_wt.to_str().unwrap(),
            "main",
        ],
    );
    commit(&dirty_wt, "second", "dirty worktree commit\n");
    fs::write(dirty_wt.join("untracked"), "dirty file\n").unwrap();

    let new = f.rewrite();

    // JSON mode syncs feat/clean in place and skips feat/dirty without leaking any path.
    let report = sync_json(&f, &[], 2);
    assert_eq!(branch(&report, "main")["exit"], 0);
    assert_eq!(branch(&report, "feat/clean")["exit"], 0);
    assert_eq!(branch(&report, "feat/clean")["replayed"], 1);
    assert_eq!(branch(&report, "feat/dirty")["status"], "skipped_worktree");
    assert_eq!(branch(&report, "feat/dirty")["exit"], 2);
    assert_eq!(branch(&report, "feat/dirty")["action"], "sync_in_worktree");
    assert_eq!(git(&clean_wt, &["rev-parse", "HEAD^"]), new);
    assert_eq!(
        fs::read_to_string(clean_wt.join("file")).unwrap(),
        "clean worktree edit\n"
    );

    // Human mode prints actionable `cd <path> && gfct sync` for the dirty worktree.
    let (code, _stdout, stderr) = sync_raw(&f, &[]);
    assert_eq!(code, 2, "stderr={stderr}");
    assert!(
        stderr.contains(&format!("cd {} && gfct sync", dirty_wt.display())),
        "stderr={stderr}"
    );
}

#[test]
fn targeted_purge_preserves_user_stash_and_unrelated_reflogs_while_enforcing_safety_guards() {
    let f = Fixture::new();
    // Create an unrelated user branch with an aged (>30d) unreachable reflog
    // entry so `git gc --prune=now` would expire it if gc.reflogExpireUnreachable
    // were not disabled.
    git(&f.client, &["switch", "-c", "user/notes"]);
    commit(&f.client, "file", "user note v1\n");
    let user_v1 = git(&f.client, &["rev-parse", "HEAD"]);
    let aged_env = [("GIT_COMMITTER_DATE", "2020-01-01T00:00:00Z")];
    let aged_commit = {
        fs::write(f.client.join("file"), "user note aged v2\n").unwrap();
        git(&f.client, &["add", "-A"]);
        let out = Command::new("git")
            .current_dir(&f.client)
            .args(["commit", "-qm", "aged user note"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .envs(aged_env)
            .output()
            .unwrap();
        assert!(out.status.success());
        git(&f.client, &["rev-parse", "HEAD"])
    };
    let out = Command::new("git")
        .current_dir(&f.client)
        .args(["reset", "--hard", &user_v1])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .envs(aged_env)
        .output()
        .unwrap();
    assert!(out.status.success());
    git(&f.client, &["switch", "main"]);
    let user_reflog_before = git(&f.client, &["reflog", "show", "refs/heads/user/notes"]);
    assert!(user_reflog_before.contains(&aged_commit[..7]));

    // Create an unrelated user stash entry.
    fs::write(f.client.join("second"), "user stashed draft\n").unwrap();
    git(&f.client, &["stash", "push", "-m", "user-draft"]);
    let user_stash = git(&f.client, &["rev-parse", "refs/stash"]);

    // Rewrite main and run --current --purge-local so only `main` + `origin/main` + `HEAD`
    // are synchronized and purged, leaving `user/notes`'s reflog and `refs/stash` untouched!
    let new = f.rewrite();
    let result = sync_json(&f, &["--current", "--purge-local"], 0);
    assert_eq!(result["status"], "realigned");
    assert_eq!(result["purge"], "completed");
    assert_eq!(git(&f.client, &["rev-parse", "HEAD"]), new);

    // Backup refs were released.
    assert!(git(&f.client, &["for-each-ref", "refs/gitfacet/backup"]).is_empty());
    // User stash survived intact!
    assert_eq!(git(&f.client, &["rev-parse", "refs/stash"]), user_stash);
    // Unrelated branch reflog survived intact!
    assert_eq!(
        git(&f.client, &["reflog", "show", "refs/heads/user/notes"]),
        user_reflog_before
    );

    // Dirty tree + --purge-local must refuse purge with exit 9 (never silently skip).
    fs::write(f.client.join("second"), "dirty prevents purge\n").unwrap();
    let dirty_purge = sync_json(&f, &["--current", "--purge-local"], 9);
    assert_eq!(dirty_purge["status"], "purge_incomplete");
    assert_eq!(dirty_purge["purge"], "skipped");
    // Dirty work was still cleanly restored!
    assert_eq!(
        fs::read_to_string(f.client.join("second")).unwrap(),
        "dirty prevents purge\n"
    );
}
