//! M1: concurrent freshness fences, single-flight projection and atomic publication.
use stateright::{Model, Property};

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Leader {
    pub started_head: u8,
    pub started_policy: u8,
    pub started_gen: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Facet {
    pub head: u8,
    pub policy: u8,
    pub gen: u8,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub main_head: u8,
    pub policy_version: u8,
    pub published: Option<Facet>,
    pub fence: Option<u8>,
    pub purge_gen: u8,
    pub leaders: [Option<Leader>; 2],
    pub served: bool,
    pub stale_served: bool,
    pub publish_count: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    UpstreamPolicyChange,
    ArmFence,
    Purge,
    StartLeader(usize),
    LeaderPublish(usize),
    ClientRead,
}
#[derive(Debug, Clone, Copy)]
pub struct FreshnessModel {
    pub hardened: bool,
}
impl FreshnessModel {
    pub fn new(hardened: bool) -> Self {
        Self { hardened }
    }
}
impl Model for FreshnessModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![State {
            main_head: 1,
            policy_version: 1,
            published: None,
            fence: None,
            purge_gen: 0,
            leaders: [None, None],
            served: false,
            stale_served: false,
            publish_count: 0,
        }]
    }
    fn actions(&self, s: &State, a: &mut Vec<Action>) {
        if s.main_head < 3 {
            a.push(Action::UpstreamPolicyChange);
        }
        if s.fence.is_none() {
            a.push(Action::ArmFence);
        }
        if s.purge_gen < 2 {
            a.push(Action::Purge);
        }
        for i in 0..2 {
            if s.leaders[i].is_none() && s.publish_count < 4 {
                a.push(Action::StartLeader(i));
            } else if s.publish_count < 4 {
                a.push(Action::LeaderPublish(i));
            }
        }
        if s.published.is_some() {
            a.push(Action::ClientRead);
        }
    }
    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::UpstreamPolicyChange => {
                n.main_head += 1;
                n.policy_version = n.main_head;
            }
            Action::ArmFence => n.fence = Some(n.main_head),
            Action::Purge => {
                n.purge_gen += 1;
                n.published = None;
            }
            Action::StartLeader(i) => {
                let leader = Leader {
                    started_head: n.main_head,
                    started_policy: n.policy_version,
                    started_gen: n.purge_gen,
                };
                // Callers for the same snapshot join the existing projection.
                if n.leaders.contains(&Some(leader)) {
                    return None;
                }
                n.leaders[i] = Some(leader);
            }
            Action::LeaderPublish(i) => {
                let Some(leader) = n.leaders[i] else {
                    return Some(n);
                };
                let current = n.published.map(|f| f.head);
                let safe = n.main_head == leader.started_head
                    && n.policy_version == leader.started_policy
                    && n.purge_gen == leader.started_gen
                    && n.fence != Some(leader.started_head)
                    && current.is_none_or(|head| head <= leader.started_head);
                if safe || !self.hardened {
                    n.published = Some(Facet {
                        head: leader.started_head,
                        policy: leader.started_policy,
                        gen: leader.started_gen,
                    });
                    n.publish_count += 1;
                }
                n.leaders[i] = None;
            }
            Action::ClientRead => {
                if let Some(f) = n.published {
                    let authorized = f.head == n.main_head
                        && f.policy == n.policy_version
                        && f.gen == n.purge_gen
                        && n.fence.is_none();
                    if self.hardened && !authorized {
                        return None;
                    }
                    n.served = true;
                    n.stale_served |= !authorized;
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::sometimes("a_fresh_read_succeeds", |_, s| s.served),
            Property::<Self>::always("one_leader_per_snapshot", |_, s| {
                s.leaders[0].is_none() || s.leaders[0] != s.leaders[1]
            }),
            Property::<Self>::always("no_stale_serve_when_fenced", |_, s| !s.stale_served),
            Property::<Self>::always("published_facet_matches_current_generation", |_, s| {
                s.published.is_none_or(|f| f.gen == s.purge_gen)
            }),
            Property::<Self>::sometimes(
                "concurrent_revoke_and_projection_are_reachable",
                |_, s| {
                    s.main_head > 1
                        && (s.leaders.iter().any(Option::is_some) || s.publish_count > 0)
                },
            ),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn hardened_exhaustive() {
        let c = FreshnessModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn as_is_finds_stale_publication() {
        let c = FreshnessModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_stale_serve_when_fenced").is_some());
    }
}
