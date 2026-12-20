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
    f.run(false, 3, "dirty");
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
