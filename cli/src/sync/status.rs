//! Local inspection. The only network operation is an explicit ls-remote.
use super::*;
use crate::login;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Args)]
pub struct StatusArgs {
    /// Compare branches with the advertised heads of origin without fetching.
    #[arg(long)]
    remote: bool,
    /// Print one machine-readable snapshot.
    #[arg(long)]
    json: bool,
}

#[derive(Serialize, Default)]
struct Dirty {
    clean: bool,
    staged: u32,
    unstaged: u32,
    untracked: u32,
}

fn dirt(root: &Path) -> Result<Dirty> {
    let output = local_command(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ])
        .output()?;
    if !output.status.success() {
        bail!("cannot inspect working tree");
    }
    let mut dirty = Dirty {
        clean: output.stdout.is_empty(),
        ..Dirty::default()
    };
    let mut entries = output.stdout.split(|b| *b == 0);
    while let Some(entry) = entries.next() {
        let [x, y, ..] = *entry else { continue };
        if x == b'?' {
            dirty.untracked += 1;
        } else {
            dirty.staged += u32::from(x != b' ');
            dirty.unstaged += u32::from(y != b' ');
            if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
                entries.next(); // The second name of a rename/copy is not another entry.
            }
        }
    }
    Ok(dirty)
}

#[derive(Serialize)]
struct Auth {
    configured: bool,
    profile: Option<String>,
    status: &'static str,
}

fn auth(root: &Path) -> Auth {
    let Some(entry) = guard::gateway(root) else {
        return Auth {
            configured: false,
            profile: None,
            status: "unconfigured",
        };
    };
    let profile = std::env::var("GF_PROFILE")
        .ok()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .or(entry.active);
    let host = profile.as_ref().and_then(|p| entry.profiles.get(p));
    let now = login::now();
    let status = match host.and_then(|h| h.id_token.as_deref()) {
        None | Some("") => "missing",
        Some(token) => match login::decode_claims(token).ok().and_then(|c| c.exp) {
            Some(exp) if exp > now + 120 => "valid",
            Some(exp) if exp > now => "expiring",
            _ => "expired",
        },
    };
    let profile = profile.filter(|p| {
        entry.profiles.contains_key(p)
            && crate::store::valid_profile_name(p)
            && !p.contains(['/', '\\'])
    });
    Auth {
        configured: true,
        profile,
        status,
    }
}

fn operation(repo: &Repo) -> Result<Option<&'static str>> {
    for (marker, name) in [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry_pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
        ("sequencer", "sequencer"),
        ("index.lock", "index_lock"),
    ] {
        if repo.git_dir.join(marker).try_exists()? {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

type Heads = BTreeMap<String, String>;

fn advertised(root: &Path) -> Result<Heads> {
    let mut cmd = command(root);
    crate::gitcmd::remote_options(&mut cmd, root)?;
    let output = cmd.args(["ls-remote", "--heads", "origin"]).output()?;
    if !output.status.success() {
        bail!("could not check origin");
    }
    let heads = String::from_utf8(output.stdout)?;
    Ok(heads
        .lines()
        .filter_map(|line| {
            let (oid, name) = line.split_once('\t')?;
            valid_oid(oid).then(|| (name.to_owned(), oid.to_owned()))
        })
        .collect())
}

#[derive(Serialize)]
struct BranchState {
    branch: String,
    current: bool,
    kind: &'static str,
    base: String,
    state: &'static str,
    ahead: Option<u32>,
    behind: Option<u32>,
    remote_checked: bool,
}

impl BranchState {
    fn compare(
        &mut self,
        repo: &Repo,
        local: &str,
        target: &Target,
        remote: Option<&Heads>,
    ) -> Result<&'static str> {
        let root = &repo.root;
        let tracking = guard::commit(root, &target.track).ok();
        let tip = if let Some(heads) = remote {
            let Some(live) = heads.get(&target.merge_ref) else {
                return Ok("diverged");
            };
            if guard::commit(root, live).is_err() {
                // ls-remote tells us the tip moved, but cannot prove ancestry
                // or supply counts for an object we have not fetched.
                return Ok(match tracking.as_deref() {
                    Some(t) if t == local => "behind",
                    Some(t) if guard::rewritten(repo, &target.track, local, t) => {
                        "rewrite_suspected"
                    }
                    _ => "diverged",
                });
            }
            live
        } else {
            tracking.as_ref().context("missing tracking tip")?
        };
        if local == tip {
            self.ahead = Some(0);
            self.behind = Some(0);
            return Ok("up_to_date");
        }
        if !git_test(root, &["merge-base", local, tip])?
            || guard::rewritten(repo, &target.track, local, tip)
            || (remote.is_some()
                && tracking.as_deref().is_some_and(|t| {
                    git_test(root, &["merge-base", "--is-ancestor", t, local]).ok() == Some(true)
                        && git_test(root, &["merge-base", "--is-ancestor", t, tip]).ok()
                            == Some(false)
                }))
        {
            return Ok("rewrite_suspected");
        }
        let counts = git(
            root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{local}...{tip}"),
            ],
        )?;
        let (ahead, behind) = counts.split_once('\t').context("missing counts")?;
        self.ahead = Some(ahead.parse()?);
        self.behind = Some(behind.parse()?);
        Ok(match (self.ahead, self.behind) {
            (Some(0), _) => "behind",
            (_, Some(0)) => "ahead",
            _ => "diverged",
        })
    }
}

#[derive(Serialize)]
struct Quarantine<'a> {
    id: &'a str,
    branch: Option<&'a str>,
    commits: usize,
    reason: Option<&'a str>,
}

#[derive(Serialize)]
struct Status<'a> {
    version: u8,
    operation: Option<&'static str>,
    dirty: Dirty,
    guard: &'static str,
    recovery_required: bool,
    auth: Auth,
    quarantine_count: usize,
    quarantines: Vec<Quarantine<'a>>,
    branches: Vec<BranchState>,
}

fn branches(
    repo: &Repo,
    records: &[quarantine::Record],
    remote: Option<&Heads>,
) -> Result<Vec<BranchState>> {
    let root = &repo.root;
    let current = git(root, &["symbolic-ref", "-q", "HEAD"]).ok();
    let listing = git_bytes(root, &["worktree", "list", "--porcelain", "-z"])?;
    let checked_out: BTreeSet<_> = listing
        .split(|b| *b == 0)
        .filter_map(|line| line.strip_prefix(b"branch "))
        .collect();
    let heads = git(
        root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname) %(objectname)",
            "refs/heads/",
        ],
    )?;
    let mut branches = Vec::new();
    for line in heads.lines() {
        let (reference, local) = line.split_once(' ').context("invalid branch")?;
        let name = reference
            .strip_prefix("refs/heads/")
            .context("invalid branch")?;
        let target = Target::resolve(root, name).ok();
        let mut row = BranchState {
            branch: name.into(),
            current: current.as_deref() == Some(reference),
            kind: match &target {
                Some(t) if t.local => "local_only",
                Some(_) => "tracked",
                None => "unsupported",
            },
            base: target.as_ref().map(Target::name).unwrap_or_default().into(),
            state: "unsupported",
            ahead: None,
            behind: None,
            remote_checked: remote.is_some(),
        };
        row.state = if records.iter().any(|r| r.name() == Some(name)) {
            "quarantined"
        } else if !row.current && checked_out.contains(reference.as_bytes()) {
            "worktree"
        } else {
            match &target {
                None => "unsupported",
                Some(t) if t.local => "local_only",
                Some(t) => row.compare(repo, local, t, remote).unwrap_or("unsupported"),
            }
        };
        branches.push(row);
    }
    Ok(branches)
}

impl Status<'_> {
    fn print(&self) {
        println!("Guard: {}", self.guard);
        if self.guard == "missing" {
            println!("Tip: run gfct setup");
        }
        println!(
            "Auth: {}  {}",
            self.auth.status,
            self.auth.profile.as_deref().unwrap_or_default()
        );
        if let Some(op) = self.operation {
            let advice = match op {
                "rebase" => "git rebase --abort && gfct sync",
                "merge" => "git merge --abort && gfct sync",
                "cherry_pick" => "git cherry-pick --abort && gfct sync",
                "revert" => "git revert --abort && gfct sync",
                "bisect" => "git bisect reset && gfct sync",
                "sequencer" => "finish or abort the current sequence before gfct sync",
                _ => "wait for Git to release the index lock before gfct sync",
            };
            println!("Operation: {op}. To cancel or recover: {advice}");
        }
        if self.recovery_required {
            println!("Interrupted sync. Run gfct sync to recover.");
        }
        println!(
            "Working tree: {} staged, {} unstaged, {} untracked",
            self.dirty.staged, self.dirty.unstaged, self.dirty.untracked
        );
        println!("Active quarantines: {}", self.quarantine_count);
        for q in &self.quarantines {
            println!(
                "  {}  {}  {} commits  {}",
                &q.id[..12],
                q.branch.unwrap_or("(unknown)"),
                q.commits,
                q.reason.unwrap_or("unknown")
            );
        }
        let width = self
            .branches
            .iter()
            .map(|r| r.branch.chars().count())
            .max()
            .unwrap_or(0);
        let mut sync = false;
        for row in &self.branches {
            let icon = match row.state {
                "up_to_date" | "ahead" | "local_only" => "✓",
                "worktree" | "unsupported" => "⊘",
                "quarantined" => "!",
                _ => {
                    sync = true;
                    "!"
                }
            };
            let current = if row.current { "*" } else { " " };
            let counts = match (row.ahead, row.behind) {
                (Some(a), Some(b)) if a > 0 || b > 0 => format!("  +{a} -{b}"),
                _ => String::new(),
            };
            println!(
                "{current} {icon} {:width$}  {}{counts}",
                row.branch, row.state
            );
        }
        if self.quarantine_count > 0 {
            println!("Next: gfct quarantine list");
        }
        if sync && self.operation.is_none() && !self.recovery_required {
            println!("Next: gfct sync");
        }
    }
}

pub fn run(args: StatusArgs) -> Result<()> {
    let repo = Repo::open().map_err(|_| anyhow::anyhow!("status requires a Git worktree"))?;
    let remote = args.remote.then(|| advertised(&repo.root)).transpose()?;
    let records = quarantine::records(&repo)?;
    let status = Status {
        version: 1,
        operation: operation(&repo)?,
        dirty: dirt(&repo.root)?,
        guard: setup::state(&repo)?,
        recovery_required: repo.journal().try_exists()?,
        auth: auth(&repo.root),
        quarantine_count: records.len(),
        quarantines: records
            .iter()
            .map(|r| Quarantine {
                id: &r.id,
                branch: r.branch.as_deref(),
                commits: r.commits.len(),
                reason: r.reason.as_deref(),
            })
            .collect(),
        branches: branches(&repo, &records, remote.as_ref())?,
    };
    if args.json {
        println!("{}", serde_json::to_string(&status)?);
    } else {
        status.print();
    }
    Ok(())
}
