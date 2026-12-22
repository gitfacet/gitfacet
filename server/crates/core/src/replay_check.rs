//! Bounded, read-only replay eligibility checks shared by gateway callers.
//!
//! This module deliberately contains no repository I/O.  It validates the small request
//! envelope and consults ACLs only at files and directories in the caller's materialized facet.
//! Callers cannot use it to probe the private source repository.

use std::collections::{HashMap, HashSet};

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
    for i in 0..bytes.len() {
        if bytes[i] == b'/' {
            let segment_len = i - start;
            if segment_len == 0
                || (segment_len == 1 && bytes[start] == b'.')
                || (segment_len == 2 && bytes[start] == b'.' && bytes[start + 1] == b'.')
            {
                return false;
            }
            start = i + 1;
        }
    }
    let segment_len = bytes.len() - start;
    if segment_len == 0
        || (segment_len == 1 && bytes[start] == b'.')
        || (segment_len == 2 && bytes[start] == b'.' && bytes[start + 1] == b'.')
    {
        return false;
    }
    for &byte in bytes {
        if byte < 0x20 || byte == 0x7f || byte == b'\\' {
            return false;
        }
    }
    true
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

/// Version 1 supplies names, not operations. The client checks that additions
/// are absent and edits/deletions are present before requesting this preflight.
/// Only push validation can authorize a write to the actual upstream tree.
pub fn eligible(acl: &Acl, user: &str, tree: &FacetTree, paths: &[String]) -> bool {
    if paths.is_empty() {
        return true;
    }
    if tree.entries.is_empty() {
        return false;
    }
    let entries: HashMap<_, _> = tree
        .entries
        .iter()
        .map(|entry| (entry.path.as_str(), entry.is_dir))
        .collect();
    let mut expected = None;
    for path in paths {
        if !valid_path(path) || acl::push_policy::is_replay_protected(path) {
            return false;
        }
        let (dir, file, role) = match entries.get(path.as_str()) {
            Some(true) => return false,
            Some(false) => (
                acl::parent_dir(path),
                Some(acl::base_name(path)),
                acl.file_role(user, path),
            ),
            None => {
                // A missing component may be hidden. Stop at the last visible
                // directory and never resolve the requested suffix against H.
                let mut ancestor = "";
                for (i, _) in path.match_indices('/') {
                    let prefix = &path[..i];
                    match entries.get(prefix) {
                        Some(true) => ancestor = prefix,
                        Some(false) => return false,
                        None => break,
                    }
                }
                (ancestor, None, acl.dir_role(user, ancestor))
            }
        };
        if role < Some(Role::Write) {
            return false;
        }
        if paths.len() > 1 {
            let readers = acl::push_policy::scope_readers(acl, dir, file);
            match &expected {
                Some(first) if first != &readers => return false,
                None => expected = Some(readers),
                _ => {}
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Acl, FacetTree) {
        let acl = Acl::from_files([
            (".org/users.yaml", "version: 2\nusers:\n  alice: {email: alice@example.test}\n  bob: {email: bob@example.test}\n"),
            (".permissions", "version: 2\ngrants: {alice: admin}"),
            ("work/.permissions", r#"version: 2
inherit: false
grants: {alice: write}
files:
  hidden: {inherit: false, grants: {bob: read}}
  restricted: {inherit: false, grants: {alice: read}}
  shared: {grants: {bob: read}}
"#),
            ("work/closed/.permissions", "version: 2\ninherit: false\ngrants: {bob: write}"),
            ("work/readonly/.permissions", "version: 2\ninherit: false\ngrants: {alice: read}"),
            ("team/.permissions", "version: 2\ngrants: {bob: read}"),
        ]).unwrap();
        let tree = FacetTree {
            entries: [
                "work/",
                "work/file",
                "work/restricted",
                "work/shared",
                "work/readonly/",
                "work/readonly/file",
                "team/",
                "team/file",
            ]
            .into_iter()
            .map(|name| crate::FacetTreeEntry {
                path: name.trim_end_matches('/').into(),
                is_dir: name.ends_with('/'),
                size: None,
                sha: None,
            })
            .collect(),
        };
        (acl, tree)
    }

    fn check(acl: &Acl, tree: &FacetTree, paths: &[&str]) -> bool {
        eligible(
            acl,
            "alice",
            tree,
            &paths.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn creations_require_a_visible_writable_ancestor_and_no_collision() {
        let (acl, tree) = fixture();
        for path in ["new", "work/new", "work/new/sub/file"] {
            assert!(check(&acl, &tree, &[path]), "{path}");
        }
        for path in [
            "work/readonly/new",
            "work/readonly/new/sub/file",
            "work",
            "work/file/child",
            "work/restricted",
        ] {
            assert!(!check(&acl, &tree, &[path]), "{path}");
        }
        assert!(!check(&acl, &FacetTree::default(), &["new"]));
    }

    #[test]
    fn protected_names_and_variants_never_replay() {
        let (acl, tree) = fixture();
        for path in [
            ".permissions",
            "work/.PeRmIsSiOnS",
            ".org/other",
            ".ORG/other",
            ".gitfacet/ci.yaml",
            "work/.GitFacet/CI.YAML",
        ] {
            assert!(!check(&acl, &tree, &[path]), "{path}");
        }
    }

    #[test]
    fn hidden_folder_and_file_overrides_are_indistinguishable_from_absence() {
        let (acl, tree) = fixture();
        let absent = check(&acl, &tree, &["work/file", "work/missing/new"]);
        assert!(absent);
        for path in [
            "work/closed/new",
            "work/hidden",
            "work/closed",
            "work/missing",
        ] {
            assert_eq!(check(&acl, &tree, &["work/file", path]), absent, "{path}");
        }
    }

    #[test]
    fn rename_and_mixed_changes_compare_visible_reader_sets() {
        let (acl, tree) = fixture();
        assert!(check(&acl, &tree, &["work/file", "work/new/sub/file"]));
        assert!(check(&acl, &tree, &["work/shared", "team/new"]));
        assert!(!check(&acl, &tree, &["work/shared", "work/new"]));
        assert!(!check(&acl, &tree, &["work/new", "team/new"]));
        assert!(!check(&acl, &tree, &["work/file", "team/file"]));
    }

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
    #[kani::unwind(7)]
    #[kani::solver(cadical)]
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
            for index in 0..len {
                assert_ne!(path[index], b'\\');
                assert_ne!(path[index], 0);
                if index + 1 < len {
                    assert!(!(path[index] == b'/' && path[index + 1] == b'/'));
                }
            }
            let mut segment_start = 0;
            for index in 0..len {
                if path[index] == b'/' {
                    let segment_len = index - segment_start;
                    assert_ne!(segment_len, 0);
                    assert!(!(segment_len == 1 && path[segment_start] == b'.'));
                    assert!(
                        !(segment_len == 2
                            && path[segment_start] == b'.'
                            && path[segment_start + 1] == b'.')
                    );
                    segment_start = index + 1;
                }
            }
            let segment_len = len - segment_start;
            assert_ne!(segment_len, 0);
            assert!(!(segment_len == 1 && path[segment_start] == b'.'));
            assert!(
                !(segment_len == 2
                    && path[segment_start] == b'.'
                    && path[segment_start + 1] == b'.')
            );
        }
    }
}
