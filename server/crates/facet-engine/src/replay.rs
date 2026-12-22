//! Safe replay of visible client trees onto the authoritative upstream head.

use crate::{
    commit,
    layout::{FacetRepository, MainRepository},
    links::LinkMask,
    refs, tree, EngineConfig, EngineError,
};
use gitacl_core::{Oid, ReplayOutcome, ReplayRequest};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}
fn oid(id: gix::ObjectId) -> Result<Oid, EngineError> {
    if id.kind() != gix::hash::Kind::Sha1 {
        return Err(EngineError::CorruptMetadata);
    }
    let mut b = [0; 20];
    b.copy_from_slice(id.as_bytes());
    Ok(Oid(b))
}
fn entries(repo: &gix::Repository, tree: Oid) -> Result<Vec<gix::objs::tree::Entry>, EngineError> {
    Ok(repo
        .find_tree(id(tree))
        .map_err(|_| EngineError::CorruptMetadata)?
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?
        .entries
        .into_iter()
        .map(Into::into)
        .collect())
}
fn write_tree(
    repo: &gix::Repository,
    mut entries: Vec<gix::objs::tree::Entry>,
) -> Result<Oid, EngineError> {
    entries.sort();
    oid(repo
        .write_object(gix::objs::Tree { entries })
        .map_err(|_| EngineError::Internal)?
        .detach())
}

fn empty_tree(repo: &gix::Repository) -> Result<Oid, EngineError> {
    write_tree(repo, Vec::new())
}

fn splice_inner(
    repo: &gix::Repository,
    old: Option<(&gix::objs::tree::Entry, Oid)>,
    new: Option<(&gix::objs::tree::Entry, Oid)>,
    rule: &acl::NativePeriodRule,
    prefix: &str,
) -> Result<Option<gix::objs::tree::Entry>, EngineError> {
    let old_tree = old.filter(|(entry, _)| entry.mode.is_tree());
    let new_tree = new.filter(|(entry, _)| entry.mode.is_tree());
    let path = prefix;
    if old_tree.is_none() && new_tree.is_none() {
        let visible = rule.matches_path(path);
        return Ok(if visible {
            new.map(|(entry, _)| entry.clone())
        } else {
            old.map(|(entry, _)| entry.clone())
        });
    }
    if old_tree.is_some() && new.is_some_and(|(entry, _)| !entry.mode.is_tree()) {
        return Ok(if rule.matches_path(path) {
            new.map(|(entry, _)| entry.clone())
        } else {
            old.map(|(entry, _)| entry.clone())
        });
    }
    if old_tree.is_some() && new_tree.is_none() {
        if !rule.may_have_visible_descendants(path) {
            return Ok(old.map(|(entry, _)| entry.clone()));
        }
        let empty = empty_tree(repo)?;
        let Some(old_entry) = old_tree else {
            return Err(EngineError::CorruptMetadata);
        };
        let child = splice(repo, oid(old_entry.0.oid)?, empty, rule, path)?;
        return Ok((child != empty).then_some(gix::objs::tree::Entry {
            mode: old_entry.0.mode,
            filename: old_entry.0.filename.clone(),
            oid: id(child),
        }));
    }
    if old_tree.is_none() && new_tree.is_some() {
        let Some((_, new_oid)) = new_tree else {
            return Err(EngineError::CorruptMetadata);
        };
        let filtered = tree::filter_tree(
            repo,
            repo,
            &gitacl_core::PeriodRule {
                rule_id: gitacl_core::Sha256([0; 32]),
                start_main: None,
                include_dirs: rule.include_dirs.clone(),
                include_files: rule.include_files.clone(),
                exclude_paths: rule.exclude_paths.clone(),
                history_no_splice: rule.history_no_splice,
            },
            new_oid,
            path,
        )?;
        let Some(filtered) = filtered else {
            // Nothing the client may write: a hidden file stays where it is.
            return Ok(old
                .filter(|_| !rule.matches_path(path))
                .map(|(entry, _)| entry.clone()));
        };
        return Ok(Some(gix::objs::tree::Entry {
            mode: new_tree.expect("checked above").0.mode,
            filename: new_tree.expect("checked above").0.filename.clone(),
            oid: id(filtered),
        }));
    }
    let old_entry = old_tree.expect("tree").0;
    let new_entry = new_tree.expect("tree").0;
    let old_entries = entries(repo, oid(old_entry.oid)?)?;
    let new_entries = entries(repo, oid(new_entry.oid)?)?;
    let mut old_by_name = std::collections::BTreeMap::new();
    for entry in old_entries {
        old_by_name.insert(entry.filename.to_vec(), entry);
    }
    let mut new_by_name = std::collections::BTreeMap::new();
    for entry in new_entries {
        new_by_name.insert(entry.filename.to_vec(), entry);
    }
    let mut names = std::collections::BTreeSet::new();
    names.extend(old_by_name.keys().cloned());
    names.extend(new_by_name.keys().cloned());
    let mut result = Vec::new();
    for name in names {
        let filename = std::str::from_utf8(&name).map_err(|_| EngineError::CorruptMetadata)?;
        let child_path = if path.is_empty() {
            filename.to_owned()
        } else {
            format!("{path}/{filename}")
        };
        let old = match old_by_name.get(&name) {
            Some(entry) => Some((entry, oid(entry.oid)?)),
            None => None,
        };
        let new = match new_by_name.get(&name) {
            Some(entry) => Some((entry, oid(entry.oid)?)),
            None => None,
        };
        if let Some(entry) = splice_inner(repo, old, new, rule, &child_path)? {
            result.push(entry);
        }
    }
    if result.is_empty() {
        Ok(None)
    } else {
        let child = write_tree(repo, result)?;
        Ok(Some(gix::objs::tree::Entry {
            mode: new_entry.mode,
            filename: new_entry.filename.clone(),
            oid: id(child),
        }))
    }
}

fn splice(
    repo: &gix::Repository,
    base: Oid,
    pushed: Oid,
    rule: &acl::NativePeriodRule,
    prefix: &str,
) -> Result<Oid, EngineError> {
    let base_entry = gix::objs::tree::Entry {
        mode: gix::objs::tree::EntryMode::try_from(0o40000).expect("tree mode"),
        filename: gix::bstr::BString::from(Vec::new()),
        oid: id(base),
    };
    let pushed_entry = gix::objs::tree::Entry {
        mode: gix::objs::tree::EntryMode::try_from(0o40000).expect("tree mode"),
        filename: gix::bstr::BString::from(Vec::new()),
        oid: id(pushed),
    };
    let Some(entry) = splice_inner(
        repo,
        Some((&base_entry, base)),
        Some((&pushed_entry, pushed)),
        rule,
        prefix,
    )?
    else {
        return empty_tree(repo);
    };
    oid(entry.oid)
}

fn native(rule: &gitacl_core::PeriodRule) -> acl::NativePeriodRule {
    acl::NativePeriodRule {
        start_main: rule.start_main.map(|o| o.to_hex()),
        include_dirs: rule.include_dirs.clone(),
        include_files: rule.include_files.clone(),
        exclude_paths: rule.exclude_paths.clone(),
        history_no_splice: rule.history_no_splice,
    }
}

static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Private bare object database used for replay. Its `Drop` implementation removes the staging
/// directory, so no temporary commit or tree can become reachable from a live repository.
pub struct ReplayStaging {
    path: PathBuf,
    repo: gix::Repository,
    pub upstream_commit: Oid,
    pub projected_facet_tip: Option<Oid>,
}
impl ReplayStaging {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn repository(&self) -> &gix::Repository {
        &self.repo
    }
}
impl Drop for ReplayStaging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn staging_path(config: &EngineConfig) -> Result<PathBuf, EngineError> {
    let root = config.cache_root.join("staging");
    gitacl_core::private_dir(&root).map_err(|_| EngineError::Internal)?;
    let path = root.join(format!(
        "replay-{}-{}",
        STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        std::process::id()
    ));
    gitacl_core::private_dir(&path).map_err(|_| EngineError::Internal)?;
    Ok(path)
}

/// Replay client commits into an isolated bare repository and return its RAII guard.
pub fn replay_into_staging(
    config: &EngineConfig,
    main: &MainRepository,
    facets: &FacetRepository,
    request: &ReplayRequest,
) -> Result<ReplayStaging, EngineError> {
    replay_into_staging_with_alternates(config, main, facets, request, &[])
}

/// Replay client commits with additional object databases available only to the staging repo.
pub fn replay_into_staging_with_alternates(
    config: &EngineConfig,
    main: &MainRepository,
    facets: &FacetRepository,
    request: &ReplayRequest,
    extra_alternates: &[&Path],
) -> Result<ReplayStaging, EngineError> {
    let path = staging_path(config)?;
    gix::init_bare(&path).map_err(|_| EngineError::Internal)?;
    let alternates = path.join("objects/info/alternates");
    std::fs::create_dir_all(alternates.parent().ok_or(EngineError::Internal)?)
        .map_err(|_| EngineError::Internal)?;
    std::fs::write(
        &alternates,
        format!(
            "{}\n{}\n{}",
            main.path().join("objects").display(),
            facets.path().join("objects").display(),
            extra_alternates
                .iter()
                .map(|path| format!("{}\n", path.display()))
                .collect::<String>()
        ),
    )
    .map_err(|_| EngineError::Internal)?;
    // Reopen after writing alternates so gix resolves client-pack and extra staging objects.
    let repo = gix::open(&path).map_err(|_| EngineError::Internal)?;
    repo.find_commit(id(request.target_head))
        .map_err(|_| EngineError::Unavailable)?;
    let active = request
        .periods
        .rules
        .last()
        .ok_or(EngineError::InvalidRules)?;
    let active = native(active);
    let mut base = commit::commit_tree(&repo, request.target_head)?;
    let mut parent = request.target_head;
    let mut projected_facet_tip = refs::ref_oid(
        facets.path(),
        &refs::branch_ref(&request.key.filter_hash, &request.branch),
    )?;
    let projection_rule = request
        .periods
        .rules
        .last()
        .ok_or(EngineError::InvalidRules)?;
    let mut links = LinkMask::default();
    let visible =
        |repo: &gix::Repository, tree| tree::filter_tree(repo, repo, projection_rule, tree, "");
    for input in &request.commits {
        repo.find_header(id(input.tree))
            .map_err(|_| EngineError::CorruptMetadata)?;
        // Links the client was not shown are hidden content of the target head, like any other.
        let mut writable = active.clone();
        writable
            .exclude_paths
            .extend(links.masked(&repo, base, &visible(&repo, base)?)?);
        let next_tree = splice(&repo, base, input.tree, &writable, "")?;
        let rewritten =
            commit::rewrite_commit(&repo, &repo, input.upstream_commit, next_tree, &[parent])?;
        let filtered_tree = match visible(&repo, next_tree)? {
            Some(tree) => links.mask(&repo, next_tree, tree)?,
            None => None,
        };
        if let Some(filtered_tree) = filtered_tree {
            let facet_parents = projected_facet_tip.into_iter().collect::<Vec<_>>();
            projected_facet_tip = Some(commit::rewrite_commit(
                &repo,
                &repo,
                rewritten,
                filtered_tree,
                &facet_parents,
            )?);
        }
        base = next_tree;
        parent = rewritten;
    }
    Ok(ReplayStaging {
        path,
        repo,
        upstream_commit: parent,
        projected_facet_tip,
    })
}

/// Replay client commits sequentially, preserving hidden content of the target head.
pub fn replay_onto_head(
    config: &EngineConfig,
    main: &MainRepository,
    facets: &FacetRepository,
    request: ReplayRequest,
) -> Result<ReplayOutcome, EngineError> {
    if request.commits.is_empty() {
        return Err(EngineError::InvalidRules);
    }
    let staged = replay_into_staging(config, main, facets, &request)?;
    let expected = request
        .commits
        .last()
        .map(|c| c.upstream_commit)
        .ok_or(EngineError::InvalidRules)?;
    Ok(ReplayOutcome {
        upstream_commit: staged.upstream_commit,
        expected_facet_tip: expected,
        projected_facet_tip: staged.projected_facet_tip,
        view_differs: staged.projected_facet_tip != Some(expected),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_accepts_only_sha1_ids() {
        // The default gix build rejects SHA-256 at decode time. With gix/sha256
        // enabled the same input reaches the replay conversion itself.
        let decode = |bytes: &[u8]| {
            gix::ObjectId::try_from(bytes)
                .map_err(|_| EngineError::CorruptMetadata)
                .and_then(oid)
        };
        assert_eq!(decode(&[1; 20]), Ok(Oid([1; 20])));
        assert_eq!(decode(&[1; 32]), Err(EngineError::CorruptMetadata));
    }

    #[test]
    fn replay_rejects_non_utf8_names_on_either_side_before_matching_paths() {
        let dir = tempfile::tempdir().unwrap();
        let repo = gix::init_bare(dir.path()).unwrap();
        let empty = empty_tree(&repo).unwrap();
        let invalid = write_tree(
            &repo,
            vec![gix::objs::tree::Entry {
                mode: gix::objs::tree::EntryMode::try_from(0o100644).unwrap(),
                filename: vec![0xff].into(),
                oid: repo.write_blob(b"content").unwrap().detach(),
            }],
        )
        .unwrap();
        let rule = acl::NativePeriodRule {
            start_main: None,
            include_dirs: vec![],
            include_files: vec![],
            exclude_paths: vec![],
            history_no_splice: false,
        };
        for (old, new) in [(empty, invalid), (invalid, empty)] {
            for prefix in ["", "nested"] {
                assert_eq!(
                    splice(&repo, old, new, &rule, prefix),
                    Err(EngineError::CorruptMetadata)
                );
            }
        }
    }
}
