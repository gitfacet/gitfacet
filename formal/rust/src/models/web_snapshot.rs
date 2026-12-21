//! M6: tree-then-blob snapshot coherence with facet commit pinning.
use stateright::{Model, Property};
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub gateway_tree_commit: u8,
    pub gateway_policy: u8,
    pub tree_commit: Option<u8>,
    pub tree_paths_visible: bool,
    pub blob_commit: Option<u8>,
    pub torn_snapshot: bool,
    pub reads: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    FetchTree,
    UpstreamRevokeAndUpdate,
    FetchBlob,
}
#[derive(Debug, Clone, Copy)]
pub struct SnapshotModel {
    pub pinned: bool,
}
impl SnapshotModel {
    pub fn new(pinned: bool) -> Self {
        Self { pinned }
    }
}
impl Model for SnapshotModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![State {
            gateway_tree_commit: 1,
            gateway_policy: 1,
            tree_commit: None,
            tree_paths_visible: true,
            blob_commit: None,
            torn_snapshot: false,
            reads: 0,
        }]
    }
    fn actions(&self, s: &State, a: &mut Vec<Action>) {
        if s.reads < 4 {
            a.push(Action::FetchTree);
        }
        a.push(Action::UpstreamRevokeAndUpdate);
        if s.tree_commit.is_some() && s.reads < 4 {
            a.push(Action::FetchBlob);
        }
    }
    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::FetchTree => {
                n.tree_commit = Some(n.gateway_tree_commit);
                n.tree_paths_visible = n.gateway_policy == 1;
                n.reads += 1;
            }
            Action::UpstreamRevokeAndUpdate => {
                if n.gateway_tree_commit < 3 {
                    n.gateway_tree_commit += 1;
                    n.gateway_policy = 2;
                }
            }
            Action::FetchBlob => {
                if let Some(expected) = n.tree_commit {
                    let current = n.gateway_tree_commit;
                    if !self.pinned || current == expected {
                        n.blob_commit = Some(current);
                        n.torn_snapshot |= current != expected;
                    }
                    n.reads += 1;
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("tree_and_blob_share_one_facet_commit", |_, s| {
                !s.torn_snapshot
            }),
            Property::<Self>::always("revoked_paths_are_not_returned_after_pinning", |_, s| {
                !s.torn_snapshot || !s.tree_paths_visible
            }),
            Property::<Self>::sometimes("tree_update_blob_interleaving_is_reachable", |_, s| {
                s.reads > 0 && s.gateway_tree_commit > 1
            }),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn pinned_snapshot_is_safe() {
        let c = SnapshotModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn unpinned_snapshot_has_torn_read() {
        let c = SnapshotModel::new(false).checker().spawn_bfs().join();
        assert!(c
            .discovery("tree_and_blob_share_one_facet_commit")
            .is_some());
    }
}
