//! Read-only access to materialized facet commits.

use std::path::Path;

use gitacl_core::{EngineError, FacetBlob, FacetTree, FacetTreeEntry, Oid};
use gix::bstr::ByteSlice;

const MAX_BLOB_BYTES: u64 = 2 * 1024 * 1024;

fn safe_path(path: &str) -> bool {
    path.len() <= 4096
        && !path.is_empty()
        && !path.starts_with('/')
        && !path.ends_with('/')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn object_id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}

/// Return whether `ancestor` is reachable from `descendant` in the facet repository.
///
/// This deliberately reads only the caller's materialized facet DAG. A missing object,
/// malformed history, or an unavailable repository is treated as an absent ancestry proof.
pub fn is_ancestor(path: &Path, ancestor: Oid, descendant: Oid) -> bool {
    let Ok(repo) = gix::open(path) else {
        return false;
    };
    crate::project::is_ancestor(&repo, ancestor, descendant)
}

/// A shared upstream root can disappear from both projections. Only a common
/// projected vertex proves that the caller can still anchor this branch to main.
pub fn share_visible_ancestor(path: &Path, left: Oid, right: Oid) -> Result<bool, EngineError> {
    let repo = gix::open(path).map_err(|_| EngineError::Unavailable)?;
    crate::policy_store::commits_share_ancestor(&repo, object_id(left), object_id(right))
        .map_err(|_| EngineError::Unavailable)
}

fn walk_tree(
    repo: &gix::Repository,
    tree_id: gix::ObjectId,
    prefix: &str,
    out: &mut Vec<FacetTreeEntry>,
) -> Result<(), EngineError> {
    let found = repo
        .find_tree(tree_id)
        .map_err(|_| EngineError::CorruptMetadata)?;
    let tree = found.decode().map_err(|_| EngineError::CorruptMetadata)?;
    for entry in tree.entries {
        let name = std::str::from_utf8(entry.filename.as_bytes())
            .map_err(|_| EngineError::CorruptMetadata)?;
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(EngineError::CorruptMetadata);
        }
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        if entry.mode.is_link() || entry.mode.is_commit() {
            return Err(EngineError::CorruptMetadata);
        }
        if entry.mode.is_tree() {
            out.push(FacetTreeEntry {
                path: path.clone(),
                is_dir: true,
                size: None,
                sha: None,
            });
            walk_tree(repo, entry.oid.to_owned(), &path, out)?;
        } else if entry.mode.is_blob() {
            let size = repo
                .find_header(entry.oid.to_owned())
                .map_err(|_| EngineError::CorruptMetadata)?
                .size();
            out.push(FacetTreeEntry {
                path,
                is_dir: false,
                size: Some(size),
                sha: Some(
                    Oid::from_hex(&entry.oid.to_string())
                        .map_err(|_| EngineError::CorruptMetadata)?,
                ),
            });
        } else {
            return Err(EngineError::CorruptMetadata);
        }
    }
    Ok(())
}

pub fn tree(path: &Path, facet_commit: Oid) -> Result<FacetTree, EngineError> {
    let repo = gix::open(path).map_err(|_| EngineError::Unavailable)?;
    let commit = repo
        .find_commit(object_id(facet_commit))
        .map_err(|_| EngineError::CorruptMetadata)?;
    let tree_id = commit.tree_id().map_err(|_| EngineError::CorruptMetadata)?;
    let mut entries = Vec::new();
    walk_tree(&repo, tree_id.into(), "", &mut entries)?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(FacetTree { entries })
}

/// Check only the root tree of a facet commit. This is used by visibility checks and must not
/// recursively enumerate files.
pub fn has_root_entries(path: &Path, facet_commit: Oid) -> Result<bool, EngineError> {
    let repo = gix::open(path).map_err(|_| EngineError::Unavailable)?;
    let commit = repo
        .find_commit(object_id(facet_commit))
        .map_err(|_| EngineError::CorruptMetadata)?;
    let tree = repo
        .find_tree(commit.tree_id().map_err(|_| EngineError::CorruptMetadata)?)
        .map_err(|_| EngineError::CorruptMetadata)?;
    Ok(!tree
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?
        .entries
        .is_empty())
}

fn resolve_blob(
    repo: &gix::Repository,
    commit: Oid,
    path: &str,
) -> Result<Option<(Oid, u64)>, EngineError> {
    if !safe_path(path) {
        return Ok(None);
    }
    let commit = repo
        .find_commit(object_id(commit))
        .map_err(|_| EngineError::CorruptMetadata)?;
    let mut tree = repo
        .find_tree(commit.tree_id().map_err(|_| EngineError::CorruptMetadata)?)
        .map_err(|_| EngineError::CorruptMetadata)?;
    let segments: Vec<&str> = path.split('/').collect();
    for (index, segment) in segments.iter().enumerate() {
        let entry = tree
            .decode()
            .map_err(|_| EngineError::CorruptMetadata)?
            .entries
            .into_iter()
            .find(|entry| entry.filename.as_bytes() == segment.as_bytes());
        let Some(entry) = entry else { return Ok(None) };
        if entry.mode.is_link() || entry.mode.is_commit() {
            return Ok(None);
        }
        if index + 1 == segments.len() {
            if !entry.mode.is_blob() {
                return Ok(None);
            }
            let oid =
                Oid::from_hex(&entry.oid.to_string()).map_err(|_| EngineError::CorruptMetadata)?;
            let size = repo
                .find_header(entry.oid)
                .map_err(|_| EngineError::CorruptMetadata)?
                .size();
            return Ok(Some((oid, size)));
        }
        if !entry.mode.is_tree() {
            return Ok(None);
        }
        tree = repo
            .find_tree(entry.oid)
            .map_err(|_| EngineError::CorruptMetadata)?;
    }
    Ok(None)
}

pub fn blob(
    path: &Path,
    facet_commit: Oid,
    relative_path: &str,
) -> Result<Option<FacetBlob>, EngineError> {
    let repo = gix::open(path).map_err(|_| EngineError::Unavailable)?;
    let Some((sha, size)) = resolve_blob(&repo, facet_commit, relative_path)? else {
        return Ok(None);
    };
    if size > MAX_BLOB_BYTES {
        return Err(EngineError::BudgetExceeded);
    }
    let data = repo
        .find_blob(object_id(sha))
        .map_err(|_| EngineError::CorruptMetadata)?
        .data
        .to_vec();
    if data.len() as u64 > MAX_BLOB_BYTES {
        return Err(EngineError::BudgetExceeded);
    }
    Ok(Some(FacetBlob { sha, bytes: data }))
}

#[cfg(test)]
mod tests {
    use super::safe_path;
    #[test]
    fn rejects_unsafe_paths() {
        assert!(!safe_path("../secret"));
        assert!(!safe_path("a/../secret"));
        assert!(!safe_path("/secret"));
        assert!(safe_path("docs/readme.md"));
    }
}
