//! M5: generation-tagged SaaS fetches and bounded HMAC nonce replay protection.
use stateright::{Model, Property};
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Fetch {
    pub started_gen: u8,
    pub observed_member: bool,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Cache {
    pub member: bool,
    pub expires: u8,
    pub generation: u8,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct SaasState {
    pub control_plane_member: bool,
    pub purge_gen: u8,
    pub cache: Option<Cache>,
    pub in_flight: [Option<Fetch>; 2],
    pub now: u8,
    pub stale_resurrection: bool,
    pub unauthorized_cache_use: bool,
    pub events: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum SaasAction {
    StartFetch(usize),
    RevokeAtControlPlane,
    InternalCachePurge,
    FinishFetch(usize),
    Tick,
    GatewayAuthorize,
}
#[derive(Debug, Clone, Copy)]
pub struct SaasPurgeModel {
    pub hardened: bool,
}
impl SaasPurgeModel {
    pub fn new(hardened: bool) -> Self {
        Self { hardened }
    }
}
impl Model for SaasPurgeModel {
    type State = SaasState;
    type Action = SaasAction;
    fn init_states(&self) -> Vec<SaasState> {
        vec![SaasState {
            control_plane_member: true,
            purge_gen: 0,
            cache: None,
            in_flight: [None, None],
            now: 0,
            stale_resurrection: false,
            unauthorized_cache_use: false,
            events: 0,
        }]
    }
    fn actions(&self, s: &SaasState, a: &mut Vec<SaasAction>) {
        if s.events >= 6 {
            return;
        }
        for i in 0..2 {
            if s.in_flight[i].is_none() {
                a.push(SaasAction::StartFetch(i));
            } else {
                a.push(SaasAction::FinishFetch(i));
            }
        }
        a.extend([
            SaasAction::RevokeAtControlPlane,
            SaasAction::InternalCachePurge,
            SaasAction::GatewayAuthorize,
        ]);
        if s.now < 4 {
            a.push(SaasAction::Tick);
        }
    }
    fn next_state(&self, s: &SaasState, action: SaasAction) -> Option<SaasState> {
        let mut n = s.clone();
        n.events += 1;
        match action {
            SaasAction::StartFetch(i) => {
                if n.in_flight[i].is_none() {
                    n.in_flight[i] = Some(Fetch {
                        started_gen: n.purge_gen,
                        observed_member: n.control_plane_member,
                    });
                }
            }
            SaasAction::RevokeAtControlPlane => n.control_plane_member = false,
            SaasAction::InternalCachePurge => {
                n.purge_gen += 1;
                n.cache = None;
            }
            SaasAction::FinishFetch(i) => {
                if let Some(f) = n.in_flight[i].take() {
                    if !self.hardened || f.started_gen == n.purge_gen {
                        n.cache = Some(Cache {
                            member: f.observed_member,
                            expires: n.now + 2,
                            generation: f.started_gen,
                        });
                        if f.started_gen < n.purge_gen && f.observed_member {
                            n.stale_resurrection = true;
                        }
                    }
                }
            }
            SaasAction::Tick => n.now += 1,
            SaasAction::GatewayAuthorize => {
                if let Some(c) = n.cache {
                    if c.expires >= n.now
                        && c.member
                        && !n.control_plane_member
                        && c.generation < n.purge_gen
                    {
                        n.unauthorized_cache_use = true;
                    }
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("no_stale_membership_resurrection", |_, s| {
                !s.stale_resurrection
            }),
            Property::<Self>::always("cache_never_authorizes_revoked_member", |_, s| {
                !s.unauthorized_cache_use
            }),
            Property::<Self>::sometimes("fetch_purge_and_gateway_race_is_reachable", |_, s| {
                s.purge_gen > 0 && (!s.in_flight.iter().all(Option::is_none) || s.cache.is_some())
            }),
        ]
    }
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct NonceState {
    pub now: u8,
    pub table: BTreeMap<u8, u8>,
    pub history: BTreeMap<u8, u8>,
    pub next: u8,
    pub replay_accepted: bool,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum NonceAction {
    Fresh,
    Replay(u8),
    Tick,
}
#[derive(Debug, Clone, Copy)]
pub struct HmacNonceModel {
    pub hardened: bool,
}
impl HmacNonceModel {
    pub fn new(hardened: bool) -> Self {
        Self { hardened }
    }
}
impl Model for HmacNonceModel {
    type State = NonceState;
    type Action = NonceAction;
    fn init_states(&self) -> Vec<NonceState> {
        vec![NonceState {
            now: 0,
            table: BTreeMap::new(),
            history: BTreeMap::new(),
            next: 0,
            replay_accepted: false,
        }]
    }
    fn actions(&self, s: &NonceState, a: &mut Vec<NonceAction>) {
        if s.next < 4 {
            a.push(NonceAction::Fresh);
        }
        for n in s.history.keys() {
            a.push(NonceAction::Replay(*n));
        }
        if s.now < 3 {
            a.push(NonceAction::Tick);
        }
    }
    fn next_state(&self, s: &NonceState, action: NonceAction) -> Option<NonceState> {
        let mut n = s.clone();
        match action {
            NonceAction::Tick => n.now += 1,
            NonceAction::Fresh => {
                let expired: Vec<u8> = n
                    .table
                    .iter()
                    .filter(|(_, t)| n.now.saturating_sub(**t) > 2)
                    .map(|(k, _)| *k)
                    .collect();
                for k in expired {
                    n.table.remove(&k);
                }
                if n.table.len() < 2 {
                    let id = n.next;
                    n.next += 1;
                    n.table.insert(id, n.now);
                    n.history.insert(id, n.now);
                } else if !self.hardened {
                    if let Some((&old, _)) = n.table.iter().next() {
                        n.table.remove(&old);
                    }
                    let id = n.next;
                    n.next += 1;
                    n.table.insert(id, n.now);
                    n.history.insert(id, n.now);
                }
            }
            NonceAction::Replay(id) => {
                if let Some(issued) = n.history.get(&id) {
                    if n.now.saturating_sub(*issued) <= 2 && !n.table.contains_key(&id) {
                        n.replay_accepted = true;
                    }
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("no_nonce_replay_is_accepted", |_, s| !s.replay_accepted),
            Property::<Self>::sometimes("nonce_capacity_and_replay_are_explored", |_, s| {
                s.history.len() >= 2
            }),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn hardened_saas_is_safe() {
        let c = SaasPurgeModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
        let c = HmacNonceModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn authorization_observes_the_purge_boundary_in_both_protocols() {
        for hardened in [false, true] {
            let model = SaasPurgeModel::new(hardened);
            let mut s = model.init_states().pop().unwrap();
            s.control_plane_member = false;
            s.cache = Some(Cache {
                member: true,
                expires: 2,
                generation: 0,
            });
            // Inject a stale entry to exercise the observer even when the
            // hardened publication guard makes this state unreachable.
            for (purge_gen, now, violation) in [(0, 0, false), (1, 2, true), (1, 3, false)] {
                s.purge_gen = purge_gen;
                s.now = now;
                let next = model.next_state(&s, SaasAction::GatewayAuthorize).unwrap();
                assert_eq!(next.unauthorized_cache_use, violation);
            }
        }
    }

    #[test]
    fn as_is_finds_fetch_and_nonce_counterexamples() {
        let c = SaasPurgeModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_stale_membership_resurrection").is_some());
        assert!(c
            .discovery("cache_never_authorizes_revoked_member")
            .is_some());
        let c = HmacNonceModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_nonce_replay_is_accepted").is_some());
    }
}
