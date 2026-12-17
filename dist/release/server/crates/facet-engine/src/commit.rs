//! Canonical facet commit rewriting.

use crate::EngineError;
use gitacl_core::Oid;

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

/// Rewrite an upstream commit with a filtered tree and facet parents.
///
/// The source signatures, message and encoding are retained. Extra headers are deliberately
/// discarded, which removes both forms of Git signature and prevents engine metadata trailers
/// from affecting the deterministic object id.
pub fn rewrite_commit(
    upstream: &gix::Repository,
    facets: &gix::Repository,
    upstream_commit: Oid,
    filtered_tree: Oid,
    parents: &[Oid],
) -> Result<Oid, EngineError> {
    let source_commit = upstream
        .find_commit(id(upstream_commit))
        .map_err(|_| EngineError::CorruptMetadata)?;
    let source = source_commit
        .decode()
        .map_err(|_| EngineError::CorruptMetadata)?;
    let author = source
        .author()
        .map_err(|_| EngineError::CorruptMetadata)?
        .into();
    let committer = source
        .committer()
        .map_err(|_| EngineError::CorruptMetadata)?
        .into();
    let commit = gix::objs::Commit {
        tree: id(filtered_tree),
        parents: parents.iter().copied().map(id).collect(),
        author,
        committer,
        encoding: source.encoding.map(|v| v.to_owned()),
        message: source.message.to_owned(),
        extra_headers: Vec::new(),
    };
    let written = facets
        .write_object(commit)
        .map_err(|_| EngineError::Internal)?
        .detach();
    oid(written)
}

/// Read a commit's tree id without converting its message or headers.
pub fn commit_tree(repo: &gix::Repository, commit: Oid) -> Result<Oid, EngineError> {
    let tree = repo
        .find_commit(id(commit))
        .map_err(|_| EngineError::CorruptMetadata)?
        .tree_id()
        .map_err(|_| EngineError::CorruptMetadata)?;
    oid(tree.detach())
}

/// Read the parent ids of a commit in their encoded order.
pub fn commit_parents(repo: &gix::Repository, commit: Oid) -> Result<Vec<Oid>, EngineError> {
    let object = repo
        .find_commit(id(commit))
        .map_err(|_| EngineError::CorruptMetadata)?;
    object
        .parent_ids()
        .map(|parent| oid(parent.detach()))
        .collect()
}
