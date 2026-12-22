//! M4: push lock, branch leases and an independent external upstream writer.
use stateright::{Model, Property};
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Branch {
    Main,
    Feature,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct PushTask {
    pub target: Branch,
    pub observed_main: u8,
    pub observed_feature: u8,
    pub loaded: bool,
    pub validated: bool,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub main_head: u8,
    pub feature_head: u8,
    pub push_lock: bool,
    pub task: Option<PushTask>,
    pub unauthorized_landed: bool,
    pub stale_main_landed: bool,
    pub pushes: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    Start(Branch),
    AcquireLock,
    LoadPolicy,
    Validate,
    ExternalRevokeMain,
    ExternalAdvanceFeature,
    UpstreamPush,
    ReleaseLock,
}
#[derive(Debug, Clone, Copy)]
pub struct PushModel {
    pub hardened: bool,
}
impl PushModel {
    pub fn new(hardened: bool) -> Self {
        Self { hardened }
    }
}
impl Model for PushModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![State {
            main_head: 1,
            feature_head: 1,
            push_lock: false,
            task: None,
            unauthorized_landed: false,
            stale_main_landed: false,
            pushes: 0,
        }]
    }
    fn actions(&self, s: &State, a: &mut Vec<Action>) {
        if s.task.is_none() {
            a.extend([Action::Start(Branch::Main), Action::Start(Branch::Feature)]);
        }
        if s.task.is_some() {
            a.extend([
                Action::AcquireLock,
                Action::LoadPolicy,
                Action::Validate,
                Action::ReleaseLock,
            ]);
            if s.pushes < 3 {
                a.push(Action::UpstreamPush);
            }
        }
        if s.main_head < 3 {
            a.push(Action::ExternalRevokeMain);
        }
        if s.feature_head < 3 {
            a.push(Action::ExternalAdvanceFeature);
        }
    }
    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::Start(target) => {
                if n.task.is_none() {
                    n.task = Some(PushTask {
                        target,
                        observed_main: n.main_head,
                        observed_feature: n.feature_head,
                        loaded: false,
                        validated: false,
                    });
                }
            }
            Action::AcquireLock => {
                if n.task.is_some() && !n.push_lock {
                    n.push_lock = true;
                }
            }
            Action::LoadPolicy => {
                if let Some(mut t) = n.task {
                    if n.push_lock {
                        t.loaded = true;
                        n.task = Some(t);
                    }
                }
            }
            Action::Validate => {
                if let Some(mut t) = n.task {
                    if n.push_lock && t.loaded && n.main_head == t.observed_main {
                        t.validated = true;
                        n.task = Some(t);
                    }
                }
            }
            Action::ExternalRevokeMain => {
                n.main_head += 1;
            }
            Action::ExternalAdvanceFeature => {
                n.feature_head += 1;
            }
            Action::UpstreamPush => {
                if let Some(t) = n.task {
                    if n.push_lock && t.validated {
                        match t.target {
                            Branch::Main => {
                                if n.main_head == t.observed_main && n.main_head < 3 {
                                    n.stale_main_landed |= n.main_head != t.observed_main;
                                    n.main_head += 1;
                                    n.pushes += 1;
                                }
                            }
                            Branch::Feature => {
                                if n.feature_head == t.observed_feature
                                    && n.feature_head < 3
                                    && (!self.hardened || n.main_head == t.observed_main)
                                {
                                    n.feature_head += 1;
                                    n.pushes += 1;
                                    if n.main_head != t.observed_main {
                                        n.unauthorized_landed = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Action::ReleaseLock => {
                n.push_lock = false;
                n.task = None;
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("no_unauthorized_feature_or_stale_main_landing", |_, s| {
                !s.unauthorized_landed && !s.stale_main_landed
            }),
            Property::<Self>::always("push_lock_has_bounded_task_state", |_, s| s.pushes <= 3),
            Property::<Self>::sometimes("external_writer_race_is_reachable", |_, s| {
                s.main_head > 1 || s.feature_head > 1
            }),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn hardened_leases_are_safe() {
        let c = PushModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn only_a_landed_feature_push_can_violate_main_policy() {
        let model = PushModel::new(false);
        for head in 1..=3 {
            let mut s = model.init_states().pop().unwrap();
            s.feature_head = head;
            for action in [
                Action::Start(Branch::Feature),
                Action::AcquireLock,
                Action::LoadPolicy,
                Action::Validate,
                Action::ExternalRevokeMain,
                Action::UpstreamPush,
            ] {
                s = model.next_state(&s, action).unwrap();
            }
            assert_eq!(s.unauthorized_landed, head < 3);
            assert_eq!(s.pushes, u8::from(head < 3));
        }
    }

    #[test]
    fn as_is_finds_feature_policy_gap() {
        let c = PushModel::new(false).checker().spawn_bfs().join();
        assert!(c
            .discovery("no_unauthorized_feature_or_stale_main_landing")
            .is_some());
    }
}
