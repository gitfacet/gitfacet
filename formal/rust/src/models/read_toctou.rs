//! M3: concurrent advertisement, directory reassignment and upload-pack validation.
use stateright::{Model, Property};
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Advertisement {
    pub person: u8,
    pub policy: u8,
    pub head: u8,
    pub issued: u16,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub live_person: u8,
    pub live_policy: u8,
    pub live_head: u8,
    pub now: u16,
    pub ads: BTreeMap<(u8, u8, u8), Advertisement>,
    pub served_unauthorized: bool,
    pub served_count: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    InfoRefs,
    UpstreamAdvance,
    ReassignDirectoryPerson,
    Tick,
    UploadPack(u8),
}
#[derive(Debug, Clone, Copy)]
pub struct ReadModel {
    pub hardened: bool,
}
impl ReadModel {
    pub fn new(hardened: bool) -> Self {
        Self { hardened }
    }
}
impl Model for ReadModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![State {
            live_person: 0,
            live_policy: 1,
            live_head: 1,
            now: 0,
            ads: BTreeMap::new(),
            served_unauthorized: false,
            served_count: 0,
        }]
    }
    fn actions(&self, s: &State, a: &mut Vec<Action>) {
        a.push(Action::InfoRefs);
        a.push(Action::UpstreamAdvance);
        a.push(Action::ReassignDirectoryPerson);
        if s.now < 400 {
            a.push(Action::Tick);
        }
        for (_, _, tip) in s.ads.keys() {
            if s.served_count >= 4 {
                break;
            }
            a.push(Action::UploadPack(*tip));
        }
    }
    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::InfoRefs => {
                n.ads.insert(
                    (0, 0, n.live_head),
                    Advertisement {
                        person: n.live_person,
                        policy: n.live_policy,
                        head: n.live_head,
                        issued: n.now,
                    },
                );
            }
            Action::UpstreamAdvance => {
                if n.live_head < 3 {
                    n.live_head += 1;
                    n.live_policy = n.live_head;
                }
            }
            Action::ReassignDirectoryPerson => {
                n.live_person = (n.live_person + 1) % 3;
            }
            // Sample both sides of the gateway’s strict 300-second expiry.
            Action::Tick => n.now += 100,
            Action::UploadPack(tip) => {
                if let Some(ad) = n.ads.get(&(0, 0, tip)) {
                    let fresh = n.now.saturating_sub(ad.issued) < 300;
                    let authorized = ad.person == n.live_person
                        && ad.policy == n.live_policy
                        && ad.head == n.live_head
                        && fresh
                        && n.live_person < 2;
                    if self.hardened && !authorized {
                        return None;
                    }
                    n.served_count += 1;
                    n.served_unauthorized |= !authorized;
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("never_serve_unauthorized_want", |_, s| {
                !s.served_unauthorized
            }),
            Property::<Self>::always("advertisement_has_a_known_person_and_policy", |_, s| {
                s.ads.values().all(|ad| ad.person < 3 && ad.policy > 0)
            }),
            Property::<Self>::sometimes(
                "reassignment_and_upload_interleavings_are_reachable",
                |_, s| s.served_count > 0 && s.ads.values().any(|ad| ad.person != s.live_person),
            ),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn hardened_recheck_is_safe() {
        let c = ReadModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn as_is_finds_toctou() {
        let c = ReadModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("never_serve_unauthorized_want").is_some());
    }
}
