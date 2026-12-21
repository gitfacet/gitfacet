//! Read-only rewrite evidence shared by the pre-rebase hook and status.
use super::*;
use std::collections::{BTreeSet, HashSet};
use std::process::ExitCode;

const ORIGIN: &str = "refs/remotes/origin/";

pub fn run(upstream: Option<&str>, branch: Option<&str>) -> ExitCode {
    if std::env::var("GITFACET_ALLOW_RAW_REBASE").as_deref() == Ok("1")
        || !upstream.is_some_and(|upstream| should_block(upstream, branch).unwrap_or(false))
    {
        return ExitCode::SUCCESS;
    }
    eprintln!("gitfacet: remote history was rewritten (permissions changed).\nRebase stopped before touching your files.\nRun: gfct sync");
    ExitCode::FAILURE
}

pub(super) fn commit(root: &Path, rev: &str) -> Result<String> {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )
}

pub(super) fn gateway(root: &Path) -> Option<crate::store::HostEntry> {
    let url = git(root, &["remote", "get-url", "origin"]).ok()?;
    let key = origin(&url).ok()?;
    Store::inspect().ok()?.hosts.remove(&key)
}

fn should_block(upstream: &str, branch: Option<&str>) -> Result<bool> {
    let Ok(repo) = Repo::open() else {
        return Ok(false);
    };
    let root = &repo.root;
    if git(root, &["rev-parse", "--is-shallow-repository"])? != "false"
        || (git(root, &["config", "--local", "--get", "gitfacet.guard"])
            .as_deref()
            .ok()
            != Some("true")
            && gateway(root).is_none())
    {
        return Ok(false);
    }
    let mut target = commit(root, upstream)?;
    // pull --rebase can run rebase --onto FETCH_HEAD <old-fork-point>.
    // The hook gets the fork point as $1, not the new upstream.
    if std::env::var("GIT_REFLOG_ACTION").is_ok_and(|s| s.split_whitespace().next() == Some("pull"))
    {
        target = commit(root, "FETCH_HEAD")?;
    }
    let (source, reference) = if let Some(name) = branch.filter(|s| !s.is_empty()) {
        let local = format!("refs/heads/{name}");
        match commit(root, &local) {
            Ok(oid) => (oid, Some(local)),
            Err(_) => (
                commit(root, name)?,
                git(
                    root,
                    &[
                        "rev-parse",
                        "--symbolic-full-name",
                        "--verify",
                        "--end-of-options",
                        name,
                    ],
                )
                .ok(),
            ),
        }
    } else {
        (
            commit(root, "HEAD")?,
            git(root, &["symbolic-ref", "-q", "HEAD"]).ok(),
        )
    };
    if !git_test(root, &["merge-base", &target, &source])? {
        return Ok(true);
    }
    if git_test(root, &["merge-base", "--is-ancestor", &source, &target])? {
        return Ok(false);
    }
    let mut tracks = BTreeSet::new();
    if let Some(name) = reference
        .as_deref()
        .and_then(|r| r.strip_prefix("refs/heads/"))
    {
        if let Ok(t) = Target::resolve(root, name) {
            if !t.local {
                tracks.insert(t.track);
            }
        }
        if let Ok(track) = git(
            root,
            &[
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--end-of-options",
                &format!("{name}@{{upstream}}"),
            ],
        ) {
            if track.starts_with(ORIGIN) {
                tracks.insert(track);
            }
        }
    }
    let tips = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "--points-at",
            &target,
            ORIGIN,
        ],
    )?;
    tracks.extend(tips.lines().map(str::to_owned));
    Ok(tracks
        .iter()
        .any(|track| rewritten(&repo, track, &source, &target)))
}

pub(super) fn rewritten(repo: &Repo, track: &str, source: &str, target: &str) -> bool {
    let root = &repo.root;
    // target..source contains precisely the valid commits reachable from
    // source but not target. Walk once even for a long tracking reflog.
    let Ok(range) = git(root, &["rev-list", &format!("{target}..{source}")]) else {
        return false;
    };
    let retired: HashSet<_> = range.lines().collect();
    if retired.is_empty() {
        return false;
    }
    let track_tip = commit(root, track).ok();
    // A saved tip still present on the current tracking line is not a rewrite;
    // e.g. an ordinary interactive rebase (`git rebase -i HEAD~N`) targets an
    // older ancestor of the un-rewritten tracking line.
    let still_live = |old: &str| {
        track_tip.as_deref().is_some_and(|tip| {
            git_test(root, &["merge-base", "--is-ancestor", old, tip]).unwrap_or(false)
                && git_test(root, &["merge-base", "--is-ancestor", target, tip]).unwrap_or(false)
        })
    };
    if let Ok(bytes) = fs::read(repo.common.join("logs").join(track)) {
        for row in bytes.split(|b| *b == b'\n').rev() {
            let mut fields = row.split(|b| *b == b' ').take(2).map(std::str::from_utf8);
            if let (Some(Ok(old)), Some(Ok(new))) = (fields.next(), fields.next()) {
                if valid_oid(new)
                    && retired.contains(old)
                    && !still_live(old)
                    && (new == target
                        || git_test(root, &["merge-base", "--is-ancestor", new, target])
                            .unwrap_or(false))
                {
                    return true;
                }
            }
        }
    }
    let remote = format!("refs/heads/{}", track.trim_start_matches(ORIGIN));
    if repo.transitions().unwrap_or_default().iter().any(|t| {
        t.remote_branch == remote
            && retired.contains(t.old_remote.as_str())
            && !still_live(&t.old_remote)
            && (t.new_remote == target
                || git_test(
                    root,
                    &["merge-base", "--is-ancestor", &t.new_remote, target],
                )
                .unwrap_or(false))
    }) {
        return true;
    }
    if repo
        .track_anchor(track)
        .ok()
        .flatten()
        .is_some_and(|old| retired.contains(old.as_str()) && !still_live(&old))
    {
        return true;
    }
    // Legacy compatibility: anchors created before track-anchor files existed
    // are scoped to this exact repository, branch ref, tracking ref and profile.
    if let Ok(store) = Store::inspect() {
        if let Ok(host) = Binding::load(root, &store) {
            if let Ok(identity) = serde_json::to_string(&host) {
                let common = repo.common.to_string_lossy();
                let mut refs = vec![remote];
                if let Ok(head_ref) = git(root, &["symbolic-ref", "-q", "HEAD"]) {
                    if head_ref.starts_with("refs/heads/") && !refs.contains(&head_ref) {
                        refs.push(head_ref);
                    }
                }
                for branch_ref in refs {
                    let binding = state::digest(&[&common, &branch_ref, track, &identity]);
                    if repo
                        .last_anchor(&binding)
                        .ok()
                        .flatten()
                        .is_some_and(|old| retired.contains(old.as_str()) && !still_live(&old))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}
