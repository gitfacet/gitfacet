//! Strictly intra-facet symbolic links (ADR-029). Pure, no I/O.
//!
//! This module is the single contract shared by push validation, projection, replay and the read
//! APIs. A link is usable only when:
//! - its target is a relative, normalized path that stays in the repository and never names a
//!   policy file ([`resolve_target`]);
//! - following it reaches a regular file through at most [`MAX_DEPTH`] links, without a cycle, or
//!   leads straight to a folder that holds nothing but plain files ([`resolve_chain`],
//!   [`is_plain`]);
//! - every reader of a link can read what it points to, hop by hop; a link to a folder and
//!   everything below that folder have exactly the same readers ([`Audience::covers`]).
//!
//! Links are never followed through a folder: each hop names an entry of the tree itself, so a
//! path below a linked folder is simply missing.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

use crate::push_policy::{
    descendant_bounds, fold, is_github_workflow_path, prefixes, readers, universe, Readers,
};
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
            TargetError::NotAFile => {
                "symbolic link target must end with the name of a file or folder, without a trailing or double slash"
            }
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
    /// Folder a link may lead to: not empty, and everything below it [`is_plain`].
    Folder,
    /// Symbolic link and its target; `None` when the target was not read (too long).
    Link(Option<Vec<u8>>),
    /// Anything else: submodule.
    Other,
}

/// Whether a linked folder may hold the entry at `path`, at any depth: a regular file that is no
/// policy file. Without a `.permissions`, the whole folder has the same readers; without a link,
/// walking it can neither loop nor leave it.
pub fn is_plain(path: &str, regular_file: bool) -> bool {
    regular_file && !is_policy_path(path)
}

/// What a link goes through, itself included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chain {
    /// From the link to the regular file it reaches.
    File(Vec<String>),
    /// A link and the folder it names: a folder is never reached through a second link.
    Folder([String; 2]),
}

impl Chain {
    pub fn hops(&self) -> &[String] {
        match self {
            Chain::File(hops) => hops,
            Chain::Folder(hops) => hops,
        }
    }
}

/// Why a chain is refused. `NotAFile` covers alike a missing path, a submodule, a folder no link
/// may lead to and a folder reached through a second link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Broken {
    Target(TargetError),
    NotAFile,
    Cycle,
    TooDeep,
}

/// One step of [`follow`].
enum Step<K> {
    /// A file or a folder: nothing to follow.
    End,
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

/// Nodes of the longest chain: [`MAX_DEPTH`] links and what they lead to.
const MAX_NODES: usize = MAX_DEPTH + 1;

/// Nodes from `start` to the end it leads to, both included, followed by `None`.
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
            Ok(Step::End) => return Ok(Ok(chain)),
            Ok(Step::Link(to)) => to,
            Err(broken) => return Ok(Err(broken)),
        };
        if chain[..=at].iter().any(|seen| seen.as_ref() == Some(&node)) {
            return Ok(Err(Broken::Cycle));
        }
    }
    Ok(Err(Broken::TooDeep))
}

/// Every path from `link` to the file or folder it reaches, both included. `lookup` reads the
/// entry at a path of one single tree; it returns `None` for a missing path and for a folder no
/// link may lead to.
///
/// The outer error is a failed lookup, the inner one an unusable link.
pub fn resolve_chain<E>(
    link: &str,
    mut lookup: impl FnMut(&str) -> Result<Option<Node>, E>,
) -> Result<Result<Chain, Broken>, E> {
    if is_policy_path(link) {
        return Ok(Err(Broken::Target(TargetError::Policy)));
    }
    let mut folder = false;
    let nodes = follow::<_, E, MAX_NODES>(link.to_string(), |path| {
        Ok(match lookup(path)? {
            Some(Node::File) => Ok(Step::End),
            Some(Node::Folder) => {
                folder = true;
                Ok(Step::End)
            }
            Some(Node::Link(Some(target))) => resolve_target(path, &target)
                .map(Step::Link)
                .map_err(Broken::Target),
            Some(Node::Link(None)) => Err(Broken::Target(TargetError::TooLong)),
            Some(Node::Other) | None => Err(Broken::NotAFile),
        })
    })?;
    Ok(nodes.and_then(|nodes| {
        let hops: Vec<String> = nodes.into_iter().flatten().collect();
        if folder {
            // Exactly the link and its folder.
            let hops = hops.try_into().map_err(|_| Broken::NotAFile)?;
            return Ok(Chain::Folder(hops));
        }
        Ok(Chain::File(hops))
    }))
}

/// One tree known by the list of its paths, for the push check and `gfct validate`.
pub(crate) struct LinkTree<'a> {
    /// Every path of the tree, links and submodules included.
    paths: BTreeSet<&'a str>,
    /// Links and submodules.
    special: BTreeMap<String, Node>,
    /// Folders looked up so far, and whether a link may lead there.
    folders: BTreeMap<String, bool>,
}

impl<'a> LinkTree<'a> {
    pub(crate) fn new(paths: BTreeSet<&'a str>, special: BTreeMap<String, Node>) -> Self {
        Self {
            paths,
            special,
            folders: BTreeMap::new(),
        }
    }

    pub(crate) fn special(&self) -> &BTreeMap<String, Node> {
        &self.special
    }

    /// Adds, replaces or (`None`) removes the entry at `path`.
    pub(crate) fn set(&mut self, path: &'a str, node: Option<Node>) {
        for folder in prefixes(path) {
            self.folders.remove(folder);
        }
        if node.is_some() {
            self.paths.insert(path);
        } else {
            self.paths.remove(path);
        }
        match node {
            None | Some(Node::File) => self.special.remove(path),
            Some(node) => self.special.insert(path.to_string(), node),
        };
    }

    fn node(&mut self, path: &str) -> Option<Node> {
        if let Some(node) = self.special.get(path) {
            return Some(node.clone());
        }
        if self.paths.contains(path) {
            return Some(Node::File);
        }
        let linkable = match self.folders.get(path) {
            Some(known) => *known,
            None => {
                let linkable = self.is_linkable_folder(path);
                self.folders.insert(path.to_string(), linkable);
                linkable
            }
        };
        linkable.then_some(Node::Folder)
    }

    fn is_linkable_folder(&self, path: &str) -> bool {
        let (lower, upper) = descendant_bounds(path);
        let below = (
            Bound::Included(lower.as_str()),
            Bound::Excluded(upper.as_str()),
        );
        let mut files = self.paths.range::<str, _>(below).peekable();
        files.peek().is_some()
            && files.all(|file| is_plain(file, true))
            && self.special.range::<str, _>(below).next().is_none()
    }

    pub(crate) fn chain(&mut self, link: &str) -> Result<Chain, Broken> {
        let chain = resolve_chain(link, |p| Ok::<_, std::convert::Infallible>(self.node(p)));
        let Ok(chain) = chain;
        chain
    }

    /// Links of the tree whose whole chain is usable under `acl`.
    pub(crate) fn usable(&mut self, acl: &Acl) -> BTreeMap<String, Chain> {
        let mut audience = Audience::new(acl);
        let links: Vec<String> = self
            .special
            .iter()
            .filter(|(_, node)| matches!(node, Node::Link(_)))
            .map(|(link, _)| link.clone())
            .collect();
        links
            .into_iter()
            .filter_map(|link| {
                let chain = self.chain(&link).ok()?;
                audience.covers(&chain).then_some((link, chain))
            })
            .collect()
    }
}

/// Whether `acl` holds rules for `folder` itself or anything below it. Without any, every path of
/// the folder has the same readers, now and for the files to come.
fn has_own_rules(acl: &Acl, folder: &str) -> bool {
    let (lower, upper) = descendant_bounds(folder);
    acl.perms.contains_key(folder)
        || acl
            .perms
            .range::<str, _>((
                Bound::Included(lower.as_str()),
                Bound::Excluded(upper.as_str()),
            ))
            .next()
            .is_some()
}

/// Readers of the paths of one state of the rules.
pub struct Audience<'a> {
    acl: &'a Acl,
    universe: BTreeSet<String>,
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
    ///
    /// A folder is held to more, since its content changes without the link: no rule of its own,
    /// at any depth, and exactly the readers of the link.
    pub fn covers(&mut self, chain: &Chain) -> bool {
        match chain {
            Chain::File(hops) => hops
                .windows(2)
                .all(|hop| self.readers(&hop[0]).subset_of(&self.readers(&hop[1]))),
            Chain::Folder([link, folder]) => {
                // With a trailing slash, the readers of what the folder holds.
                !has_own_rules(self.acl, folder)
                    && self.readers(link) == self.readers(&format!("{folder}/"))
            }
        }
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
                FILE => Ok(Step::End),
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

    fn resolve(tree: &Tree, link: &str) -> Result<Chain, Broken> {
        resolve_chain(link, |p| Ok::<_, Infallible>(tree.get(p).cloned())).unwrap()
    }

    fn chain(tree: &Tree, link: &str) -> Result<Vec<String>, Broken> {
        resolve(tree, link).map(|chain| chain.hops().to_vec())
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

    fn folder(link: &str, folder: &str) -> Result<Chain, Broken> {
        Ok(Chain::Folder([link.into(), folder.into()]))
    }

    #[test]
    fn symlink_leads_to_a_folder_only_directly() {
        let mut t = tree(&[
            ("direct", Some("dir")),
            ("second", Some("direct")),
            ("third", Some("second")),
            ("through", Some("direct/f")),
            ("dir/f", None),
        ]);
        t.insert("dir".into(), Node::Folder);
        assert_eq!(resolve(&t, "direct"), folder("direct", "dir"));
        for link in ["second", "third", "through"] {
            assert_eq!(resolve(&t, link), Err(Broken::NotAFile), "{link}");
        }
        // A folder is not a link itself.
        assert_eq!(resolve(&t, "dir"), Err(Broken::NotAFile));
    }

    #[test]
    fn symlink_reaches_a_folder_of_plain_files_only() {
        let paths = [
            "plain/a/b/f",
            "plain/f",
            "plain.d/.permissions",
            "plain-/link",
            "rules/a/.permissions",
            "rules/f",
            "variant/a/.Permissions",
            "linked/a/link",
            "linked/f",
            "nested/a/module",
            "nested/f",
            ".gitfacet/ci.yaml",
            ".gitfacet/f",
            ".org/users.yaml",
            "links/up",
        ];
        let targets = [
            ("plain", true),
            ("plain/a", true),
            // The files next to it do not count: these names sort before `plain/`.
            ("plain.d", false),
            ("plain-", false),
            ("rules", false),
            ("rules/a", false),
            ("variant", false),
            ("linked", false),
            ("linked/a", false),
            ("nested", false),
            (".gitfacet", false),
            (".org", false),
            ("links", false),
            ("missing", false),
            ("plai", false),
        ];
        let mut special = tree(&[
            ("plain-/link", Some("../plain/f")),
            ("linked/a/link", Some("../f")),
            ("links/up", Some("../links")),
        ]);
        special.insert("nested/a/module".into(), Node::Other);
        let names: Vec<String> = (0..targets.len()).map(|i| format!("to/{i}")).collect();
        for (name, (target, _)) in names.iter().zip(targets) {
            let to = format!("../{target}").into_bytes();
            special.insert(name.clone(), Node::Link(Some(to)));
        }
        let all = paths.into_iter().chain(names.iter().map(String::as_str));
        let mut tree = LinkTree::new(all.collect(), special);
        for (name, (target, usable)) in names.iter().zip(targets) {
            let chain = tree.chain(name);
            if usable {
                assert_eq!(chain, folder(name, target));
            } else {
                assert!(chain.is_err(), "{target}: {chain:?}");
            }
        }
        // A link to the folder that holds it would make that folder endless.
        assert!(tree.chain("links/up").is_err());
    }

    #[test]
    fn symlink_to_a_folder_follows_every_change_below_it() {
        let to = |target: &str| Some(Node::Link(Some(target.as_bytes().to_vec())));
        let mut tree = LinkTree::new(BTreeSet::from(["a/b/f", "link"]), BTreeMap::new());
        tree.set("link", to("a"));
        let usable = |tree: &mut LinkTree| tree.chain("link").is_ok();
        assert!(usable(&mut tree));
        for (path, node) in [
            ("a/b/c/link", to("../f")),
            ("a/b/c/module", Some(Node::Other)),
            ("a/b/c/.permissions", Some(Node::File)),
        ] {
            tree.set(path, node);
            assert!(!usable(&mut tree), "{path}");
            tree.set(path, None);
            assert!(usable(&mut tree), "{path}");
        }
        tree.set("a/b/f", None);
        assert!(!usable(&mut tree), "empty");
        tree.set("a/g", Some(Node::File));
        assert!(usable(&mut tree));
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
            audience.covers(&Chain::File(paths.iter().map(|p| p.to_string()).collect()))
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

        // A folder has exactly the readers of its link, and no rule at any depth.
        let mut covers = |link: &str, target: &str| audience.covers(&folder(link, target).unwrap());
        assert!(covers("public", "docs"));
        assert!(covers("docs/link", "other/deep"));
        assert!(covers("team/link", "team/docs"));
        // Every reader of the link reads the folder, but not the other way round.
        assert!(!covers("team/link", "docs"));
        assert!(!covers("mixed/hidden.md", "docs"));
        assert!(!covers("public", "team/docs"));
        // The folder's own rules, even from inside it.
        assert!(!covers("team/link", "team"));
        assert!(!covers("public", "mixed"));
    }

    #[test]
    fn symlink_to_a_folder_is_refused_for_any_rule_below_it() {
        let users = "version: 2\nusers:\n  root: {email: r@e.c}\n  bob: {email: b@e.c}\n";
        let root = "version: 2\ngrants:\n  root: admin\n  '@all': read\n";
        for rule in [
            "version: 2\ninherit: false\ngrants:\n  root: admin\n",
            // Same readers today: still a boundary of its own.
            "version: 2\ninherit: true\ngrants:\n  bob: write\n",
            "version: 2\ninherit: true\n",
        ] {
            for (path, usable) in [
                ("a/.permissions", false),
                ("a/b/c/.permissions", false),
                ("a-b/.permissions", true),
                ("a.b/c/.permissions", true),
                ("ab/.permissions", true),
            ] {
                let acl = Acl::from_files([
                    (".org/users.yaml", users),
                    (".permissions", root),
                    (path, rule),
                ])
                .unwrap();
                let chain = folder("link", "a").unwrap();
                assert_eq!(
                    Audience::new(&acl).covers(&chain),
                    usable,
                    "{path} {rule:?}"
                );
            }
        }
    }
}
