//! Keep the single-branch wire format independent of batch presentation.
use super::*;

#[derive(Debug, Serialize)]
pub(super) struct SyncOutput {
    pub status: &'static str,
    pub exit: u8,
    pub transition: Option<&'static str>,
    pub old_remote: Option<String>,
    pub new_remote: Option<String>,
    pub replayed: u32,
    pub quarantine_ref: Option<String>,
    pub action: &'static str,
}

impl SyncOutput {
    pub fn new() -> Self {
        Self {
            status: "unchanged",
            exit: 0,
            transition: None,
            old_remote: None,
            new_remote: None,
            replayed: 0,
            quarantine_ref: None,
            action: "none",
        }
    }

    pub fn fail(&mut self, stop: Stop) {
        (self.exit, self.status, self.action) = stop.report();
    }

    fn count(&self) -> String {
        let n = self.replayed;
        let suffix = if n == 1 { "" } else { "s" };
        format!("{n} commit{suffix} replayed")
    }

    fn guidance(&self, name: &str) {
        if let (Some(reference), Some(old)) = (&self.quarantine_ref, &self.old_remote) {
            eprintln!("{name}: Your original commits are safe. Inspect them and rebuild only reviewed changes on the new tip. Keep the review branch private.");
            eprintln!("  git log {old}..{reference}");
            eprintln!("  git branch private-review {reference}");
            return;
        }
        let advice = match self.status {
            "dirty" => "Finish any Git operation and commit or manually stash changes, including untracked files. Check for ignored files that would be overwritten.",
            "skipped_worktree" => "Use git worktree list, then run gfct sync in that worktree.",
            "skipped_parent" => "Fix the parent branch, then run gfct sync again.",
            "access_unavailable" => "Check gfct auth whoami and confirm you still have access to the origin branch.",
            "base_unknown" => "Inspect git reflog and git log --graph --all. Verify the fork point and rebuild your local commits on a fresh branch if needed.",
            "retry_later" => "Wait for other Git operations to finish, check connectivity, then try again.",
            "recovery_required" => "Preserve your checkout. Inspect gfct-sync/journal.json and refs/gitfacet/sync/ in the common Git directory before resuming with the same sync command.",
            "unsupported" => "Use a full GitFacet clone on a local branch. Check git branch -vv, origin, and gateway support for replay checks.",
            "error" => "Check git status, repository permissions and available disk space.",
            "purge_incomplete" => "Inspect backups, linked worktrees and shared object stores. For active quarantines run gfct quarantine list, then gfct quarantine drop <id> after review.",
            _ => return,
        };
        eprintln!("{name}: {advice}");
    }
}

#[derive(Serialize)]
pub(super) struct BranchReport {
    pub branch: String,
    pub kind: &'static str,
    #[serde(flatten)]
    pub outcome: SyncOutput,
    #[serde(skip)]
    pub base: String,
    #[serde(skip)]
    pub worktree: Option<std::path::PathBuf>,
}

impl BranchReport {
    fn summary(&self, width: usize) {
        let out = &self.outcome;
        let (mark, label) = match out.status {
            "skipped_worktree" => ("⊘", "skipped (checked out in another worktree)".into()),
            "skipped_parent" => (
                "⊘",
                format!("skipped (parent {} did not sync cleanly)", self.base),
            ),
            "quarantined" => (
                "!",
                format!(
                    "quarantined ({})",
                    out.quarantine_ref.as_deref().unwrap_or_default()
                ),
            ),
            _ if out.exit != 0 => ("!", out.status.to_owned()),
            "rebased" if self.kind == "local_only" => ("✓", format!("rebased onto {}", self.base)),
            _ if out.transition == Some("rewrite") => ("✓", "rewritten".into()),
            "fast_forwarded" => ("✓", "fast_forward".into()),
            _ => ("✓", out.status.to_owned()),
        };
        let count = if out.replayed == 0 {
            String::new()
        } else {
            format!(" ({})", out.count())
        };
        println!("{mark} {:width$} — {label}{count}", self.branch);
    }
}

pub(super) fn print(
    args: &SyncArgs,
    current: &str,
    branches: &mut [BranchReport],
    purge: &str,
    failure: Option<Stop>,
) -> Result<u8> {
    let mut global = SyncOutput::new();
    let all_mode = !args.current;
    if !all_mode {
        let out = branches
            .first_mut()
            .map(|b| &mut b.outcome)
            .unwrap_or(&mut global);
        if let Some(stop) = failure {
            out.fail(stop);
        }
        if args.json {
            #[derive(Serialize)]
            struct Single<'a> {
                version: u8,
                #[serde(flatten)]
                outcome: &'a SyncOutput,
                purge: &'a str,
            }
            println!(
                "{}",
                serde_json::to_string(&Single {
                    version: 1,
                    outcome: out,
                    purge
                })?
            );
        } else {
            println!(
                "{current}: {} ({}, {})",
                out.status,
                out.transition.unwrap_or("transition unknown"),
                out.count()
            );
            out.guidance(current);
        }
        return Ok(out.exit);
    }
    if let Some(stop) = failure {
        global.fail(stop);
    }
    let exit = branches
        .iter()
        .map(|b| b.outcome.exit)
        .max()
        .unwrap_or(0)
        .max(global.exit);
    let status = if failure.is_some() {
        global.status
    } else if exit == 0 {
        "ok"
    } else {
        "incomplete"
    };
    if args.json {
        println!(
            "{}",
            serde_json::json!({
                "version":1, "mode":"all", "status":status, "exit":exit, "purge":purge, "branches":branches
            })
        );
    } else {
        let width = branches
            .iter()
            .map(|b| b.branch.chars().count())
            .max()
            .unwrap_or(0);
        for b in branches.iter() {
            b.summary(width);
        }
        for b in branches.iter() {
            b.outcome.guidance(&b.branch);
            if b.outcome.status == "skipped_worktree" {
                if let Some(path) = &b.worktree {
                    eprintln!("  Run: cd {} && gfct sync", path.display());
                }
            }
        }
        if failure.is_some() {
            eprintln!("gfct sync --all: {status}");
            global.guidance("gfct sync");
        }
        if args.purge_local {
            eprintln!("Local purge: {purge}");
        }
    }
    Ok(exit)
}
