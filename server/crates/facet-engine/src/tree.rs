//! Deterministic, object-preserving tree filtering.

use crate::EngineError;
use gitacl_core::{Oid, PeriodRule, Sha256};
use gix::bstr::ByteSlice;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}

fn oid(id: gix::ObjectId) -> Result<Oid, EngineError> {
    if id.kind() != gix::hash::Kind::Sha1 {
        return Err(EngineError::CorruptMetadata);
    }
    let mut bytes = [0; 20];
    bytes.copy_from_slice(id.as_bytes());
    Ok(Oid(bytes))
}

pub(crate) struct CompiledRule {
    pub(crate) native: acl::NativePeriodRule,
    pub(crate) rule_id: Sha256,
    full_passthrough: bool,
    top_level_allowed: Option<HashSet<Vec<u8>>>,
    hidden_root_dirs: HashSet<Vec<u8>>,
}

impl CompiledRule {
    pub(crate) fn new(rule: &PeriodRule) -> Self {
        Self::from_native(
            acl::NativePeriodRule {
                start_main: rule.start_main.map(|v| v.to_hex()),
                include_dirs: rule.include_dirs.clone(),
                include_files: rule.include_files.clone(),
                exclude_paths: rule.exclude_paths.clone(),
                history_no_splice: rule.history_no_splice,
            },
            rule.rule_id,
        )
    }

    fn from_native(native: acl::NativePeriodRule, rule_id: Sha256) -> Self {
        let include_all_root = native.include_dirs.iter().any(String::is_empty);
        let full_passthrough = include_all_root && native.exclude_paths.is_empty();
        // The public API also accepts raw prefixes without a slash. Such a prefix
        // can match several root names and cannot be narrowed to one component.
        let can_prune_root =
            !include_all_root && native.include_dirs.iter().all(|dir| dir.contains('/'));
        let top_level_allowed = can_prune_root.then(|| {
            native
                .include_dirs
                .iter()
                .chain(&native.include_files)
                .map(|path| {
                    path.split('/')
                        .next()
                        .unwrap_or_default()
                        .as_bytes()
                        .to_vec()
                })
                .collect()
        });
        // An admin may include root but have hundreds of closed cells.
        // Resolve these once, preserving any nested explicit re-grants.
        let hidden_root_dirs = native
            .exclude_paths
            .iter()
            .map(|path| path.trim_end_matches('/'))
            .filter(|dir| {
                include_all_root && !dir.contains('/') && !native.may_have_visible_descendants(dir)
            })
            .map(|dir| dir.as_bytes().to_vec())
            .collect();
        Self {
            hidden_root_dirs,
            native,
            rule_id,
            full_passthrough,
            top_level_allowed,
        }
    }
}

type Memo = HashMap<(Sha256, gix::ObjectId, String), Option<Oid>>;
type TreeKey = Vec<(gix::objs::tree::EntryMode, Vec<u8>, gix::ObjectId)>;

/// Scoped to one projection and its pair of object databases.
#[derive(Default)]
pub(crate) struct TreeFilterCache {
    memo: Memo,
    verified_trees: HashSet<gix::ObjectId>,
    verified_blobs: HashSet<gix::ObjectId>,
    written_trees: HashMap<TreeKey, Oid>,
    /// Whether any tree kept so far holds a symbolic link: nothing to resolve otherwise.
    pub(crate) links_seen: bool,
}

impl TreeFilterCache {
    fn write_tree(
        &mut self,
        repo: &gix::Repository,
        mut entries: Vec<gix::objs::tree::Entry>,
    ) -> Result<Oid, EngineError> {
        entries.sort();
        let key = entries
            .iter()
            .map(|e| (e.mode, e.filename.as_bytes().to_vec(), e.oid))
            .collect::<TreeKey>();
        if let Some(&cached) = self.written_trees.get(&key) {
            return Ok(cached);
        }
        let object = repo
            .write_object(gix::objs::Tree { entries })
            .map_err(|_| EngineError::Internal)?
            .detach();
        let result = oid(object)?;
        self.written_trees.insert(key, result);
        Ok(result)
    }

    pub(crate) fn filter(
        &mut self,
        main: &gix::Repository,
        facets: &gix::Repository,
        rule: &CompiledRule,
        tree_oid: Oid,
        prefix: &str,
    ) -> Result<Option<Oid>, EngineError> {
        self.filter_inner(main, facets, rule, id(tree_oid), Cow::Borrowed(prefix))
    }

    // An unrestricted tree needs no path construction, entry copies or
    // sorting. Verify each borrowed object once per projection. The general
    // filter handles the exceptional case of an empty subtree that needs pruning.
    fn passthrough(
        &mut self,
        main: &gix::Repository,
        facets: &gix::Repository,
        tree: gix::ObjectId,
    ) -> Result<bool, EngineError> {
        if self.verified_trees.contains(&tree) {
            return Ok(true);
        }
        let source = facets
            .find_tree(tree)
            .map_err(|_| EngineError::CorruptMetadata)?;
        if source.data.is_empty() {
            return Ok(false);
        }
        for entry in source.iter() {
            let entry = entry.map_err(|_| EngineError::CorruptMetadata)?;
            std::str::from_utf8(entry.filename()).map_err(|_| EngineError::CorruptMetadata)?;
            let child = entry.object_id();
            if entry.mode().is_tree() {
                if !self.passthrough(main, facets, child)? {
                    return Ok(false);
                }
            } else if !entry.mode().is_commit() {
                self.links_seen |= entry.mode().is_link();
                self.verify_blob(main, child)?;
            }
        }
        self.verified_trees.insert(tree);
        Ok(true)
    }

    fn verify_blob(
        &mut self,
        main: &gix::Repository,
        blob: gix::ObjectId,
    ) -> Result<(), EngineError> {
        if self.verified_blobs.insert(blob)
            && !main
                .find_header(blob)
                .is_ok_and(|header| header.kind() == gix::objs::Kind::Blob)
        {
            self.verified_blobs.remove(&blob);
            return Err(EngineError::CorruptMetadata);
        }
        Ok(())
    }

    fn filter_inner(
        &mut self,
        main: &gix::Repository,
        facets: &gix::Repository,
        rule: &CompiledRule,
        tree: gix::ObjectId,
        prefix: Cow<'_, str>,
    ) -> Result<Option<Oid>, EngineError> {
        if rule.full_passthrough && self.passthrough(main, facets, tree)? {
            return oid(tree).map(Some);
        }
        let key = (rule.rule_id, tree, prefix.into_owned());
        if let Some(value) = self.memo.get(&key) {
            return Ok(*value);
        }
        let prefix = key.2.as_str();
        let allowed = rule
            .top_level_allowed
            .as_ref()
            .filter(|_| prefix.is_empty());
        let source = facets
            .find_tree(tree)
            .map_err(|_| EngineError::CorruptMetadata)?;
        let decoded = source.decode().map_err(|_| EngineError::CorruptMetadata)?;
        let mut kept = Vec::new();
        let mut unchanged = true;
        for entry in decoded.entries {
            let name = entry.filename.as_bytes();
            // Even invisible entries must retain the existing UTF-8 validation.
            let name_str = std::str::from_utf8(name).map_err(|_| EngineError::CorruptMetadata)?;
            if allowed.is_some_and(|names| !names.contains(name))
                || (prefix.is_empty()
                    && entry.mode.is_tree()
                    && rule.hidden_root_dirs.contains(name))
            {
                unchanged = false;
                continue;
            }
            let child = || {
                if prefix.is_empty() {
                    Cow::Borrowed(name_str)
                } else {
                    Cow::Owned(format!("{prefix}/{name_str}"))
                }
            };
            let child_id = if entry.mode.is_tree() {
                let child = child();
                if !rule.full_passthrough && !rule.native.may_have_visible_descendants(&child) {
                    unchanged = false;
                    continue;
                }
                let Some(child_oid) =
                    self.filter_inner(main, facets, rule, entry.oid.to_owned(), child)?
                else {
                    unchanged = false;
                    continue;
                };
                let filtered = id(child_oid);
                unchanged &= filtered == entry.oid;
                filtered
            } else {
                if !rule.full_passthrough && !rule.native.matches_path(&child()) {
                    unchanged = false;
                    continue;
                }
                // Validate borrowed blobs against the authoritative store, even on passthrough.
                let entry_id = entry.oid.to_owned();
                if !entry.mode.is_commit() {
                    self.links_seen |= entry.mode.is_link();
                    self.verify_blob(main, entry_id)?;
                }
                entry_id
            };
            kept.push(gix::objs::tree::Entry {
                mode: entry.mode,
                filename: entry.filename.to_owned(),
                oid: child_id,
            });
        }
        let result = if kept.is_empty() {
            None
        } else if unchanged {
            // Empty subtrees are pruned even for unrestricted rules. Only unchanged,
            // fully validated trees can be reused across paths and periods.
            if rule.full_passthrough {
                self.verified_trees.insert(tree);
            }
            Some(oid(tree)?)
        } else {
            Some(self.write_tree(facets, kept)?)
        };
        self.memo.insert(key, result);
        Ok(result)
    }
}

/// Filter a tree with a precomputed native rule and memo table.
pub fn filter_tree_native_memoized(
    main: &gix::Repository,
    facets: &gix::Repository,
    rule: &acl::NativePeriodRule,
    rule_id: Sha256,
    tree_oid: Oid,
    path_prefix: &str,
    memo: &mut Memo,
) -> Result<Option<Oid>, EngineError> {
    let rule = CompiledRule::from_native(rule.clone(), rule_id);
    filter_compiled_memoized(main, facets, &rule, tree_oid, path_prefix, memo)
}

fn filter_compiled_memoized(
    main: &gix::Repository,
    facets: &gix::Repository,
    rule: &CompiledRule,
    tree_oid: Oid,
    path_prefix: &str,
    memo: &mut Memo,
) -> Result<Option<Oid>, EngineError> {
    let mut cache = TreeFilterCache {
        memo: std::mem::take(memo),
        ..Default::default()
    };
    let result = cache.filter(main, facets, rule, tree_oid, path_prefix);
    *memo = cache.memo;
    result
}

/// Filter `tree_oid` according to one period rule.
///
/// Existing blobs and unchanged source trees are reused by object id. New tree objects are
/// written to `facets`, which may read the complete upstream object store through alternates.
pub fn filter_tree(
    main: &gix::Repository,
    facets: &gix::Repository,
    rule: &PeriodRule,
    tree_oid: Oid,
    path_prefix: &str,
) -> Result<Option<Oid>, EngineError> {
    TreeFilterCache::default().filter(
        main,
        facets,
        &CompiledRule::new(rule),
        tree_oid,
        path_prefix,
    )
}

/// Variant accepting an explicit memo table for callers projecting many commits.
pub fn filter_tree_memoized(
    main: &gix::Repository,
    facets: &gix::Repository,
    rule: &PeriodRule,
    tree_oid: Oid,
    path_prefix: &str,
    memo: &mut Memo,
) -> Result<Option<Oid>, EngineError> {
    filter_compiled_memoized(
        main,
        facets,
        &CompiledRule::new(rule),
        tree_oid,
        path_prefix,
        memo,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(dirs: &[&str], files: &[&str]) -> CompiledRule {
        CompiledRule::new(&PeriodRule {
            rule_id: Sha256([1; 32]),
            start_main: None,
            include_dirs: dirs.iter().map(|dir| dir.to_string()).collect(),
            include_files: files.iter().map(|file| file.to_string()).collect(),
            exclude_paths: Vec::new(),
            history_no_splice: false,
        })
    }

    fn tree(repo: &gix::Repository, items: &[(&str, u32, gix::ObjectId)]) -> Oid {
        let mut entries: Vec<_> = items
            .iter()
            .map(|&(name, mode, oid)| gix::objs::tree::Entry {
                mode: mode.try_into().unwrap(),
                filename: name.into(),
                oid,
            })
            .collect();
        entries.sort();
        oid(repo
            .write_object(gix::objs::Tree { entries })
            .unwrap()
            .detach())
        .unwrap()
    }

    #[test]
    fn passthrough_checks_borrowed_blobs_and_prunes_empty_subtrees() {
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init_bare(dir.path()).unwrap();
        let mut cache = TreeFilterCache::default();
        let rule = rule(&[""], &[]);
        let missing = id(Oid([1; 20]));
        let broken = tree(&repo, &[("file", 0o100644, missing)]);
        assert!(matches!(
            cache.filter(&repo, &repo, &rule, broken, ""),
            Err(EngineError::CorruptMetadata)
        ));
        assert!(cache.verified_trees.is_empty());
        let empty = tree(&repo, &[]);
        let good = tree(&repo, &[("gitlink", 0o160000, missing)]);
        let root = tree(
            &repo,
            &[
                ("empty", 0o40000, id(empty)),
                ("gitlink", 0o160000, missing),
            ],
        );
        for path in ["first", "second"] {
            assert_eq!(
                cache.filter(&repo, &repo, &rule, root, path).unwrap(),
                Some(good)
            );
        }
        assert!(!cache.verified_trees.contains(&id(root)));
        assert_eq!(
            cache.filter(&repo, &repo, &rule, good, "").unwrap(),
            Some(good)
        );
        assert!(cache.verified_trees.contains(&id(good)));
    }

    #[test]
    fn written_trees_are_shared_across_sources_but_preserve_modes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init_bare(dir.path()).unwrap();
        let mut cache = TreeFilterCache::default();
        let rule = rule(&[], &["dir/file"]);
        let blob = repo.write_blob(b"visible").unwrap().detach();
        for (index, mode) in [0o100644, 0o100644, 0o100755].into_iter().enumerate() {
            let sub = tree(&repo, &[("file", mode, blob)]);
            let source = tree(
                &repo,
                &[
                    ("dir", 0o40000, id(sub)),
                    ("directory", 0o40000, id(Oid([index as u8; 20]))),
                ],
            );
            let expected = tree(&repo, &[("dir", 0o40000, id(sub))]);
            assert_eq!(
                cache.filter(&repo, &repo, &rule, source, "").unwrap(),
                Some(expected)
            );
            assert_eq!(cache.written_trees.len(), if index == 2 { 2 } else { 1 });
        }
    }
}
