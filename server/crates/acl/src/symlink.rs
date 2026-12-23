//! Strictly intra-facet symbolic links (ADR-029). Pure, no I/O.
//!
//! This module is the single contract shared by push validation, projection, replay and the read
//! APIs. A link is usable only when:
//! - its target is a relative, normalized path that stays in the repository and never names a
//!   policy file ([`resolve_target`]);
//! - following it reaches a regular file through at most [`MAX_DEPTH`] links, without a cycle
//!   ([`resolve_chain`]);
//! - every reader of a link can read what it points to, hop by hop ([`Audience::covers`]).
//!
//! Links are never followed through a folder: each hop names a file of the tree itself, so a
//! linked folder is simply not a file.

use std::collections::BTreeMap;

use crate::push_policy::{fold, is_github_workflow_path, readers, universe, Readers};
use crate::resolve::{base_name, parent_dir};
use crate::Acl;

/// Longest accepted link target, in bytes.
pub const MAX_TARGET_BYTES: usize = 4096;

/// Most links followed before reaching the regular file, the first one included.
pub const MAX_DEPTH: usize = 8;

/// Why a target is refused, from its own bytes and the link's path only: telling it apart never
/// says anything about the rest of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    Empty,
    TooLong,
    Encoding,
    Control,
    Absolute,
    Escape,
    NotAFile,
    GitDir,
    Policy,
}

impl TargetError {
    pub fn explanation(self) -> &'static str {
        match self {
            TargetError::Empty => "symbolic link target is empty",
            TargetError::TooLong => "symbolic link target is longer than 4096 bytes",
            TargetError::Encoding => "symbolic link target must be valid UTF-8",
            TargetError::Control => "symbolic link target contains a control character",
            TargetError::Absolute => "symbolic link target must be relative, not absolute",
            TargetError::Escape => "symbolic link target leaves the repository",
            TargetError::NotAFile => "symbolic link target must name a file",
            TargetError::GitDir => "symbolic link target cannot go through .git",
            TargetError::Policy => {
                "symbolic link target cannot be a permissions, .org, CI or GitHub workflow file"
            }
        }
    }
}

/// An entry of the tree a link is resolved in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// Regular file (`100644` or `100755`).
    File,
    /// Symbolic link and its target; `None` when the target was not read (too long).
    Link(Option<Vec<u8>>),
    /// Anything else: submodule.
    Other,
}

/// Why a chain is refused. `NotAFile` covers a missing path, a folder and a submodule alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Broken {
    Target(TargetError),
    NotAFile,
    Cycle,
    TooDeep,
}

/// One step of [`follow`].
enum Step<K> {
    File,
    Link(K),
}

/// [`resolve_target`] of a link as read from a tree: `size` bytes, and `text` when they are short
/// enough and valid UTF-8.
pub(crate) fn resolve_read_target(
    link: &str,
    size: u64,
    text: Option<&str>,
) -> Result<String, TargetError> {
    if size > MAX_TARGET_BYTES as u64 {
        return Err(TargetError::TooLong);
    }
    resolve_target(link, text.ok_or(TargetError::Encoding)?.as_bytes())
}

/// Path a link points to, normalized from the repository root.
pub fn resolve_target(link: &str, target: &[u8]) -> Result<String, TargetError> {
    let parts = normalize(parent_dir(link).as_bytes(), target)?;
    let path = String::from_utf8(parts.join(&b'/')).map_err(|_| TargetError::Encoding)?;
    // The raw target too: a `.git` that `..` takes back out is still refused.
    let raw = std::str::from_utf8(target).map_err(|_| TargetError::Encoding)?;
    if raw.split('/').chain(path.split('/')).any(is_git_dir) {
        return Err(TargetError::GitDir);
    }
    if is_policy_path(&path) {
        return Err(TargetError::Policy);
    }
    Ok(path)
}

fn is_git_dir(part: &str) -> bool {
    fold(part) == ".git"
}

/// Components of `target` resolved from folder `dir` (`""` for the root). The result is never
/// empty and has no empty, `.` or `..` component.
fn normalize<'a>(dir: &'a [u8], target: &'a [u8]) -> Result<Vec<&'a [u8]>, TargetError> {
    let mut parts: Vec<&[u8]> = Vec::new();
    if !dir.is_empty() {
        parts.extend(dir.split(|b| *b == b'/'));
    }
    let depth = resolved_depth(parts.len(), target)?;
    for part in target.split(|b| *b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    debug_assert_eq!(parts.len(), depth);
    Ok(parts)
}

/// Number of components of the path `target` leads to from a folder `depth` levels below the
/// root, or why it is refused. Every byte-level refusal is decided here, without allocating, so
/// that Kani can explore it.
fn resolved_depth(mut depth: usize, target: &[u8]) -> Result<usize, TargetError> {
    if target.is_empty() {
        return Err(TargetError::Empty);
    }
    if target.len() > MAX_TARGET_BYTES {
        return Err(TargetError::TooLong);
    }
    let mut start = 0;
    let mut names_file = false;
    let mut refused = None;
    for at in 0..=target.len() {
        if at < target.len() {
            if target[at] <= 0x1f || target[at] == 0x7f {
                return Err(TargetError::Control);
            }
            if target[at] != b'/' {
                continue;
            }
        }
        let len = at - start;
        let dots = len <= 2 && (start..at).all(|i| target[i] == b'.');
        names_file = !dots;
        match len {
            0 if at == 0 => refused = refused.or(Some(TargetError::Absolute)),
            0 => refused = refused.or(Some(TargetError::NotAFile)),
            1 if dots => {}
            2 if dots => match depth.checked_sub(1) {
                Some(up) => depth = up,
                None => refused = refused.or(Some(TargetError::Escape)),
            },
            _ => depth += 1,
        }
        start = at + 1;
    }
    match refused {
        Some(why) => Err(why),
        None if names_file => Ok(depth),
        None => Err(TargetError::NotAFile),
    }
}

/// Files a link can neither be nor reach: the rules, the directory and the CI definitions, in any
/// case or Unicode form.
pub fn is_policy_path(path: &str) -> bool {
    let parts: Vec<String> = path.split('/').map(fold).collect();
    parts.first().is_some_and(|p| p == ".org")
        || parts.iter().any(|p| p == ".permissions")
        || parts
            .windows(2)
            .any(|w| w[0] == ".gitfacet" && w[1] == "ci.yaml")
        || is_github_workflow_path(path)
}

/// Nodes of the longest chain: [`MAX_DEPTH`] links and their file.
const MAX_NODES: usize = MAX_DEPTH + 1;

/// Nodes from `start` to the regular file it leads to, both included, followed by `None`.
/// `NODES` bounds the chain; it is a parameter so that Kani can explore a smaller one.
fn follow<K: PartialEq, E, const NODES: usize>(
    start: K,
    mut next: impl FnMut(&K) -> Result<Result<Step<K>, Broken>, E>,
) -> Result<Result<[Option<K>; NODES], Broken>, E> {
    let mut chain = [const { None }; NODES];
    let mut node = start;
    for at in 0..NODES {
        let step = next(&node)?;
        chain[at] = Some(node);
        node = match step {
            Ok(Step::File) => return Ok(Ok(chain)),
            Ok(Step::Link(to)) => to,
            Err(broken) => return Ok(Err(broken)),
        };
        if chain[..=at].iter().any(|seen| seen.as_ref() == Some(&node)) {
            return Ok(Err(Broken::Cycle));
        }
    }
    Ok(Err(Broken::TooDeep))
}

/// Every path from `link` to the regular file it reaches, both included. `lookup` reads the entry
/// at a path of one single tree; it returns `None` for a missing path or a folder.
///
/// The outer error is a failed lookup, the inner one an unusable link.
pub fn resolve_chain<E>(
    link: &str,
    mut lookup: impl FnMut(&str) -> Result<Option<Node>, E>,
) -> Result<Result<Vec<String>, Broken>, E> {
    if is_policy_path(link) {
        return Ok(Err(Broken::Target(TargetError::Policy)));
    }
    let chain = follow::<_, E, MAX_NODES>(link.to_string(), |path| {
        Ok(match lookup(path)? {
            Some(Node::File) => Ok(Step::File),
            Some(Node::Link(Some(target))) => resolve_target(path, &target)
                .map(Step::Link)
                .map_err(Broken::Target),
            Some(Node::Link(None)) => Err(Broken::Target(TargetError::TooLong)),
            Some(Node::Other) | None => Err(Broken::NotAFile),
        })
    })?;
    Ok(chain.map(|nodes| nodes.into_iter().flatten().collect()))
}

/// Readers of the paths of one state of the rules.
pub struct Audience<'a> {
    acl: &'a Acl,
    universe: std::collections::BTreeSet<String>,
    /// Folder, and file name when a `files:` rule names it: the files of a folder share readers.
    memo: BTreeMap<(String, Option<String>), Readers>,
}

impl<'a> Audience<'a> {
    pub fn new(acl: &'a Acl) -> Self {
        Self {
            acl,
            universe: universe(acl),
            memo: BTreeMap::new(),
        }
    }

    fn readers(&mut self, path: &str) -> Readers {
        let (dir, name) = (parent_dir(path), base_name(path));
        let own = self
            .acl
            .perms
            .get(dir)
            .is_some_and(|p| p.files.contains_key(name));
        self.memo
            .entry((dir.to_string(), own.then(|| name.to_string())))
            .or_insert_with(|| readers(self.acl, &self.universe, path))
            .clone()
    }

    /// `readers(hop) ⊆ readers(next hop)` all along the chain: whoever sees a link sees what it
    /// points to, so a link never tells anyone about a file they cannot read.
    pub fn covers(&mut self, chain: &[String]) -> bool {
        chain
            .windows(2)
            .all(|hop| self.readers(&hop[0]).subset_of(&self.readers(&hop[1])))
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn is_name(part: &[u8]) -> bool {
        !matches!(part, b"" | b"." | b"..")
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_symlink_target_normalization_is_canonical() {
        let target = kani::any::<[u8; 4]>();
        let depth = kani::any::<u8>() as usize;
        let result = resolved_depth(depth, &target);
        if let Ok(resolved) = result {
            assert!(target[0] != b'/');
            // Ends with a name, so the result is never the root nor a folder written as such.
            assert!(resolved >= 1);
            let last = (0..4)
                .rev()
                .find(|i| target[*i] == b'/')
                .map_or(0, |i| i + 1);
            assert!(is_name(&target[last..]));
            for i in 0..4 {
                assert!(target[i] > 0x1f && target[i] != 0x7f);
                assert!(i == 0 || target[i] != b'/' || target[i - 1] != b'/');
            }
        }
        kani::cover!(result == Ok(depth + 2));
        kani::cover!(result == Err(TargetError::Control));
        kani::cover!(result == Err(TargetError::NotAFile));
    }

    /// Reads the target from its end: a `..` cancels the name before it, and those left over
    /// climb out of the folder.
    #[kani::proof]
    #[kani::unwind(7)]
    fn kani_symlink_target_stays_in_repository() {
        let target = kani::any::<[u8; 5]>();
        let depth = kani::any::<u8>() as usize;
        let (mut names, mut up, mut end) = (0, 0, 5);
        for i in (0..=5).rev() {
            if i > 0 && target[i - 1] != b'/' {
                continue;
            }
            let part = &target[i..end.max(i)];
            if part == b".." {
                up += 1;
            } else if is_name(part) && up > 0 {
                up -= 1;
            } else if is_name(part) {
                names += 1;
            }
            end = i.saturating_sub(1);
        }
        let result = resolved_depth(depth, &target);
        match result {
            Ok(resolved) => assert!(up <= depth && resolved == depth - up + names),
            Err(TargetError::Escape) => assert!(up > depth),
            Err(_) => {}
        }
        kani::cover!(result == Err(TargetError::Escape) && depth == 1);
        kani::cover!(result == Ok(1) && depth == 1);
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_symlink_chain_is_bounded_and_acyclic() {
        // Any graph of five nodes: each is a file (5), broken (6), or a link to another node.
        // At most three links, instead of MAX_DEPTH.
        const LINKS: usize = 3;
        const FILE: u8 = 5;
        let graph = kani::any::<[u8; 5]>();
        for next in graph {
            kani::assume(next <= 6);
        }
        let start = kani::any::<u8>();
        kani::assume(start < 5);
        let result = follow::<u8, std::convert::Infallible, { LINKS + 1 }>(start, |node| {
            Ok(match graph[*node as usize] {
                FILE => Ok(Step::File),
                6 => Err(Broken::NotAFile),
                to => Ok(Step::Link(to)),
            })
        });
        let Ok(result) = result;
        // Reference: walk at most LINKS links, without looking for a cycle.
        let mut node = start;
        let mut links = 0;
        while links < LINKS && graph[node as usize] < FILE {
            node = graph[node as usize];
            links += 1;
        }
        assert_eq!(result.is_ok(), graph[node as usize] == FILE);
        if let Ok(chain) = &result {
            assert_eq!(chain[0], Some(start));
            assert_eq!(chain[links], Some(node));
            assert!(links == LINKS || chain[links + 1].is_none());
        }
        kani::cover!(result.is_ok() && links == LINKS);
        kani::cover!(result == Err(Broken::Cycle));
        kani::cover!(result == Err(Broken::TooDeep));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    fn target(link: &str, to: &str) -> Result<String, TargetError> {
        resolve_target(link, to.as_bytes())
    }

    type Tree = BTreeMap<String, Node>;

    fn tree(entries: &[(&str, Option<&str>)]) -> Tree {
        entries
            .iter()
            .map(|(path, to)| {
                let node = to.map_or(Node::File, |t| Node::Link(Some(t.as_bytes().to_vec())));
                (path.to_string(), node)
            })
            .collect()
    }

    fn chain(tree: &Tree, link: &str) -> Result<Vec<String>, Broken> {
        resolve_chain(link, |p| Ok::<_, Infallible>(tree.get(p).cloned())).unwrap()
    }

    #[test]
    fn symlink_targets_resolve_from_the_links_folder() {
        assert_eq!(target("a", "b"), Ok("b".into()));
        assert_eq!(target("a/b/link", "../c.md"), Ok("a/c.md".into()));
        assert_eq!(target("a/b/link", "./x/../../../r.md"), Ok("r.md".into()));
        assert_eq!(target("link", "dir/été.md"), Ok("dir/été.md".into()));
        assert_eq!(target("link", "..hidden/...x"), Ok("..hidden/...x".into()));
    }

    #[test]
    fn symlink_targets_outside_the_contract_are_refused() {
        use TargetError::*;
        for (to, why) in [
            ("", Empty),
            ("/etc/passwd", Absolute),
            ("../../x", Escape),
            ("../x/../../../a/f", Escape),
            ("a\0b", Control),
            ("a\nb", Control),
            ("a\x7fb", Control),
            (".", NotAFile),
            ("..", NotAFile),
            ("x/", NotAFile),
            ("x//y", NotAFile),
            ("x/.", NotAFile),
            (".git/config", GitDir),
            ("../.GIT/config", GitDir),
            ("x/.Git", GitDir),
            (".git/../x", GitDir),
            ("../.org/users.yaml", Policy),
            ("../.ORG/users.yaml", Policy),
            ("../.org", Policy),
            (".permissions", Policy),
            ("../.permissions", Policy),
            (".Permissions", Policy),
            ("../.gitfacet/ci.yaml", Policy),
            (".gitfacet/CI.yaml", Policy),
            ("../.github/workflows/ci.yml", Policy),
            ("../.GitHub/Workflows/ci.yml", Policy),
            ("../.github/workflows", Policy),
        ] {
            assert_eq!(target("a/link", to), Err(why), "{to:?}");
        }
        // Only the repository's own policy files: these are ordinary paths.
        assert!(target("a/link", ".org/x").is_ok());
        assert!(target("a/link", ".github/workflows/ci.yml").is_ok());
        assert_eq!(resolve_target("link", b"a\xff"), Err(Encoding));
        assert!(resolve_target("link", &[b'a'; MAX_TARGET_BYTES]).is_ok());
        assert_eq!(
            resolve_target("link", &[b'a'; MAX_TARGET_BYTES + 1]),
            Err(TooLong)
        );
    }

    #[test]
    fn symlink_chains_reach_a_regular_file_within_the_depth() {
        let mut t = tree(&[("f", None), ("d/1", Some("../f"))]);
        assert_eq!(chain(&t, "d/1"), Ok(vec!["d/1".into(), "f".into()]));
        for i in 2..=9 {
            t.insert(
                format!("d/{i}"),
                Node::Link(Some((i - 1).to_string().into_bytes())),
            );
        }
        assert_eq!(chain(&t, "d/8").unwrap().len(), MAX_DEPTH + 1);
        assert_eq!(chain(&t, "d/9"), Err(Broken::TooDeep));
    }

    #[test]
    fn symlink_chains_that_never_reach_a_regular_file_are_refused() {
        let mut t = tree(&[
            ("a", Some("b")),
            ("b", Some("a")),
            ("self", Some("self")),
            ("missing", Some("nope")),
            ("folder", Some("dir")),
            ("dir/f", None),
            ("module", Some("sub")),
            ("through", Some("folder/f")),
            ("indirect", Some("evil")),
            ("evil", Some("/etc/passwd")),
            (".gitfacet/ci.yaml", Some("../dir/f")),
        ]);
        t.insert("sub".into(), Node::Other);
        t.insert("long".into(), Node::Link(None));
        for (link, why) in [
            ("a", Broken::Cycle),
            ("self", Broken::Cycle),
            ("missing", Broken::NotAFile),
            ("folder", Broken::NotAFile),
            ("module", Broken::NotAFile),
            ("through", Broken::NotAFile),
            ("indirect", Broken::Target(TargetError::Absolute)),
            ("long", Broken::Target(TargetError::TooLong)),
            (".gitfacet/ci.yaml", Broken::Target(TargetError::Policy)),
        ] {
            assert_eq!(chain(&t, link), Err(why), "{link}");
        }
    }

    #[test]
    fn symlink_audience_is_checked_at_every_hop() {
        let acl = Acl::from_files([
            (
                ".org/users.yaml",
                "version: 2\nusers:\n  root: {email: r@e.c}\n  bob: {email: b@e.c}\n  eve: {email: e@e.c}\n",
            ),
            (
                ".permissions",
                "version: 2\ngrants:\n  root: admin\n  '@all': read\n",
            ),
            (
                "team/.permissions",
                "version: 2\ninherit: false\ngrants:\n  root: admin\n  bob: read\n",
            ),
            (
                "secret/.permissions",
                "version: 2\ninherit: false\ngrants:\n  root: admin\n",
            ),
            (
                "mixed/.permissions",
                "version: 2\nfiles:\n  hidden.md:\n    inherit: false\n    grants:\n      root: read\n",
            ),
        ])
        .unwrap();
        let mut audience = Audience::new(&acl);
        let mut covers = |paths: &[&str]| {
            let chain: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            audience.covers(&chain)
        };
        assert!(covers(&["public", "other"]));
        assert!(covers(&["team/link", "public"]));
        assert!(!covers(&["public", "team/f"]));
        assert!(!covers(&["public", "secret/f"]));
        assert!(!covers(&["public", "team/link", "public2"]));
        assert!(!covers(&["team/link", "secret/link", "public"]));
        assert!(covers(&["mixed/a", "mixed/b"]));
        assert!(!covers(&["mixed/a", "mixed/hidden.md"]));
        assert!(covers(&["mixed/hidden.md", "mixed/a"]));
    }
}
