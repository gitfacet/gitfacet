//! Symbolic links of a projected tree (ADR-029).
//!
//! The filtered tree of a facet holds every link its rule selects. A link stays only when the
//! root `.permissions` of the same upstream commit says `symlinks: intra-facet` and when its
//! whole chain resolves inside that filtered tree: a target the reader cannot see is simply not
//! there. Any other link is dropped, so it disappears in the very commit that hides, moves or
//! deletes its target.
//!
//! A folder is in the filtered tree as soon as one file of it is, so a link to a folder also needs
//! a rule that selects all of it, whatever it may hold. This is read from the rule and never by
//! comparing with the upstream tree: a commit that only changes hidden paths is not projected, so
//! nothing would drop the link when hidden content appears in the folder.

use crate::{tree::CompiledRule, EngineError};
use acl::{
    symlink::{is_plain, resolve_chain, Chain, Node, MAX_TARGET_BYTES},
    SymlinkPolicy,
};
use gitacl_core::{Oid, Sha256};
use gix::bstr::ByteSlice;
use gix::objs::tree::EntryMode;
use std::collections::{hash_map::Entry, BTreeMap, HashMap};
use std::rc::Rc;

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}

fn oid(id: gix::ObjectId) -> Result<Oid, EngineError> {
    <[u8; 20]>::try_from(id.as_slice())
        .map(Oid)
        .map_err(|_| EngineError::CorruptMetadata)
}

fn utf8(name: &[u8]) -> Result<&str, EngineError> {
    std::str::from_utf8(name).map_err(|_| EngineError::CorruptMetadata)
}

type Found = Option<(EntryMode, gix::ObjectId)>;

/// Memo of one projection: every key is made of object ids, paths and rule ids (a digest of the
/// rule), so nothing in it can go stale.
#[derive(Default)]
pub(crate) struct LinkMask {
    policies: HashMap<gix::ObjectId, SymlinkPolicy>,
    /// Paths of the links below a tree, relative to it.
    listed: HashMap<gix::ObjectId, Rc<Vec<String>>>,
    targets: HashMap<gix::ObjectId, Option<Vec<u8>>>,
    entries: HashMap<(gix::ObjectId, String), Found>,
    /// Whether the folder with this tree, at this path, holds only plain files.
    plain: HashMap<(gix::ObjectId, String), bool>,
    /// Whether a link may lead to that folder in a facet projected with this rule.
    folders: HashMap<(Sha256, gix::ObjectId, String), bool>,
    masked: HashMap<(Sha256, gix::ObjectId, bool), Option<Oid>>,
}

impl LinkMask {
    /// `filtered`, the projection of the upstream tree `source` with `rule`, without its unusable
    /// links.
    pub(crate) fn mask(
        &mut self,
        repo: &gix::Repository,
        rule: &CompiledRule,
        source: Oid,
        filtered: Oid,
    ) -> Result<Option<Oid>, EngineError> {
        let allowed = self.policy(repo, source)? == SymlinkPolicy::IntraFacet;
        let key = (rule.rule_id, id(filtered), allowed);
        if let Some(known) = self.masked.get(&key) {
            return Ok(*known);
        }
        let dropped = self.unusable(repo, rule, id(filtered), allowed)?;
        let result = if dropped.is_empty() {
            Some(filtered)
        } else {
            let dropped: Vec<&str> = dropped.iter().map(String::as_str).collect();
            without(repo, id(filtered), &dropped)?
                .map(oid)
                .transpose()?
        };
        self.masked.insert(key, result);
        Ok(result)
    }

    /// Links of the projection `filtered` of `source` with `rule` that its reader is not shown.
    pub(crate) fn masked(
        &mut self,
        repo: &gix::Repository,
        rule: &CompiledRule,
        source: Oid,
        filtered: &Option<Oid>,
    ) -> Result<Vec<String>, EngineError> {
        let Some(filtered) = filtered else {
            return Ok(Vec::new());
        };
        let allowed = self.policy(repo, source)? == SymlinkPolicy::IntraFacet;
        self.unusable(repo, rule, id(*filtered), allowed)
    }

    /// Policy of the root `.permissions` of an upstream tree. Anything but a readable, valid
    /// file allows no link.
    fn policy(
        &mut self,
        repo: &gix::Repository,
        source: Oid,
    ) -> Result<SymlinkPolicy, EngineError> {
        let Some((mode, blob)) = self.entry(repo, id(source), ".permissions")? else {
            return Ok(SymlinkPolicy::Forbid);
        };
        if !mode.is_blob() {
            return Ok(SymlinkPolicy::Forbid);
        }
        if let Some(known) = self.policies.get(&blob) {
            return Ok(*known);
        }
        let policy = read_blob(repo, blob, acl::MAX_RIGHTS_FILE_BYTES)?
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| acl::parse_permissions(".permissions", &text).ok()?.symlinks)
            .unwrap_or_default();
        self.policies.insert(blob, policy);
        Ok(policy)
    }

    fn unusable(
        &mut self,
        repo: &gix::Repository,
        rule: &CompiledRule,
        root: gix::ObjectId,
        allowed: bool,
    ) -> Result<Vec<String>, EngineError> {
        let links = self.list(repo, root)?;
        let mut dropped = Vec::new();
        for link in links.iter() {
            if !allowed
                || resolve_chain(link, |path| self.node(repo, Some(rule), root, path))?.is_err()
            {
                dropped.push(link.clone());
            }
        }
        Ok(dropped)
    }

    fn list(
        &mut self,
        repo: &gix::Repository,
        tree: gix::ObjectId,
    ) -> Result<Rc<Vec<String>>, EngineError> {
        if let Some(known) = self.listed.get(&tree) {
            return Ok(known.clone());
        }
        let mut links = Vec::new();
        let source = repo
            .find_tree(tree)
            .map_err(|_| EngineError::CorruptMetadata)?;
        for entry in source.iter() {
            let entry = entry.map_err(|_| EngineError::CorruptMetadata)?;
            if entry.mode().is_link() {
                links.push(utf8(entry.filename())?.to_string());
            } else if entry.mode().is_tree() {
                let below = self.list(repo, entry.object_id())?;
                if !below.is_empty() {
                    let name = utf8(entry.filename())?;
                    links.extend(below.iter().map(|path| format!("{name}/{path}")));
                }
            }
        }
        let links = Rc::new(links);
        self.listed.insert(tree, links.clone());
        Ok(links)
    }

    fn entry(
        &mut self,
        repo: &gix::Repository,
        tree: gix::ObjectId,
        name: &str,
    ) -> Result<Found, EngineError> {
        let key = (tree, name.to_string());
        if let Some(known) = self.entries.get(&key) {
            return Ok(*known);
        }
        let found = find_entry(repo, tree, name)?;
        self.entries.insert(key, found);
        Ok(found)
    }

    /// Whether `tree`, at `path`, holds only files a linked folder may hold.
    fn is_plain_folder(
        &mut self,
        repo: &gix::Repository,
        tree: gix::ObjectId,
        path: &str,
    ) -> Result<bool, EngineError> {
        let key = (tree, path.to_string());
        if let Some(known) = self.plain.get(&key) {
            return Ok(*known);
        }
        let source = repo
            .find_tree(tree)
            .map_err(|_| EngineError::CorruptMetadata)?;
        let mut plain = true;
        for entry in source.iter() {
            let entry = entry.map_err(|_| EngineError::CorruptMetadata)?;
            let child = format!("{path}/{}", utf8(entry.filename())?);
            plain = if entry.mode().is_tree() {
                self.is_plain_folder(repo, entry.object_id(), &child)?
            } else {
                is_plain(&child, entry.mode().is_blob())
            };
            if !plain {
                break;
            }
        }
        self.plain.insert(key, plain);
        Ok(plain)
    }

    /// Whether a link may lead to the folder `tree` at `path` in a facet projected with `rule`.
    fn is_linkable_folder(
        &mut self,
        repo: &gix::Repository,
        rule: &CompiledRule,
        tree: gix::ObjectId,
        path: &str,
    ) -> Result<bool, EngineError> {
        let key = (rule.rule_id, tree, path.to_string());
        if let Some(known) = self.folders.get(&key) {
            return Ok(*known);
        }
        let linkable = rule.native.covers_dir(path) && self.is_plain_folder(repo, tree, path)?;
        self.folders.insert(key, linkable);
        Ok(linkable)
    }

    /// Entry at `path` for [`resolve_chain`]. Every parent must be a real folder. Without the
    /// `rule` of the facet, no link leads to a folder.
    fn node(
        &mut self,
        repo: &gix::Repository,
        rule: Option<&CompiledRule>,
        root: gix::ObjectId,
        path: &str,
    ) -> Result<Option<Node>, EngineError> {
        let mut tree = root;
        let mut segments = path.split('/').peekable();
        while let Some(segment) = segments.next() {
            let Some((mode, object)) = self.entry(repo, tree, segment)? else {
                return Ok(None);
            };
            if segments.peek().is_some() {
                if !mode.is_tree() {
                    return Ok(None);
                }
                tree = object;
                continue;
            }
            if mode.is_link() {
                if let Entry::Vacant(slot) = self.targets.entry(object) {
                    slot.insert(read_blob(repo, object, MAX_TARGET_BYTES as u64)?);
                }
                return Ok(Some(Node::Link(self.targets[&object].clone())));
            }
            if mode.is_tree() {
                let linkable = match rule {
                    Some(rule) => self.is_linkable_folder(repo, rule, object, path)?,
                    None => false,
                };
                return Ok(linkable.then_some(Node::Folder));
            }
            return Ok(Some(if mode.is_blob() {
                Node::File
            } else {
                Node::Other
            }));
        }
        Ok(None)
    }

    /// Object id of the regular file at `path` of the facet tree `root`, following its links. A
    /// link that does not resolve to a file inside that tree answers like a missing path.
    pub(crate) fn file(
        &mut self,
        repo: &gix::Repository,
        root: gix::ObjectId,
        path: &str,
    ) -> Result<Option<gix::ObjectId>, EngineError> {
        let file = match self.node(repo, None, root, path)? {
            Some(Node::File) => path.to_string(),
            Some(Node::Link(_)) => match resolve_chain(path, |p| self.node(repo, None, root, p))? {
                Ok(Chain::File(mut hops)) => hops.pop().ok_or(EngineError::Internal)?,
                Ok(Chain::Folder(_)) | Err(_) => return Ok(None),
            },
            Some(Node::Folder | Node::Other) | None => return Ok(None),
        };
        let mut found = None;
        let mut tree = root;
        for segment in file.split('/') {
            found = self.entry(repo, tree, segment)?;
            let Some((_, object)) = found else {
                return Ok(None);
            };
            tree = object;
        }
        Ok(found.map(|(_, object)| object))
    }
}

fn find_entry(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    name: &str,
) -> Result<Found, EngineError> {
    let source = repo
        .find_tree(tree)
        .map_err(|_| EngineError::CorruptMetadata)?;
    for entry in source.iter() {
        let entry = entry.map_err(|_| EngineError::CorruptMetadata)?;
        if entry.filename().as_bytes() == name.as_bytes() {
            return Ok(Some((entry.mode(), entry.object_id())));
        }
    }
    Ok(None)
}

/// Content of a blob, or `None` above `max` bytes.
fn read_blob(
    repo: &gix::Repository,
    blob: gix::ObjectId,
    max: u64,
) -> Result<Option<Vec<u8>>, EngineError> {
    let size = repo
        .find_header(blob)
        .map_err(|_| EngineError::CorruptMetadata)?
        .size();
    if size > max {
        return Ok(None);
    }
    let blob = repo
        .find_blob(blob)
        .map_err(|_| EngineError::CorruptMetadata)?;
    Ok(Some(blob.data.to_vec()))
}

/// `tree` without the files at `dropped` (relative paths); `None` once empty.
fn without(
    repo: &gix::Repository,
    tree: gix::ObjectId,
    dropped: &[&str],
) -> Result<Option<gix::ObjectId>, EngineError> {
    let mut here: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for path in dropped {
        match path.split_once('/') {
            Some((dir, rest)) => here.entry(dir).or_default().push(rest),
            None => {
                here.entry(path).or_default();
            }
        }
    }
    let source = repo
        .find_tree(tree)
        .map_err(|_| EngineError::CorruptMetadata)?;
    let decoded = source.decode().map_err(|_| EngineError::CorruptMetadata)?;
    let mut entries: Vec<gix::objs::tree::Entry> = Vec::new();
    for entry in decoded.entries {
        let mut entry: gix::objs::tree::Entry = entry.into();
        if let Some(below) = here.get(utf8(&entry.filename)?) {
            if !entry.mode.is_tree() {
                continue;
            }
            let Some(kept) = without(repo, entry.oid, below)? else {
                continue;
            };
            entry.oid = kept;
        }
        entries.push(entry);
    }
    if entries.is_empty() {
        return Ok(None);
    }
    let written = repo
        .write_object(gix::objs::Tree { entries })
        .map_err(|_| EngineError::Internal)?;
    Ok(Some(written.detach()))
}
