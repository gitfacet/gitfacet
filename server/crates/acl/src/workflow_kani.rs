//! Bounded proofs on the production workflow path and log-visibility functions.
//!
//! Splitting a symbolic path, Unicode folding and YAML parsing exceed the per-proof time limit.
//! `formal/rust/tests/ci_conformance.rs` checks those by exhaustive enumeration instead.
use std::collections::BTreeSet;

use crate::workflow::{caller_can_view_run, workflow_dir_or_root};
use crate::Acl;

const ROOT: &[u8; 17] = b".gitfacet/ci.yaml";

/// Among all ASCII paths as long as the root workflow path, only that path is accepted.
///
/// The length is concrete on purpose. A symbolic one keeps the path splitting reachable for the
/// solver, which then exceeds the time limit on a busy machine. Shorter paths cannot match: the
/// root path has 17 bytes and the suffix of every other workflow has 18.
#[kani::proof]
#[kani::unwind(19)]
fn kani_workflow_short_path_accepts_only_the_root() {
    let bytes: [u8; 17] = kani::any();
    let mut is_root = true;
    for i in 0..bytes.len() {
        kani::assume(bytes[i] < 0x80);
        is_root &= bytes[i] == ROOT[i];
    }
    // SAFETY: every byte is ASCII.
    let dir = workflow_dir_or_root(unsafe { std::str::from_utf8_unchecked(&bytes) });
    kani::cover!(is_root);
    kani::cover!(!is_root);
    assert_eq!(dir.is_some(), is_root);
    assert!(dir.is_none_or(str::is_empty));
}

/// Without any right, neither a known nor an unknown caller sees a run, even with an empty scope.
#[kani::proof]
#[kani::unwind(4)]
fn kani_log_view_fails_closed_without_rights() {
    let acl = Acl::default();
    let known = kani::any::<bool>();
    let caller = if known { "u" } else { "" };
    kani::cover!(known);
    assert!(!caller_can_view_run(&acl, "", &BTreeSet::new(), caller));
}
