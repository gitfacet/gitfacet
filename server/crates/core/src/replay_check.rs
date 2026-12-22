//! Bounded, read-only replay eligibility checks shared by gateway callers.
//!
//! This module deliberately contains no repository I/O.  It validates the small request
//! envelope and evaluates only paths already present in a caller's materialized facet tree.
//! Callers cannot use it to probe the private source repository.

use std::collections::HashSet;

use acl::{Acl, Role};

use crate::facet_types::{FacetTree, Oid};

/// Maximum encoded request body accepted by the gateway replay-check route.
pub const MAX_REPLAY_CHECK_BODY: usize = 64 * 1024;
/// Maximum number of distinct repository-relative paths in one request.
pub const MAX_REPLAY_CHECK_PATHS: usize = 256;

/// A validated replay-check request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayCheckInput {
    pub tip: Oid,
    pub paths: Vec<String>,
}

/// Input validation failures are intentionally opaque to HTTP callers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReplayCheckError {
    Malformed,
    TooManyPaths,
    InvalidPath,
}

/// Validate a repository-relative path without normalizing it.  Normalization would let a
/// caller ask about a different name than the one the server authorizes.
fn valid_path_bytes(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 4096 || bytes[0] == b'/' || bytes[bytes.len() - 1] == b'/'
    {
        return false;
    }
    let mut start = 0;
    for i in 0..=bytes.len() {
        if i == bytes.len() || bytes[i] == b'/' {
            let segment = &bytes[start..i];
            if segment.is_empty() || segment == b"." || segment == b".." {
                return false;
            }
            start = i.saturating_add(1);
        }
    }
    bytes
        .iter()
        .all(|byte| *byte >= 0x20 && *byte != 0x7f && *byte != b'\\')
}

pub fn valid_path(path: &str) -> bool {
    valid_path_bytes(path.as_bytes())
}

/// Validate paths and the request's bounded cardinality.
pub fn validate_paths(paths: &[String]) -> Result<(), ReplayCheckError> {
    let mut distinct = HashSet::with_capacity(paths.len());
    for path in paths {
        if !valid_path(path) || !distinct.insert(path) {
            return Err(ReplayCheckError::InvalidPath);
        }
        if distinct.len() > MAX_REPLAY_CHECK_PATHS {
            return Err(ReplayCheckError::TooManyPaths);
        }
    }
    Ok(())
}

/// Return whether every requested name is an existing ordinary file in the materialized facet
/// and has an exact write-capable role at the current policy head.  An empty set is a freshness
/// probe and succeeds after the caller has already established the current facet tip.
pub fn eligible(acl: &Acl, user: &str, tree: &FacetTree, paths: &[String]) -> bool {
    if paths.is_empty() {
        return true;
    }
    paths.iter().all(|path| {
        !acl::is_policy_file(path)
            && !path.starts_with(".org/")
            && tree
                .entries
                .iter()
                .any(|entry| !entry.is_dir && entry.path == *path)
            && acl
                .file_role(user, path)
                .is_some_and(|role| role >= Role::Write)
    }) && acl::push_policy::same_readers(acl, paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_strictly_repository_relative() {
        for path in ["", "/a", "a/", "a//b", "a/./b", "a/../b", "a\\b", "a\n"] {
            assert!(!valid_path(path), "accepted {path:?}");
        }
        for path in ["a", "a/b.txt", ".hidden/file"] {
            assert!(valid_path(path), "rejected {path:?}");
        }
    }

    #[test]
    fn path_bound_counts_distinct_names() {
        let paths = (0..MAX_REPLAY_CHECK_PATHS)
            .map(|index| format!("file-{index}"))
            .collect::<Vec<_>>();
        assert!(validate_paths(&paths).is_ok());
        let mut too_many = paths;
        too_many.push("file-extra".into());
        assert_eq!(
            validate_paths(&too_many),
            Err(ReplayCheckError::TooManyPaths)
        );
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(8)]
    fn kani_replay_check_path_validation_rejects_escape() {
        let bytes = kani::any::<[u8; 6]>();
        let len = kani::any::<usize>() % 7;
        let path = &bytes[..len];
        let valid = valid_path_bytes(path);
        kani::cover!(valid);
        kani::cover!(!valid);
        if valid {
            assert!(!path.is_empty());
            assert_ne!(path[0], b'/');
            assert_ne!(*path.last().unwrap(), b'/');
            assert!(!path.windows(2).any(|w| w == b"//"));
            assert!(!path.contains(&b'\\'));
            assert!(!path.contains(&0));
            assert!(!path.split(|b| *b == b'/').any(|s| s == b"." || s == b".."));
        }
    }
}
