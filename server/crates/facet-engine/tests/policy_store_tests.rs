use gitfacet_engine::policy_store::NativePolicyStore;
use tempfile::tempdir;

#[test]
fn policy_store_keeps_repository_root() {
    let dir = tempdir().unwrap();
    let store = NativePolicyStore::new(dir.path());
    assert_eq!(store.root, dir.path());
}
