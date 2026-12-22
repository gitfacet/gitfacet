//! Guarded synchronization and rewrite recovery for `gfct sync`.
mod branches;
pub(crate) mod guard;
mod output;
pub(crate) mod quarantine;
pub(crate) mod setup;
mod state;
pub(crate) mod status;

use anyhow::{bail, Context, Result};
use clap::Args;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::store::{origin, Store};
use branches::{Branch, Target};
use output::{BranchReport, SyncOutput};
use state::{Journal, Phase, Repo};

#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Sync all local branches. This is the default mode.
    #[arg(long, conflicts_with = "current")]
    pub all: bool,
    /// Sync only the currently checked out branch.
    #[arg(long, conflicts_with = "all")]
    pub current: bool,
    /// Keep the default verified auto-stash behavior explicit.
    #[arg(long)]
    pub autostash: bool,
    /// Refuse dirty work instead of creating a verified auto-stash.
    #[arg(long, conflicts_with = "autostash")]
    pub no_autostash: bool,
    /// Refuse interactive recovery and prompts.
    #[arg(long)]
    pub non_interactive: bool,
    /// Emit one stable machine-readable result.
    #[arg(long)]
    pub json: bool,
    /// Release completed sync backups, expire unreachable entries on synced refs,
    /// and prune unreachable objects. User stash and unrelated reflogs survive.
    #[arg(long)]
    pub purge_local: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Local,
    Unsupported,
    Worktree,
    Dirty,
    Quarantined,
    Base,
    Access,
    Retry,
    Recovery,
    Purge,
    Parent,
}

impl Stop {
    fn report(self) -> (u8, &'static str, &'static str) {
        match self {
            Self::Local => (1, "error", "inspect_local"),
            Self::Unsupported => (2, "unsupported", "check_setup"),
            Self::Worktree => (2, "skipped_worktree", "sync_in_worktree"),
            Self::Dirty => (3, "dirty", "save_work"),
            Self::Quarantined => (4, "quarantined", "review_local"),
            Self::Base => (5, "base_unknown", "verify_base"),
            Self::Access => (6, "access_unavailable", "check_access"),
            Self::Retry => (7, "retry_later", "retry_later"),
            Self::Recovery => (8, "recovery_required", "inspect_local"),
            Self::Purge => (9, "purge_incomplete", "inspect_retention"),
            Self::Parent => (2, "skipped_parent", "fix_parent"),
        }
    }
}

impl From<anyhow::Error> for Stop {
    fn from(_: anyhow::Error) -> Self {
        Self::Local
    }
}
impl From<std::io::Error> for Stop {
    fn from(_: std::io::Error) -> Self {
        Self::Local
    }
}

type SyncResult<T> = Result<T, Stop>;

pub fn run(args: SyncArgs) -> Result<std::process::ExitCode> {
    let mut branches = Vec::new();
    let mut current = String::from("HEAD");
    let mut purge = if args.purge_local {
        "skipped"
    } else {
        "not_requested"
    };
    if args.purge_local && !args.json {
        eprintln!("Local purge releases completed sync backups, expires unreachable reflog entries on synchronized refs, runs git gc --prune=now, preserves refs/stash and unrelated reflogs, and remains cooperative and best effort for local erasure.");
    }
    let failure = sync(&args, &mut current, &mut branches, &mut purge).err();
    Ok(output::print(&args, &current, &mut branches, purge, failure)?.into())
}

fn command(root: &Path) -> Command {
    let mut cmd = crate::gitcmd::command();
    cmd.arg("-C")
        .arg(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "false")
        .env("GIT_EDITOR", "false")
        .env("GIT_SEQUENCE_EDITOR", "false")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for setting in [
        "maintenance.auto=false",
        "gc.auto=0",
        "rebase.autoStash=false",
        "rebase.updateRefs=false",
        "rebase.rebaseMerges=false",
        "rerere.enabled=false",
        "merge.renames=false",
        "commit.gpgSign=false",
        "http.lowSpeedLimit=1",
        "http.lowSpeedTime=30",
    ] {
        cmd.args(["-c", setting]);
    }
    cmd
}

// Do not let a local object query turn into a network request on a partial
// clone. Older Git versions do not recognize GIT_NO_LAZY_FETCH.
fn local_command(root: &Path) -> Command {
    let mut cmd = command(root);
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "");
    cmd
}

fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = local_command(root).args(args).output()?;
    if !out.status.success() {
        bail!("git command failed");
    }
    Ok(out.stdout)
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git_bytes(root, args)?)?
        .trim_end_matches('\n')
        .to_owned())
}

fn git_test(root: &Path, args: &[&str]) -> Result<bool> {
    match local_command(root)
        .args(args)
        .stdout(Stdio::null())
        .status()?
        .code()
    {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!("git query failed"),
    }
}

fn oid(root: &Path, rev: &str) -> Result<String> {
    let value = git(root, &["rev-parse", "--verify", rev])?;
    if !valid_oid(&value) {
        bail!("invalid oid");
    }
    Ok(value)
}
fn valid_oid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ancestor(root: &Path, a: &str, b: &str) -> SyncResult<bool> {
    git_test(root, &["merge-base", "--is-ancestor", a, b]).map_err(|_| Stop::Base)
}

fn clean(root: &Path) -> Result<bool> {
    Ok(git_bytes(
        root,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty())
}

fn active_operation(repo: &Repo) -> Option<&'static str> {
    [
        ("rebase-merge", "rebase-merge"),
        ("rebase-apply", "rebase-apply"),
        ("MERGE_HEAD", "MERGE_HEAD"),
        ("CHERRY_PICK_HEAD", "CHERRY_PICK_HEAD"),
        ("REVERT_HEAD", "REVERT_HEAD"),
        ("BISECT_LOG", "BISECT_LOG"),
        ("sequencer", "sequencer"),
        ("index.lock", "index.lock"),
    ]
    .into_iter()
    .find_map(|(path, name)| {
        repo.git_dir
            .join(path)
            .try_exists()
            .ok()
            .filter(|v| *v)
            .map(|_| name)
    })
}

fn print_operation_guidance(marker: &str) {
    let guidance = match marker {
        "rebase-merge" | "rebase-apply" => "Rebase in progress. Finish it or run: git rebase --abort && gfct sync",
        "MERGE_HEAD" => "Merge in progress. Finish it or run: git merge --abort && gfct sync",
        "CHERRY_PICK_HEAD" => "Cherry-pick in progress. Finish it or run: git cherry-pick --abort && gfct sync",
        "REVERT_HEAD" => "Revert in progress. Finish it or run: git revert --abort && gfct sync",
        "BISECT_LOG" => "Bisect in progress. Finish it or run: git bisect reset && gfct sync",
        "sequencer" => "Sequencer in progress. Finish it or run: git cherry-pick --abort && gfct sync",
        "index.lock" => "Git index is locked. Finish the other Git process, remove the stale lock, then run: gfct sync",
        _ => "Finish the active Git operation, then run: gfct sync",
    };
    eprintln!("{guidance}");
}

#[derive(Debug)]
struct AutoStash {
    oid: String,
    pre_head: String,
    branch: String,
}

fn stash_command(root: &Path) -> Command {
    // `git stash push --include-untracked` relies on Git's internal pathspec
    // magic to collect and remove untracked files; GIT_LITERAL_PATHSPECS=1
    // breaks untracked-file stashing silently.
    let mut cmd = command(root);
    cmd.env_remove("GIT_LITERAL_PATHSPECS");
    if git(root, &["config", "--get", "user.name"]).is_err() {
        cmd.args(["-c", "user.name=gfct"]);
    }
    if git(root, &["config", "--get", "user.email"]).is_err() {
        cmd.args(["-c", "user.email=gfct@local"]);
    }
    cmd
}

fn create_autostash(repo: &Repo, branch: &str) -> SyncResult<AutoStash> {
    let root = &repo.root;
    let before = oid(root, "refs/stash").ok();
    let pre_head = oid(root, &format!("refs/heads/{branch}"))?;
    if !stash_command(root)
        .args([
            "stash",
            "push",
            "--include-untracked",
            "-m",
            "gfct-sync-autostash",
        ])
        .stdout(Stdio::null())
        .status()
        .map_err(|_| Stop::Dirty)?
        .success()
    {
        return Err(Stop::Dirty);
    }
    let stash = oid(root, "refs/stash").map_err(|_| Stop::Dirty)?;
    if before.as_deref() == Some(stash.as_str()) {
        return Err(Stop::Dirty);
    }
    if !clean(root).map_err(|_| Stop::Dirty)? {
        let applied = stash_command(root)
            .args(["stash", "apply", "--index", &stash])
            .stdout(Stdio::null())
            .status()
            .map(|s| s.success() && clean_unmerged(root).unwrap_or(false))
            .unwrap_or(false);
        if applied {
            let _ = drop_exact_stash(root, &stash);
        }
        return Err(Stop::Dirty);
    }
    Ok(AutoStash {
        oid: stash,
        pre_head,
        branch: branch.to_owned(),
    })
}

fn stash_entry(root: &Path, wanted: &str) -> Option<String> {
    let log = git(root, &["reflog", "show", "--format=%H", "refs/stash"]).ok()?;
    for (index, line) in log.lines().enumerate() {
        if line == wanted {
            return Some(format!("stash@{{{index}}}"));
        }
    }
    None
}

fn clean_unmerged(root: &Path) -> Result<bool> {
    Ok(git_bytes(root, &["diff", "--name-only", "--diff-filter=U"])?.is_empty())
}

fn drop_exact_stash(root: &Path, stash: &str) -> Result<()> {
    let entry = stash_entry(root, stash).context("stash entry disappeared")?;
    if oid(root, &entry)?.as_str() != stash {
        bail!("stash entry changed");
    }
    stash_command(root)
        .args(["stash", "drop", &entry])
        .stdout(Stdio::null())
        .status()?
        .success()
        .then_some(())
        .context("stash drop failed")
}

fn restore_autostash(repo: &Repo, stash: &AutoStash) -> bool {
    let root = &repo.root;
    let post_head = oid(root, &format!("refs/heads/{}", stash.branch)).ok();
    let Some(post_head) = post_head else {
        return false;
    };
    let moved = post_head != stash.pre_head;
    if !moved {
        let applied = stash_command(root)
            .args(["stash", "apply", "--index", &stash.oid])
            .stdout(Stdio::null())
            .status()
            .map(|s| s.success() && clean_unmerged(root).unwrap_or(false))
            .unwrap_or(false);
        if applied && drop_exact_stash(root, &stash.oid).is_ok() {
            return true;
        }
        let _ = stash_command(root)
            .args(["reset", "--hard", &stash.pre_head])
            .stdout(Stdio::null())
            .status();
        let _ = stash_command(root)
            .args(["clean", "-fd"])
            .stdout(Stdio::null())
            .status();
        return false;
    }
    let dry = detached_at(repo, &repo.autostash_tmp(), &post_head).ok();
    let Some(tmp) = dry else { return false };
    let indexed = stash_command(&tmp)
        .args(["stash", "apply", "--index", &stash.oid])
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success() && clean_unmerged(&tmp).unwrap_or(false))
        .unwrap_or(false);
    let use_index = indexed;
    let dry_ok = if indexed {
        true
    } else {
        let _ = stash_command(&tmp)
            .args(["reset", "--hard", &post_head])
            .stdout(Stdio::null())
            .status();
        let _ = stash_command(&tmp)
            .args(["clean", "-fd"])
            .stdout(Stdio::null())
            .status();
        stash_command(&tmp)
            .args(["stash", "apply", &stash.oid])
            .stdout(Stdio::null())
            .status()
            .map(|s| s.success() && clean_unmerged(&tmp).unwrap_or(false))
            .unwrap_or(false)
    };
    let _ = repo.remove_worktree_at(&tmp);
    if !dry_ok {
        return false;
    }
    let mut apply = stash_command(root);
    apply.args(["stash", "apply"]);
    if use_index {
        apply.arg("--index");
    }
    let applied = apply
        .arg(&stash.oid)
        .stdout(Stdio::null())
        .status()
        .map(|s| s.success() && clean_unmerged(root).unwrap_or(false))
        .unwrap_or(false);
    if applied && drop_exact_stash(root, &stash.oid).is_ok() {
        return true;
    }
    let _ = stash_command(root)
        .args(["reset", "--hard", &post_head])
        .stdout(Stdio::null())
        .status();
    let _ = stash_command(root)
        .args(["clean", "-fd"])
        .stdout(Stdio::null())
        .status();
    false
}

#[derive(PartialEq, Serialize)]
struct Binding {
    origin: String,
    path: String,
    profile: String,
    issuer: String,
    client: String,
    email: Option<String>,
    service: bool,
}

impl Binding {
    fn load(root: &Path, store: &Store) -> Result<Self> {
        let url = git(root, &["remote", "get-url", "origin"])?;
        let url = url::Url::parse(&url)?;
        if url.query().is_some() || url.fragment().is_some() || url.path().len() <= 1 {
            bail!("unsupported remote");
        }
        let origin = origin(url.as_str())?;
        let entry = store.hosts.get(&origin).context("unknown origin")?;
        let profile = std::env::var("GF_PROFILE")
            .ok()
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .or_else(|| entry.active.clone())
            .context("no profile")?;
        let host = entry.profiles.get(&profile).context("unknown profile")?;
        Ok(Self {
            origin,
            path: url.path().trim_end_matches('/').to_owned(),
            profile,
            issuer: host.issuer.clone(),
            client: host.client_id.clone(),
            email: host.email.clone(),
            service: host.client_credentials,
        })
    }

    fn token(&self, root: &Path) -> Result<String> {
        // Git's helper may have rotated both tokens while fetching.
        let _lock = Store::lock()?;
        let mut store = Store::load()?;
        if Self::load(root, &store)? != *self {
            bail!("binding changed");
        }
        crate::credential::fresh_token(&mut store, &self.origin, &self.profile)
    }
}

#[derive(PartialEq)]
enum ReplayCheckOutcome {
    Eligible,
    Denied,
    StaleTip,
    AccessUnavailable,
    Unsupported,
    Unavailable,
}

fn replay_check(root: &Path, binding: &Binding, tip: &str, paths: &[String]) -> ReplayCheckOutcome {
    use ReplayCheckOutcome::*;
    let body = serde_json::json!({"version":1,"tip":tip,"paths":paths}).to_string();
    if paths.len() > 256 || body.len() > 64 * 1024 {
        return Denied;
    }
    let Ok(token) = binding.token(root) else {
        return AccessUnavailable;
    };
    let Ok(client) = crate::login::http() else {
        return Unavailable;
    };
    let url = format!("{}{}/gitfacet/replay-check", binding.origin, binding.path);
    let Ok(response) = client
        .post(url)
        .basic_auth(binding.email.as_deref().unwrap_or("gfct"), Some(token))
        .header("content-type", "application/json")
        .body(body)
        .send()
    else {
        return Unavailable;
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reply {
        eligible: bool,
    }
    match response.status().as_u16() {
        200 => match response.json::<Reply>() {
            Ok(reply) if reply.eligible => Eligible,
            Ok(_) => Denied,
            Err(_) => Unavailable,
        },
        401 | 403 => AccessUnavailable,
        409 => StaleTip,
        404 | 405 => Unsupported,
        _ => Unavailable,
    }
}

fn commits(root: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    Ok(git(
        root,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &format!("{base}..{head}"),
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect())
}

/// Compare raw changes, including modes and operation, without Git's rename
/// collapsing or path quoting. Both halves must pass the same checks.
#[derive(PartialEq)]
struct Changes {
    paths: Vec<String>,
    operations: Vec<Operation>,
}

#[derive(PartialEq)]
enum Operation {
    Add(String),
    Delete(String),
    Modify(String, String),
}

fn changed_paths(root: &Path, commit: &str) -> Result<Changes> {
    let bytes = git_bytes(
        root,
        &[
            "diff-tree",
            "--no-commit-id",
            "--no-renames",
            "--raw",
            "-r",
            "-z",
            commit,
        ],
    )?;
    let text = std::str::from_utf8(&bytes)?;
    let mut fields = text.split_terminator('\0');
    let mut changes = Changes {
        paths: vec![],
        operations: vec![],
    };
    while let Some(header) = fields.next() {
        let path = fields.next().context("missing path")?;
        let columns: Vec<_> = header.trim_start_matches(':').split_whitespace().collect();
        let [before, after, _, _, op] = columns[..] else {
            bail!("bad diff");
        };
        if !matches!(before, "100644" | "100755" | "000000")
            || !matches!(after, "100644" | "100755" | "000000")
            || path.contains('\\')
            || path.chars().any(char::is_control)
            || acl::push_policy::is_replay_protected(path)
        {
            bail!("unsupported change");
        }
        changes.paths.push(path.to_owned());
        changes.operations.push(match (op, before, after) {
            ("A", "000000", mode) => Operation::Add(mode.into()),
            ("D", mode, "000000") => Operation::Delete(mode.into()),
            ("M", from, to) => Operation::Modify(from.into(), to.into()),
            _ => bail!("unsupported operation"),
        });
    }
    if changes.paths.is_empty() {
        bail!("empty change");
    }
    Ok(changes)
}

/// Check the first operation on each path against the actual replay base.
/// Later operations see the preceding local patches (e.g. add then edit).
/// Every commit still goes through replay-check and exact patch verification.
fn replay_blocker(
    root: &Path,
    target: &str,
    diff: &Changes,
    touched: &mut BTreeSet<String>,
) -> Result<Option<&'static str>> {
    let mut collision = false;
    for (path, operation) in diff.paths.iter().zip(&diff.operations) {
        if !touched.insert(path.clone()) {
            continue;
        }
        let entry = git_bytes(root, &["ls-tree", "-z", target, "--", path])?;
        if matches!(operation, Operation::Add(_)) {
            // Even identical add/add would silently drop a change during rebase.
            // Check remaining sources too, regardless of rename path ordering.
            collision |= !entry.is_empty();
        } else if !entry.starts_with(b"100644 blob ") && !entry.starts_with(b"100755 blob ") {
            return Ok(Some("unavailable_path"));
        }
    }
    Ok(collision.then_some("replay_conflict"))
}

fn metadata(root: &Path, commit: &str) -> Result<Vec<u8>> {
    git_bytes(
        root,
        &["show", "-s", "--format=%an%x00%ae%x00%aI%x00%B", commit],
    )
}

fn single_parent(root: &Path, commit: &str) -> Result<String> {
    let line = git(root, &["rev-list", "--parents", "-n", "1", commit])?;
    let parts: Vec<_> = line.split_whitespace().collect();
    if parts.len() != 2 {
        bail!("not a single-parent commit");
    }
    Ok(parts[1].to_owned())
}

fn verified_candidate(
    tmp: &Path,
    new: &str,
    originals: &[String],
    changes: &[Changes],
) -> Result<String> {
    let candidate = oid(tmp, "HEAD")?;
    let replacements = commits(tmp, new, &candidate)?;
    if replacements.len() != originals.len() {
        bail!("unexpected replay length");
    }
    // Independently apply the original patches to a scratch index rooted at
    // N. Matching paths alone would accept an unexpected merge resolution.
    let index = PathBuf::from(git(tmp, &["rev-parse", "--absolute-git-dir"])?).join("verify-index");
    let scratch = |args: &[&str]| {
        let mut cmd = command(tmp);
        cmd.env("GIT_INDEX_FILE", &index).args(args);
        cmd
    };
    if !scratch(&["read-tree", new])
        .stdout(Stdio::null())
        .status()?
        .success()
    {
        bail!("could not prepare verification index");
    }
    let mut parent = new;
    for ((commit, original), expected) in replacements.iter().zip(originals).zip(changes) {
        if single_parent(tmp, commit)? != parent
            || changed_paths(tmp, commit)? != *expected
            || metadata(tmp, commit)? != metadata(tmp, original)?
        {
            bail!("unexpected replay result");
        }
        let patch = git_bytes(
            tmp,
            &[
                "diff",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                &format!("{original}^"),
                original,
            ],
        )?;
        let mut apply = scratch(&["apply", "--cached", "--whitespace=nowarn", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let written = apply
            .stdin
            .take()
            .context("missing patch pipe")?
            .write_all(&patch);
        if !apply.wait()?.success() || written.is_err() {
            bail!("patch did not apply");
        }
        let tree = scratch(&["write-tree"]).output()?;
        if !tree.status.success()
            || String::from_utf8(tree.stdout)?.trim() != oid(tmp, &format!("{commit}^{{tree}}"))?
        {
            bail!("replayed tree differs from patch");
        }
        parent = commit;
    }
    Ok(candidate)
}

fn branch_order(
    root: &Path,
    branches: &[Branch],
    pre_tips: &BTreeMap<String, String>,
    all: bool,
) -> SyncResult<(Vec<Branch>, BTreeMap<String, String>)> {
    if !all {
        return Ok((branches.to_vec(), BTreeMap::new()));
    }
    let default = branches::default_branch(root).unwrap_or_else(|_| "main".to_owned());
    let mut parents = BTreeMap::new();
    for child in branches {
        let Ok(target) = &child.target else { continue };
        if !target.local {
            continue;
        }
        let child_tip = pre_tips.get(&child.name).ok_or(Stop::Base)?;
        let mut candidates = Vec::new();
        for parent in branches {
            if parent.name == child.name || parent.target.is_err() {
                continue;
            }
            let Some(parent_tip) = pre_tips.get(&parent.name) else {
                continue;
            };
            if parent_tip == child_tip
                && !parent.target.as_ref().is_ok_and(|t| !t.local)
                && parent.name != default
            {
                continue;
            }
            if ancestor(root, parent_tip, child_tip)? {
                let distance = git(
                    root,
                    &["rev-list", "--count", &format!("{parent_tip}..{child_tip}")],
                )
                .map_err(|_| Stop::Base)?
                .parse::<u64>()
                .map_err(|_| Stop::Base)?;
                let tracked = parent.target.as_ref().is_ok_and(|t| !t.local);
                let is_default = parent.name == default;
                candidates.push((distance, !tracked, !is_default, parent.name.clone()));
            }
        }
        if let Some((_, _, _, parent)) = candidates.into_iter().min_by_key(|item| item.clone()) {
            parents.insert(child.name.clone(), parent);
        }
    }
    let mut ordered = Vec::with_capacity(branches.len());
    let mut done = std::collections::BTreeSet::new();
    fn add(
        name: &str,
        branches: &[Branch],
        parents: &BTreeMap<String, String>,
        done: &mut std::collections::BTreeSet<String>,
        ordered: &mut Vec<Branch>,
    ) {
        if done.contains(name) {
            return;
        }
        if let Some(parent) = parents.get(name) {
            add(parent, branches, parents, done, ordered);
        }
        if let Some(branch) = branches.iter().find(|branch| branch.name == name) {
            ordered.push(Branch {
                name: branch.name.clone(),
                target: match &branch.target {
                    Ok(target) => Ok(Target {
                        merge_ref: target.merge_ref.clone(),
                        track: target.track.clone(),
                        local: target.local,
                    }),
                    Err(stop) => Err(*stop),
                },
            });
            done.insert(name.to_owned());
        }
    }
    for branch in branches {
        add(&branch.name, branches, &parents, &mut done, &mut ordered);
    }
    Ok((ordered, parents))
}

struct ParentContext<'a> {
    name: &'a str,
    old_tip: &'a str,
    report: &'a BranchReport,
    remote_tip: Option<&'a str>,
}

fn local_child_sync(
    repo: &Repo,
    branch: &Branch,
    isolated: bool,
    b_old: &str,
    parent: &ParentContext<'_>,
    out: &mut SyncOutput,
) -> SyncResult<Option<String>> {
    if parent.report.outcome.exit != 0 {
        return Err(Stop::Parent);
    }
    let root = &repo.root;
    let reference = branch.reference();
    if isolated {
        branches::ensure_free(root, &reference)?;
    } else if git(root, &["symbolic-ref", "--no-recurse", "HEAD"])? != reference {
        return Err(Stop::Retry);
    }
    if git_test(root, &["symbolic-ref", "-q", &reference])? {
        return Err(Stop::Unsupported);
    }
    let b_old = b_old.to_owned();
    let p_old = parent.old_tip.to_owned();
    let p_new = oid(root, &format!("refs/heads/{}", parent.name))?;
    let p_remote_tip = parent
        .remote_tip
        .or(parent.report.outcome.new_remote.as_deref())
        .ok_or(Stop::Base)?;
    let target = branch.target.as_ref().map_err(|stop| *stop)?;
    let host =
        Binding::load(root, &Store::load().map_err(|_| Stop::Access)?).map_err(|_| Stop::Access)?;
    let identity = serde_json::to_string(&host).map_err(|_| Stop::Local)?;
    let common = repo.common.to_string_lossy();
    let parent_ref = format!("refs/heads/{}", parent.name);
    let lineage = state::digest(&[&common, &target.track, &identity]);
    let binding = state::digest(&["local", &reference, &lineage]);
    let mut j = Journal {
        version: 1,
        phase: Phase::Replay,
        binding,
        branch: reference,
        isolated,
        track: parent_ref,
        head: b_old.clone(),
        tracking: p_old.clone(),
        reflog: Vec::new(),
        old: Some(p_old.clone()),
        new: Some(p_new.clone()),
        candidate: None,
    };
    if repo.paused(&j, out)? {
        return Err(Stop::Quarantined);
    }
    out.old_remote = Some(p_old.clone());
    out.new_remote = Some(p_new.clone());
    out.transition = parent.report.outcome.transition;
    if p_old == p_new {
        out.status = if b_old == p_new { "unchanged" } else { "ahead" };
        return Ok(Some(p_remote_tip.to_owned()));
    }
    if b_old == p_old {
        let status = if ancestor(root, &p_old, &p_new)? {
            "fast_forwarded"
        } else {
            "realigned"
        };
        repo.save(&j)?;
        let res = repo.install(&mut j, &p_new);
        if j.phase == Phase::FilesInstalled {
            return Err(Stop::Recovery);
        }
        if !matches!(res, Err(Stop::Recovery)) && j.phase != Phase::Published {
            let _ = repo.finish(&j);
        }
        res?;
        out.status = status;
        return Ok(Some(p_remote_tip.to_owned()));
    }
    let originals = commits(root, &p_old, &b_old).map_err(|_| Stop::Base)?;
    let pause = |pos, reason, out: &mut SyncOutput| -> SyncResult<Option<String>> {
        out.quarantine_ref = Some(repo.quarantine(&j, &originals, pos, reason)?);
        Err(Stop::Quarantined)
    };
    for (pos, commit) in originals.iter().enumerate() {
        if single_parent(root, commit).is_err() {
            return pause(pos, "unsupported_local_history", out);
        }
    }
    let mut changes = Vec::new();
    let mut touched = BTreeSet::new();
    for (pos, commit) in originals.iter().enumerate() {
        let Ok(diff) = changed_paths(root, commit) else {
            return pause(pos, "unsupported_change", out);
        };
        if let Some(reason) =
            replay_blocker(root, &p_new, &diff, &mut touched).map_err(|_| Stop::Base)?
        {
            return pause(pos, reason, out);
        }
        changes.push(diff);
    }
    let check =
        |journal: &Journal, pos: usize, paths: &[String], out: &mut SyncOutput| -> SyncResult<()> {
            match replay_check(root, &host, p_remote_tip, paths) {
                ReplayCheckOutcome::Eligible => Ok(()),
                ReplayCheckOutcome::Denied if !paths.is_empty() => {
                    out.quarantine_ref =
                        Some(repo.quarantine(journal, &originals, pos, "replay_not_eligible")?);
                    Err(Stop::Quarantined)
                }
                ReplayCheckOutcome::AccessUnavailable | ReplayCheckOutcome::Denied => {
                    Err(Stop::Access)
                }
                ReplayCheckOutcome::Unsupported => Err(Stop::Unsupported),
                ReplayCheckOutcome::StaleTip | ReplayCheckOutcome::Unavailable => Err(Stop::Retry),
            }
        };
    repo.save(&j)?;
    let result = (|| -> SyncResult<()> {
        let tmp = detached(repo, &b_old)?;
        for (pos, diff) in changes.iter().enumerate() {
            check(&j, pos, &diff.paths, out)?;
        }
        if git(
            &tmp,
            &[
                "rebase",
                "--merge",
                "--no-fork-point",
                "--no-autostash",
                "--no-update-refs",
                "--no-autosquash",
                "--reapply-cherry-picks",
                "--keep-empty",
                "--empty=keep",
                "-Xno-renames",
                "--onto",
                &p_new,
                &p_old,
            ],
        )
        .is_err()
        {
            let blocked = oid(&tmp, "REBASE_HEAD")
                .ok()
                .and_then(|oid| originals.iter().position(|c| *c == oid))
                .unwrap_or(0);
            out.quarantine_ref =
                Some(repo.quarantine(&j, &originals, blocked, "replay_conflict")?);
            return Err(Stop::Quarantined);
        }
        let Ok(candidate) = verified_candidate(&tmp, &p_new, &originals, &changes) else {
            out.quarantine_ref = Some(repo.quarantine(&j, &originals, 0, "unverified_replay")?);
            return Err(Stop::Quarantined);
        };
        for (pos, diff) in changes.iter().enumerate() {
            check(&j, pos, &diff.paths, out)?;
        }
        repo.install(&mut j, &candidate)?;
        out.status = "rebased";
        out.replayed = originals.len() as u32;
        Ok(())
    })();
    if j.phase == Phase::FilesInstalled {
        return Err(Stop::Recovery);
    }
    if !matches!(result, Err(Stop::Recovery)) && j.phase != Phase::Published {
        let _ = repo.finish(&j);
    }
    result?;
    Ok(Some(p_remote_tip.to_owned()))
}

fn sync(
    args: &SyncArgs,
    current: &mut String,
    reports: &mut Vec<BranchReport>,
    purge: &mut &'static str,
) -> SyncResult<()> {
    let repo = Repo::open()?;
    let root = &repo.root;
    let _lock = repo.lock()?;
    // Clean up any scratch autostash dry-run worktree left behind by a killed run.
    let _ = repo.remove_worktree_at(&repo.autostash_tmp());
    let head = git(root, &["symbolic-ref", "--no-recurse", "HEAD"]).ok();
    let name = head
        .as_deref()
        .and_then(|reference| reference.strip_prefix("refs/heads/"));
    if let Some(name) = name {
        *current = name.to_owned();
    }
    let mut pending = repo.recover().map_err(|_| Stop::Recovery)?;
    // A stacked local-child journal does not own remote fetch reflog evidence:
    // once `recover()` has confirmed the branch is untouched and cleaned up any
    // detached replay worktree, release the journal and let normal topological
    // synchronization recompute the branch cleanly.
    if let Some(j) = pending.take() {
        if j.track.starts_with("refs/heads/") {
            repo.finish(&j).map_err(|_| Stop::Recovery)?;
        } else {
            pending = Some(j);
        }
    }
    if let Some(marker) = active_operation(&repo) {
        if !args.json {
            print_operation_guidance(marker);
        }
        return Err(Stop::Dirty);
    }
    if git(root, &["rev-parse", "--is-shallow-repository"])? != "false"
        || repo.common.join("info/grafts").try_exists()?
        || !git(root, &["for-each-ref", "refs/replace"])?.is_empty()
        || git_test(
            root,
            &[
                "config",
                "--get-regexp",
                r"^(remote\..*\.promisor|extensions\.partialclone|merge\..*\.driver|core\.sparsecheckout)$",
            ],
        )?
    {
        if !args.json && git(root, &["rev-parse", "--is-shallow-repository"])? != "false" {
            eprintln!("Shallow clone detected. Run: git fetch --unshallow && gfct sync (or git pull --rebase --depth=1 if history was not rewritten).");
        }
        return Err(Stop::Unsupported);
    }
    if pending.is_some() && !clean(root)? {
        return Err(Stop::Dirty);
    }
    let current_name = name.ok_or(Stop::Unsupported)?;
    let all = !args.current;
    let discovered = branches::discover(root, current_name, all)?;
    let mut pre_tips = BTreeMap::new();
    for branch in &discovered {
        pre_tips.insert(branch.name.clone(), oid(root, &branch.reference())?);
    }
    let (mut branches, parents) = branch_order(root, &discovered, &pre_tips, all)?;
    // A previous interrupted operation owns the sole journal and pins.
    // Reconcile it before starting any fresh operation.
    let resumed = if let Some(j) = &pending {
        let index = branches
            .iter()
            .position(|b| b.reference() == j.branch)
            .ok_or(Stop::Recovery)?;
        branches[..=index].rotate_right(1);
        index
    } else {
        0
    };
    let linked = branches::linked_worktrees(root)?;
    let dirty = !clean(root)?;
    let stash = if dirty {
        if args.no_autostash || pending.is_some() {
            return Err(Stop::Dirty);
        }
        let stash = create_autostash(&repo, current_name)?;
        if !args.json {
            eprintln!("Stashed local changes (auto-stash)...");
        }
        Some(stash)
    } else {
        None
    };
    let mut sync_failure = None;
    let mut synced_refs = Vec::<String>::new();
    let loop_result = (|| -> SyncResult<()> {
        let mut outcomes = BTreeMap::<String, usize>::new();
        let mut remote_tips = BTreeMap::<String, String>::new();
        for branch in branches {
            let mut report = branch.report();
            let parent = parents.get(&branch.name).cloned();
            let mut linked_repo = None;
            let (linked_path, isolated) = if branch.name == *current {
                (None, false)
            } else if let Some(path) = linked.get(&branch.reference()) {
                let candidate_repo = if path.is_dir() {
                    Repo::open_at(path).ok().filter(|lr| {
                        lr.common == repo.common
                            && active_operation(lr).is_none()
                            && git(path, &["symbolic-ref", "--no-recurse", "HEAD"])
                                .ok()
                                .as_deref()
                                == Some(branch.reference().as_str())
                            && clean(path).unwrap_or(false)
                            && Store::load().ok().is_some_and(|store| {
                                Binding::load(path, &store)
                                    .ok()
                                    .zip(Binding::load(root, &store).ok())
                                    .is_some_and(|(linked, host)| linked == host)
                            })
                    })
                } else {
                    None
                };
                let Some(lr) = candidate_repo else {
                    report.worktree = Some(path.clone());
                    report.outcome.fail(Stop::Worktree);
                    outcomes.insert(branch.name.clone(), reports.len());
                    reports.push(report);
                    continue;
                };
                linked_repo = Some(lr);
                (Some(path.clone()), false)
            } else {
                (None, true)
            };
            let target_repo = linked_repo.as_ref().unwrap_or(&repo);
            let resuming_this = pending
                .as_ref()
                .is_some_and(|j| j.branch == branch.reference());
            let result = if let (Some(parent), false) = (parent, resuming_this) {
                if let Some(parent_index) = outcomes.get(&parent) {
                    let parent_report = &reports[*parent_index];
                    report.base = parent.clone();
                    let parent_ctx = ParentContext {
                        name: &parent,
                        old_tip: pre_tips.get(&parent).ok_or(Stop::Base)?,
                        report: parent_report,
                        remote_tip: remote_tips.get(&parent).map(String::as_str),
                    };
                    let b_old = pre_tips.get(&branch.name).ok_or(Stop::Base)?;
                    match local_child_sync(
                        target_repo,
                        &branch,
                        isolated,
                        b_old,
                        &parent_ctx,
                        &mut report.outcome,
                    ) {
                        Ok(Some(tip)) => {
                            remote_tips.insert(branch.name.clone(), tip);
                            Ok(())
                        }
                        Ok(None) => Ok(()),
                        Err(stop) => Err(stop),
                    }
                } else {
                    Err(Stop::Parent)
                }
            } else {
                let res = sync_branch(
                    target_repo,
                    &branch,
                    isolated,
                    pending.take(),
                    &mut report.outcome,
                );
                if res.is_ok() {
                    if let Some(tip) = report.outcome.new_remote.clone() {
                        remote_tips.insert(branch.name.clone(), tip);
                    }
                }
                res
            };
            if let Err(stop) = result {
                report.outcome.fail(stop);
                if linked_path.is_some() && stop == Stop::Dirty {
                    report.worktree = linked_path.clone();
                    report.outcome.fail(Stop::Worktree);
                }
            } else {
                synced_refs.push(branch.reference());
                if let Ok(target) = &branch.target {
                    synced_refs.push(target.track.clone());
                }
            }
            outcomes.insert(branch.name.clone(), reports.len());
            reports.push(report);
            // Never start the next branch or purge over an unresolved journal.
            // Preserve the branch's own error (e.g. access_unavailable/retry_later)
            // when a resumed fetch intentionally retained its pre-fetch snapshot.
            if repo.journal().try_exists()? {
                if result.is_ok() {
                    sync_failure = Some(Stop::Recovery);
                }
                break;
            }
        }
        Ok(())
    })();
    if let Err(stop) = loop_result {
        sync_failure.get_or_insert(stop);
    }
    // Keep the public ordering stable even when resuming an interrupted branch.
    if !reports.is_empty() && resumed < reports.len() {
        reports[..=resumed].rotate_left(1);
    }
    let mut stash_present = false;
    if let Some(stash) = stash {
        stash_present = true;
        // Never mutate the checkout or overwrite recovery_required if the
        // current branch itself left an unresolved recovery journal behind.
        let current_needs_recovery = reports
            .iter()
            .find(|report| report.branch == *current)
            .is_some_and(|report| report.outcome.status == "recovery_required");
        if current_needs_recovery {
            if !args.json {
                eprintln!("Preserved stashed local changes in git stash while recovery is pending (inspect with: git stash show -p; restore after recovery with: git stash pop).");
            }
        } else if !restore_autostash(&repo, &stash) {
            if let Some(report) = reports.iter_mut().find(|report| report.branch == *current) {
                report.outcome.fail(Stop::Dirty);
                report.outcome.action = "apply_stash";
                if !args.json {
                    eprintln!("Could not auto-apply stashed local changes cleanly (conflict or removed path). Your changes are safely saved in git stash.");
                    eprintln!("  git stash show -p");
                    eprintln!("  git stash pop");
                }
            } else {
                sync_failure = Some(Stop::Dirty);
            }
        } else if !args.json {
            eprintln!("✓ Restored local changes");
        }
    }
    if let Some(failure) = sync_failure {
        return Err(failure);
    }
    if args.purge_local {
        if stash_present {
            return Err(Stop::Purge);
        }
        if reports.iter().all(|report| report.outcome.exit == 0) {
            repo.purge(purge, &synced_refs)?;
        }
    }
    Ok(())
}

fn sync_branch(
    repo: &Repo,
    branch: &Branch,
    isolated: bool,
    pending: Option<Journal>,
    out: &mut SyncOutput,
) -> SyncResult<()> {
    let root = &repo.root;
    let reference = branch.reference();
    if isolated {
        branches::ensure_free(root, &reference)?;
    } else if git(root, &["symbolic-ref", "--no-recurse", "HEAD"])? != reference {
        return Err(Stop::Retry);
    }
    if git_test(root, &["symbolic-ref", "-q", &reference])? {
        return Err(Stop::Unsupported);
    }
    let target = branch.target.as_ref().map_err(|stop| *stop)?;
    let track = &target.track;
    let host =
        Binding::load(root, &Store::load().map_err(|_| Stop::Access)?).map_err(|_| Stop::Access)?;
    let identity = serde_json::to_string(&host).map_err(|_| Stop::Local)?;
    let common = repo.common.to_string_lossy();
    let lineage = state::digest(&[&common, track, &identity]);
    let binding = if target.local {
        state::digest(&["local", &reference, &lineage])
    } else {
        state::digest(&[&common, &reference, track, &identity])
    };
    let resuming = pending.is_some();
    let mut j = if let Some(mut j) = pending {
        if j.binding != binding || &j.track != track {
            return Err(Stop::Recovery);
        }
        j.isolated = isolated;
        j.phase = Phase::BeforeFetch;
        j
    } else {
        Journal {
            version: 1,
            phase: Phase::BeforeFetch,
            binding,
            head: oid(root, &reference)?,
            branch: reference,
            isolated,
            tracking: oid(root, track).map_err(|_| Stop::Base)?,
            reflog: repo.tracking_history(track)?,
            track: track.clone(),
            old: None,
            new: None,
            candidate: None,
        }
    };
    if repo.paused(&j, out)? {
        if repo.journal().try_exists()? {
            repo.finish(&j)?;
        }
        return Err(Stop::Quarantined);
    }
    repo.save(&j)?;
    let result = synchronize(repo, &mut j, target, &host, &lineage, out);
    // A failed fetch cannot replace evidence saved before an interruption.
    if resuming
        && j.phase == Phase::BeforeFetch
        && matches!(result, Err(Stop::Retry | Stop::Access))
    {
        return result;
    }
    // Retain every pin when the state of the main checkout is uncertain.
    if j.phase == Phase::FilesInstalled {
        // Any unexpected I/O failure after checkout must leave both pins intact.
        return Err(Stop::Recovery);
    }
    if !matches!(result, Err(Stop::Recovery)) && j.phase != Phase::Published {
        repo.finish(&j)?;
    }
    result
}

fn fetch_tracked(root: &Path, host: &Binding, merge_ref: &str, track: &str) -> SyncResult<()> {
    // Disable opportunistic updates through remote.origin.fetch. Inspect only
    // Git's own C-locale diagnostics from this fetch, never a later snapshot.
    let mut cmd = command(root);
    crate::gitcmd::remote_options(&mut cmd, root)?;
    let fetch = cmd
        .env("LC_ALL", "C")
        .args([
            "fetch",
            "--no-write-fetch-head",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--refmap=",
            "origin",
            &format!("+{merge_ref}:{track}"),
        ])
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| Stop::Retry)?;
    if !fetch.status.success() {
        let current = Store::load().map_err(|_| Stop::Access)?;
        if Binding::load(root, &current).as_ref().ok() != Some(host)
            || current.hosts[&host.origin].profiles[&host.profile]
                .id_token
                .is_none()
        {
            return Err(Stop::Access);
        }
        // Git emits these exact C-locale diagnostics after resolving a literal
        // ref against the advertisement or failing authentication / credential
        // lookup with terminal prompts disabled. A generic fetch failure proves
        // neither ref absence nor auth loss and stays retryable.
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        if fetch_stderr_indicates_access_unavailable(&stderr, merge_ref) {
            return Err(Stop::Access);
        }
        return Err(Stop::Retry);
    }
    Ok(())
}

fn fetch_stderr_indicates_access_unavailable(stderr: &str, merge_ref: &str) -> bool {
    let missing = format!("fatal: couldn't find remote ref {merge_ref}");
    stderr.lines().any(|line| {
        line == missing
            || line.starts_with("fatal: Authentication failed for ")
            || line.starts_with("fatal: could not read Username for ")
            || line.starts_with("fatal: could not read Password for ")
            || (line.starts_with("fatal: unable to access ")
                && (line.ends_with("The requested URL returned error: 401")
                    || line.ends_with("The requested URL returned error: 403")))
    })
}

fn detached(repo: &Repo, head: &str) -> SyncResult<PathBuf> {
    detached_at(repo, &repo.tmp(), head)
}

fn detached_at(repo: &Repo, tmp: &Path, head: &str) -> SyncResult<PathBuf> {
    let _ = repo.remove_worktree_at(tmp);
    git(
        &repo.root,
        &[
            "worktree",
            "add",
            "--detach",
            tmp.to_str().ok_or(Stop::Local)?,
            head,
        ],
    )?;
    Ok(tmp.to_path_buf())
}

/// HEAD's best common ancestor with the union of the default branch's
/// verified lines is the last commit known to be remote. In particular a
/// rewind must exclude the retired tail even when the new tip is an ancestor
/// of HEAD. Multiple incomparable forks or a merge in the suffix are unsafe.
fn local_fork(
    repo: &Repo,
    j: &Journal,
    target: &Target,
    lineage: &str,
    new: &str,
) -> SyncResult<String> {
    if j.reflog.first().is_some_and(|tip| tip != &j.tracking) {
        return Err(Stop::Base);
    }
    let mut tips = vec![new.to_owned(), j.tracking.clone()];
    tips.extend(j.reflog.iter().skip(1).cloned());
    repo.previous_tips(target, lineage, &mut tips)?;
    tips.sort_unstable();
    tips.dedup();

    // Without --octopus Git compares the first argument with a hypothetical
    // merge of the rest. Reduce in batches to stay below the OS argv limit.
    let mut bases = Vec::<String>::new();
    for batch in tips.chunks(256) {
        let mut args = vec!["merge-base", "--all", &j.head];
        args.extend(batch.iter().chain(&bases).map(String::as_str));
        let out = command(&repo.root)
            .args(args)
            .output()
            .map_err(|_| Stop::Base)?;
        if out.status.code() == Some(1) {
            continue;
        }
        if !out.status.success() {
            return Err(Stop::Base);
        }
        bases = String::from_utf8(out.stdout)
            .map_err(|_| Stop::Base)?
            .lines()
            .map(str::to_owned)
            .collect();
        if bases.iter().any(|b| !valid_oid(b)) {
            return Err(Stop::Base);
        }
    }
    let [base] = bases.as_slice() else {
        return Err(Stop::Base);
    };
    Ok(base.clone())
}

fn synchronize(
    repo: &Repo,
    j: &mut Journal,
    target: &Target,
    host: &Binding,
    lineage: &str,
    out: &mut SyncOutput,
) -> SyncResult<()> {
    let worktree = if j.isolated {
        Some(detached(repo, &j.head)?)
    } else {
        None
    };
    let root = worktree.as_deref().unwrap_or(&repo.root);
    // A worktree-specific configuration must not redirect the authenticated fetch.
    if j.isolated
        && Binding::load(root, &Store::load().map_err(|_| Stop::Access)?)
            .as_ref()
            .ok()
            != Some(host)
    {
        return Err(Stop::Access);
    }
    out.old_remote = Some(j.tracking.clone());
    fetch_tracked(root, host, &target.merge_ref, &j.track)?;
    let new = oid(root, &j.track).map_err(|_| Stop::Access)?;
    out.new_remote = Some(new.clone());
    if Binding::load(root, &Store::load().map_err(|_| Stop::Access)?)
        .as_ref()
        .ok()
        != Some(host)
    {
        return Err(Stop::Access);
    }
    let old = if target.local {
        local_fork(repo, j, target, lineage, &new)?
    } else {
        old_line(repo, j, &new)?
    };
    out.old_remote = Some(old.clone());
    let rewrite = !ancestor(root, &old, &new)?;
    out.transition = Some(if old == new {
        "unchanged"
    } else if rewrite {
        "rewrite"
    } else {
        "fast_forward"
    });
    j.phase = Phase::Replay;
    j.old = Some(old.clone());
    j.new = Some(new.clone());
    repo.save(j)?;

    let head = &j.head;
    let contained = ancestor(root, head, &new)?;
    let originals = if target.local {
        commits(root, &old, head).map_err(|_| Stop::Base)?
    } else if contained || ancestor(root, head, &old)? {
        vec![]
    } else {
        let base = command(root)
            .args(["merge-base", "--all", &old, head])
            .output()
            .map_err(|_| Stop::Base)?;
        match base.status.code() {
            Some(0) if valid_oid(String::from_utf8_lossy(&base.stdout).trim_end()) => {}
            Some(1) => {
                // O is known but the checkout has no fork on its line. Pin
                // the entire unrelated history without attempting replay.
                let range = commits(root, &old, head)?;
                out.quarantine_ref = Some(repo.quarantine(j, &range, 0, "unknown_ancestry")?);
                return Err(Stop::Quarantined);
            }
            _ => return Err(Stop::Base),
        }
        commits(root, &old, head)?
    };
    let pause = |pos, reason, out: &mut SyncOutput| -> SyncResult<()> {
        out.quarantine_ref = Some(repo.quarantine(j, &originals, pos, reason)?);
        Err(Stop::Quarantined)
    };
    for (pos, c) in originals.iter().enumerate() {
        if single_parent(root, c).is_err() {
            if target.local {
                return Err(Stop::Base);
            }
            return pause(pos, "unsupported_local_history", out);
        }
    }

    let ahead = !rewrite && !contained && ancestor(root, &new, head)?;
    let mut changes = Vec::new();
    let mut touched = BTreeSet::new();
    if !ahead || target.local {
        for (pos, c) in originals.iter().enumerate() {
            if ancestor(root, c, &new)? {
                return pause(pos, "already_published", out);
            }
            let Ok(diff) = changed_paths(root, c) else {
                return pause(pos, "unsupported_change", out);
            };
            if let Some(reason) = replay_blocker(root, &new, &diff, &mut touched)? {
                return pause(pos, reason, out);
            }
            changes.push(diff);
        }
    }
    let check = |pos, paths: &[String], out: &mut SyncOutput| -> SyncResult<()> {
        match replay_check(root, host, &new, paths) {
            ReplayCheckOutcome::Eligible => Ok(()),
            ReplayCheckOutcome::Denied if !paths.is_empty() => {
                pause(pos, "replay_not_eligible", out)
            }
            ReplayCheckOutcome::AccessUnavailable | ReplayCheckOutcome::Denied => Err(Stop::Access),
            ReplayCheckOutcome::Unsupported => Err(Stop::Unsupported),
            ReplayCheckOutcome::StaleTip | ReplayCheckOutcome::Unavailable => Err(Stop::Retry),
        }
    };
    let (candidate, status) = if changes.is_empty() {
        check(0, &[], out)?;
        if ahead {
            (head.clone(), "ahead")
        } else if *head == new {
            (new.clone(), "unchanged")
        } else if contained {
            (new.clone(), "fast_forwarded")
        } else {
            (new.clone(), "realigned")
        }
    } else {
        for (pos, diff) in changes.iter().enumerate() {
            check(pos, &diff.paths, out)?;
        }
        if ahead {
            // Already based on the fresh tip. Check local-only changes even
            // here, without manufacturing replacement commits.
            (head.clone(), "ahead")
        } else {
            let tmp = match worktree {
                Some(ref tmp) => tmp.clone(),
                None => detached(repo, head)?,
            };
            if git(
                &tmp,
                &[
                    "rebase",
                    "--merge",
                    "--no-fork-point",
                    "--no-autostash",
                    "--no-update-refs",
                    "--no-autosquash",
                    "--reapply-cherry-picks",
                    "--keep-empty",
                    "--empty=keep",
                    "-Xno-renames",
                    "--onto",
                    &new,
                    &old,
                ],
            )
            .is_err()
            {
                let blocked = oid(&tmp, "REBASE_HEAD")
                    .ok()
                    .and_then(|oid| originals.iter().position(|c| *c == oid))
                    .unwrap_or(0);
                return pause(blocked, "replay_conflict", out);
            }
            let Ok(candidate) = verified_candidate(&tmp, &new, &originals, &changes) else {
                return pause(0, "unverified_replay", out);
            };
            // Verification and repeated eligibility checks run while the detached
            // checkout still pins the candidate.
            for (pos, diff) in changes.iter().enumerate() {
                check(pos, &diff.paths, out)?;
            }
            (candidate, "rebased")
        }
    };
    if oid(root, &j.track).as_ref().ok() != Some(&new)
        || oid(root, &j.branch).as_ref().ok() != Some(head)
        || (!j.isolated && git(root, &["symbolic-ref", "HEAD"])? != j.branch)
    {
        return Err(Stop::Retry);
    }
    if Binding::load(root, &Store::load().map_err(|_| Stop::Access)?)
        .as_ref()
        .ok()
        != Some(host)
        || Target::resolve(&repo.root, &j.branch["refs/heads/".len()..])
            .as_ref()
            .ok()
            != Some(target)
        || (!target.local
            && git(root, &["for-each-ref", "--format=%(upstream)", &j.branch])? != j.track)
    {
        return Err(Stop::Access);
    }
    // Record actual remote tips, never a local fork point as a remote tip.
    // The ledger is best-effort fork evidence for local-only branches and must
    // never abort a verified sync right before installing the candidate tip.
    let _ = repo.record(
        target,
        lineage,
        if target.local { &j.tracking } else { &old },
        &new,
    );
    if candidate != *head {
        repo.install(j, &candidate)?;
    } else {
        if !clean(root)? {
            return Err(Stop::Dirty);
        }
        repo.anchor(j)?;
    }
    out.status = status;
    if !ahead {
        out.replayed = changes.len() as u32;
    }
    Ok(())
}

/// Walk the captured remote history across manual fetches. In particular a
/// rewind's new tip may itself be an ancestor of the local branch.
fn old_line(repo: &Repo, j: &Journal, new: &str) -> SyncResult<String> {
    let root = &repo.root;
    let anchor = repo.last_anchor(&j.binding)?;
    if anchor.as_ref() == Some(&j.tracking) || ancestor(root, &j.head, new)? {
        return Ok(j.tracking.clone());
    }
    if j.reflog.first().is_some_and(|tip| tip != &j.tracking) {
        return Err(Stop::Base);
    }
    let mut newer = &j.tracking;
    for prior in j.reflog.iter().skip(1) {
        if !ancestor(root, prior, newer)? {
            if ancestor(root, prior, &j.head)? {
                return Ok(prior.clone());
            }
            // A prior fetch may have advanced O past the local fork before
            // the rewrite. Use that whole old run, excluding its remote tail.
            if let Some(base) = &anchor {
                if ancestor(root, base, prior)? && ancestor(root, base, &j.head)? {
                    return Ok(prior.clone());
                }
            }
        }
        if Some(prior) == anchor.as_ref() {
            break;
        }
        newer = prior;
    }
    if let Some(anchor) = anchor {
        if !ancestor(root, &anchor, &j.tracking)? && ancestor(root, &anchor, &j.head)? {
            return Ok(anchor);
        }
    } else if j.reflog.is_empty() && j.tracking != j.head {
        // Clone creates origin/main without a tracking reflog on some Git
        // versions. The initial local branch reflog still records its fork.
        let local = git(root, &["reflog", "show", "--format=%H", &j.branch])?;
        if local.lines().next_back() != Some(&j.tracking) {
            return Err(Stop::Base);
        }
    }
    Ok(j.tracking.clone())
}

/// Resolve a PR endpoint and token under the same profile binding as sync.
pub(crate) fn pull_endpoint(root: &Path) -> Result<(String, String)> {
    let binding = Binding::load(root, &Store::load()?)
        .context("sign in to this repository's origin first")?;
    if !binding.path.ends_with(".git") || binding.service {
        bail!("a GitFacet repository and user profile are required");
    }
    Ok((
        format!("{}{}/gitfacet/pulls", binding.origin, binding.path),
        binding.token(root)?,
    ))
}

/// Resolve the authenticated secrets endpoint under the exact clone binding.
pub(crate) fn secret_endpoint(root: &Path) -> Result<(String, String)> {
    let binding = Binding::load(root, &Store::load()?)
        .context("sign in to this repository's origin first")?;
    if !binding.path.ends_with(".git") || binding.service {
        bail!("a GitFacet repository and user profile are required");
    }
    Ok((
        format!("{}{}/gitfacet/secrets", binding.origin, binding.path),
        binding.token(root)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::fetch_stderr_indicates_access_unavailable;

    #[test]
    fn sync_never_uses_file_or_ext_even_with_permissive_config() {
        let root = std::env::current_dir().unwrap();
        for (protocol, url) in [("file", "file:///nonexistent"), ("ext", "ext::false")] {
            let out = super::command(&root)
                .env("LC_ALL", "C")
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", format!("protocol.{protocol}.allow"))
                .env("GIT_CONFIG_VALUE_0", "always")
                .args(["ls-remote", url])
                .stderr(std::process::Stdio::piped())
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr)
                .contains(&format!("transport '{protocol}' not allowed")));
        }
    }

    #[test]
    fn fetch_stderr_classifies_missing_ref_and_auth_failures_as_access_unavailable() {
        assert!(fetch_stderr_indicates_access_unavailable(
            "fatal: couldn't find remote ref refs/heads/feature/x\n",
            "refs/heads/feature/x"
        ));
        assert!(fetch_stderr_indicates_access_unavailable(
            "gfct: session expired for https://git.example.test; run `gfct auth login --url https://git.example.test`\nfatal: could not read Username for 'https://git.example.test': terminal prompts disabled\n",
            "refs/heads/feature/x"
        ));
        assert!(fetch_stderr_indicates_access_unavailable(
            "fatal: could not read Password for 'https://alice@git.example.test': terminal prompts disabled\n",
            "refs/heads/feature/x"
        ));
        assert!(fetch_stderr_indicates_access_unavailable(
            "fatal: Authentication failed for 'https://git.example.test/acme/repo.git/'\n",
            "refs/heads/feature/x"
        ));
        assert!(fetch_stderr_indicates_access_unavailable(
            "fatal: unable to access 'https://git.example.test/acme/repo.git/': The requested URL returned error: 401\n",
            "refs/heads/feature/x"
        ));
        assert!(fetch_stderr_indicates_access_unavailable(
            "fatal: unable to access 'https://git.example.test/acme/repo.git/': The requested URL returned error: 403\n",
            "refs/heads/feature/x"
        ));
    }

    #[test]
    fn fetch_stderr_keeps_transient_and_unrelated_errors_retryable() {
        assert!(!fetch_stderr_indicates_access_unavailable(
            "fatal: couldn't find remote ref refs/heads/other\n",
            "refs/heads/feature/x"
        ));
        assert!(!fetch_stderr_indicates_access_unavailable(
            "fatal: unable to access 'https://git.example.test/acme/repo.git/': The requested URL returned error: 503\n",
            "refs/heads/feature/x"
        ));
        assert!(!fetch_stderr_indicates_access_unavailable(
            "fatal: unable to access 'https://git.example.test/acme/repo.git/': Failed to connect to git.example.test port 443\n",
            "refs/heads/feature/x"
        ));
    }
}
