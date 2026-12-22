//! Bounded proofs on the production workflow path and log-visibility functions.
//!
//! Splitting a symbolic path, Unicode folding and YAML parsing exceed the per-proof time limit.
//! `formal/rust/tests/ci_conformance.rs` checks those by exhaustive enumeration instead.
use std::collections::BTreeSet;

use crate::workflow::{caller_can_view_run, workflow_dir_or_root};
use crate::Acl;

const ROOT: &[u8; 17] = b".gitfacet/ci.yaml";

/// Among all ASCII paths of up to 17 bytes, only the root workflow is accepted.
#[kani::proof]
#[kani::unwind(19)]
fn kani_workflow_short_path_accepts_only_the_root() {
    let bytes: [u8; 17] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let mut is_root = len == ROOT.len();
    for i in 0..bytes.len() {
        kani::assume(bytes[i] < 0x80);
        is_root &= bytes[i] == ROOT[i];
    }
    // SAFETY: every byte is ASCII.
    let path = unsafe { std::str::from_utf8_unchecked(&bytes[..len]) };
    let dir = workflow_dir_or_root(path);
    kani::cover!(is_root);
    kani::cover!(len == ROOT.len() && !is_root);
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
