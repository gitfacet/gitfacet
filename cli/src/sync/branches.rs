//! Resolve only unambiguous origin upstreams. An incomplete configuration is
//! never permission to reinterpret a tracked branch as local-only.
use super::*;

const ORIGIN: &str = "refs/remotes/origin/";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub merge_ref: String,
    pub track: String,
    pub local: bool,
}

pub(super) fn default_branch(root: &Path) -> SyncResult<String> {
    let head = "refs/remotes/origin/HEAD";
    if !git_test(root, &["symbolic-ref", "-q", head])? {
        return Ok("main".into());
    }
    let track = git(root, &["symbolic-ref", "--no-recurse", head])?;
    track
        .strip_prefix(ORIGIN)
        .map(str::to_owned)
        .ok_or(Stop::Base)
}

fn setting(root: &Path, name: &str, key: &str) -> SyncResult<Option<String>> {
    let output = command(root)
        .args(["config", "-z", "--get-all", &format!("branch.{name}.{key}")])
        .output()?;
    if output.status.code() == Some(1) && output.stdout.is_empty() {
        return Ok(None);
    }
    let mut value = String::from_utf8(output.stdout).map_err(|_| Stop::Unsupported)?;
    if !output.status.success() || value.pop() != Some('\0') || value.contains('\0') {
        return Err(Stop::Unsupported);
    }
    Ok(Some(value))
}

impl Target {
    pub fn resolve(root: &Path, name: &str) -> SyncResult<Self> {
        let (merge_ref, local) = match (
            setting(root, name, "remote")?,
            setting(root, name, "merge")?,
        ) {
            (None, None) => (format!("refs/heads/{}", default_branch(root)?), true),
            (Some(remote), Some(merge)) if remote == "origin" => (merge, false),
            _ => return Err(Stop::Unsupported),
        };
        let remote_branch = merge_ref
            .strip_prefix("refs/heads/")
            .ok_or(Stop::Unsupported)?;
        git(root, &["check-ref-format", &merge_ref]).map_err(|_| Stop::Unsupported)?;
        let track = format!("{ORIGIN}{remote_branch}");
        // Never allow a symbolic destination to redirect a fetch.
        if remote_branch == "HEAD"
            || git_test(root, &["symbolic-ref", "-q", &track]).map_err(|_| Stop::Unsupported)?
        {
            return Err(Stop::Unsupported);
        }
        Ok(Self {
            merge_ref,
            track,
            local,
        })
    }

    pub fn name(&self) -> &str {
        &self.merge_ref["refs/heads/".len()..]
    }
}

#[derive(Clone)]
pub(super) struct Branch {
    pub name: String,
    pub target: SyncResult<Target>,
}

impl Branch {
    pub fn reference(&self) -> String {
        format!("refs/heads/{}", self.name)
    }

    pub fn report(&self) -> BranchReport {
        let (kind, base) = match &self.target {
            Ok(t) if t.local => ("local_only", t.name()),
            Ok(t) => ("tracked", t.name()),
            Err(_) => ("unsupported", ""),
        };
        BranchReport {
            branch: self.name.clone(),
            kind,
            base: base.to_owned(),
            outcome: SyncOutput::new(),
            worktree: None,
        }
    }
}

pub(super) fn discover(root: &Path, current: &str, all: bool) -> SyncResult<Vec<Branch>> {
    let names = if all {
        git(
            root,
            &[
                "for-each-ref",
                "--sort=refname",
                "--format=%(refname:lstrip=2)",
                "refs/heads/",
            ],
        )?
    } else {
        current.to_owned()
    };
    let mut branches: Vec<_> = names
        .lines()
        .map(|name| Branch {
            name: name.into(),
            target: Target::resolve(root, name),
        })
        .collect();
    if !branches.iter().any(|b| b.name == current) {
        return Err(Stop::Unsupported);
    }
    if all {
        let default = default_branch(root).ok();
        branches.sort_by_key(|b| match &b.target {
            Ok(t) if t.local => 2,
            Ok(t) if Some(t.name()) == default.as_deref() => 0,
            _ => 1,
        });
    }
    Ok(branches)
}

pub(super) fn ensure_free(root: &Path, branch: &str) -> SyncResult<()> {
    let listing = git_bytes(root, &["worktree", "list", "--porcelain", "-z"])?;
    if listing
        .split(|b| *b == 0)
        .any(|line| line.strip_prefix(b"branch ") == Some(branch.as_bytes()))
    {
        return Err(Stop::Worktree);
    }
    Ok(())
}

/// Return linked worktrees keyed by their checked-out branch. The current
/// checkout is excluded by canonical path so callers can handle it directly.
pub(super) fn linked_worktrees(
    root: &Path,
) -> SyncResult<std::collections::BTreeMap<String, PathBuf>> {
    let current = fs::canonicalize(root).map_err(|_| Stop::Unsupported)?;
    let bytes = git_bytes(root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    let mut result = std::collections::BTreeMap::new();
    for token in bytes.split(|byte| *byte == 0) {
        if token.is_empty() {
            if let (Some(path), Some(branch)) = (path.take(), branch.take()) {
                if fs::canonicalize(&path).ok().as_ref() != Some(&current) {
                    result.insert(branch, path);
                }
            }
            continue;
        }
        if let Some(value) = token.strip_prefix(b"worktree ") {
            path = Some(PathBuf::from(
                std::str::from_utf8(value).map_err(|_| Stop::Unsupported)?,
            ));
        } else if let Some(value) = token.strip_prefix(b"branch ") {
            branch = Some(
                std::str::from_utf8(value)
                    .map_err(|_| Stop::Unsupported)?
                    .to_owned(),
            );
        }
    }
    if let (Some(path), Some(branch)) = (path, branch) {
        if fs::canonicalize(&path).ok().as_ref() != Some(&current) {
            result.insert(branch, path);
        }
    }
    Ok(result)
}
