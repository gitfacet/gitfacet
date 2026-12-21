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
    /// Sync all local branches, skipping branches in other worktrees.
    #[arg(long)]
    pub all: bool,
    /// Refuse interactive recovery and prompts.
    #[arg(long)]
    pub non_interactive: bool,
    /// Emit one stable machine-readable result.
    #[arg(long)]
    pub json: bool,
    /// Irreversibly expire all repository reflogs and prune unreachable objects,
    /// including unrelated work. Other refs and backups may retain data.
    #[arg(long)]
    pub purge_local: bool,
}

#[derive(Debug, Clone, Copy)]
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
        eprintln!("Purge permanently expires all repository reflogs and prunes unreachable objects, including unrelated work. Other refs and backups may retain data.");
    }
    let failure = sync(&args, &mut current, &mut branches, &mut purge).err();
    Ok(output::print(&args, &current, &mut branches, purge, failure)?.into())
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new("git");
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
        "core.hooksPath=/dev/null",
        "maintenance.auto=false",
        "gc.auto=0",
        "rebase.autoStash=false",
        "rebase.updateRefs=false",
        "rebase.rebaseMerges=false",
        "rerere.enabled=false",
        "merge.renames=false",
        "commit.gpgSign=false",
        "http.followRedirects=false",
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
    operations: Vec<String>,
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
            || acl::is_policy_file(path)
            || path.starts_with(".org/")
        {
            bail!("unsupported change");
        }
        changes.paths.push(path.to_owned());
        changes.operations.push(format!("{before} {after} {op}"));
    }
    if changes.paths.is_empty() {
        bail!("empty change");
    }
    Ok(changes)
}

fn visible(root: &Path, tip: &str, path: &str) -> Result<bool> {
    let entry = git_bytes(root, &["ls-tree", "-z", tip, "--", path])?;
    Ok(entry.starts_with(b"100644 blob ") || entry.starts_with(b"100755 blob "))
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

fn sync(
    args: &SyncArgs,
    current: &mut String,
    reports: &mut Vec<BranchReport>,
    purge: &mut &'static str,
) -> SyncResult<()> {
    let repo = Repo::open()?;
    let root = &repo.root;
    let _lock = repo.lock()?;
    let head = git(root, &["symbolic-ref", "--no-recurse", "HEAD"]).ok();
    let name = head
        .as_deref()
        .and_then(|reference| reference.strip_prefix("refs/heads/"));
    if let Some(name) = name {
        *current = name.to_owned();
    }
    let mut pending = repo.recover().map_err(|_| Stop::Recovery)?;
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
        "index.lock",
    ] {
        if repo.git_dir.join(marker).try_exists()? {
            return Err(Stop::Dirty);
        }
    }
    if !clean(root)? {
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
        return Err(Stop::Unsupported);
    }
    let mut branches = branches::discover(root, name.ok_or(Stop::Unsupported)?, args.all)?;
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
    for branch in branches {
        let mut report = branch.report();
        let isolated = branch.name != *current;
        let result = sync_branch(
            &repo,
            &branch,
            isolated,
            pending.take(),
            &mut report.outcome,
        );
        if let Err(stop) = result {
            report.outcome.fail(stop);
        }
        reports.push(report);
        // Never start the next branch or purge over an unresolved journal.
        if repo.journal().try_exists()? {
            return result.and(Err(Stop::Recovery));
        }
    }
    // Keep the public ordering stable even when resuming an interrupted branch.
    reports[..=resumed].rotate_left(1);
    if args.purge_local && reports.iter().all(|report| report.outcome.exit == 0) {
        repo.purge(purge)?;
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
    let fetch = command(root)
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
    let tmp = repo.tmp();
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
    Ok(tmp)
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
    if !ahead || target.local {
        for (pos, c) in originals.iter().enumerate() {
            if ancestor(root, c, &new)? {
                return pause(pos, "already_published", out);
            }
            let Ok(diff) = changed_paths(root, c) else {
                return pause(pos, "unsupported_change", out);
            };
            for path in &diff.paths {
                if !visible(root, &new, path)? {
                    return pause(pos, "unavailable_path", out);
                }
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
        // A creation is never an automatic replay, even when N happens to
        // contain a file at the destination of a rename.
        if let Some(pos) = changes
            .iter()
            .position(|diff| diff.operations.iter().any(|op| op.ends_with(" A")))
        {
            return pause(pos, "new_path", out);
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

#[cfg(test)]
mod tests {
    use super::fetch_stderr_indicates_access_unavailable;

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
