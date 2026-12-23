//! M5a: scoped purge generations. M5b: bounded nonce replay protection.
use stateright::{Model, Property};
use std::collections::BTreeMap;

// Two tenants share a repository name. One tenant also has a second repository.
type Key = (u8, u8);
const KEYS: [Key; 3] = [(0, 0), (0, 1), (1, 0)];

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Fetch {
    key: Key,
    started_gen: u8,
    observed_member: bool,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Cache {
    member: bool,
    expires: u8,
    generation: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub struct Repo {
    control_plane_member: bool,
    purge_gen: u8,
    cache: Option<Cache>,
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct SaasState {
    repos: BTreeMap<Key, Repo>,
    in_flight: [Option<Fetch>; 2],
    now: u8,
    stale_resurrection: bool,
    unauthorized_cache_use: bool,
    unrelated_invalidation: bool,
    events: u8,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum SaasAction {
    StartFetch(Key, usize),
    RevokeAtControlPlane(Key),
    InternalCachePurge(Key),
    FinishFetch(usize),
    Tick,
    GatewayAuthorize(Key),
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
        let initial = Repo {
            control_plane_member: true,
            purge_gen: 0,
            cache: None,
        };
        vec![SaasState {
            repos: KEYS.map(|k| (k, initial)).into(),
            in_flight: [None, None],
            now: 0,
            stale_resurrection: false,
            unauthorized_cache_use: false,
            unrelated_invalidation: false,
            events: 0,
        }]
    }
    fn actions(&self, s: &SaasState, a: &mut Vec<SaasAction>) {
        if s.events >= 6 {
            return;
        }
        for (slot, fetch) in s.in_flight.iter().enumerate() {
            if fetch.is_some() {
                a.push(SaasAction::FinishFetch(slot));
            } else {
                a.extend(KEYS.map(|key| SaasAction::StartFetch(key, slot)));
            }
        }
        for (&key, repo) in &s.repos {
            if repo.control_plane_member {
                a.push(SaasAction::RevokeAtControlPlane(key));
            }
            if repo.cache.is_some() {
                a.push(SaasAction::GatewayAuthorize(key));
            }
            a.push(SaasAction::InternalCachePurge(key));
        }
        if s.now < 4 {
            a.push(SaasAction::Tick);
        }
    }
    fn next_state(&self, s: &SaasState, action: SaasAction) -> Option<SaasState> {
        let mut n = s.clone();
        n.events += 1;
        match action {
            SaasAction::StartFetch(key, slot) => {
                let repo = s.repos[&key];
                n.in_flight[slot] = Some(Fetch {
                    key,
                    started_gen: repo.purge_gen,
                    observed_member: repo.control_plane_member,
                });
            }
            SaasAction::RevokeAtControlPlane(key) => {
                n.repos.get_mut(&key)?.control_plane_member = false
            }
            SaasAction::InternalCachePurge(target) => {
                // The negative control uses a global generation and unguarded publication.
                for (&key, repo) in &mut n.repos {
                    if !self.hardened || key == target {
                        repo.purge_gen += 1;
                        repo.cache = None;
                    }
                }
                // Compare both cached values and generations: a generation bump alone
                // can suppress a valid in-flight result for an unrelated repository.
                n.unrelated_invalidation |= s
                    .repos
                    .iter()
                    .any(|(key, before)| *key != target && n.repos[key] != *before);
            }
            SaasAction::FinishFetch(slot) => {
                let f = n.in_flight[slot].take()?;
                let repo = n.repos.get_mut(&f.key)?;
                if !self.hardened || f.started_gen == repo.purge_gen {
                    repo.cache = Some(Cache {
                        member: f.observed_member,
                        expires: n.now + 2,
                        generation: f.started_gen,
                    });
                    n.stale_resurrection |= f.started_gen != repo.purge_gen;
                }
            }
            SaasAction::Tick => n.now += 1,
            SaasAction::GatewayAuthorize(key) => {
                let repo = s.repos[&key];
                if let Some(c) = repo.cache {
                    n.unauthorized_cache_use |= c.expires >= n.now
                        && c.member
                        && !repo.control_plane_member
                        && c.generation < repo.purge_gen;
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("no_stale_membership_resurrection", |_, s| {
                !s.stale_resurrection
                    && s.repos
                        .values()
                        .all(|r| r.cache.is_none_or(|c| c.generation == r.purge_gen))
            }),
            Property::<Self>::always("cache_never_authorizes_revoked_member", |_, s| {
                !s.unauthorized_cache_use
            }),
            Property::<Self>::always("purge_leaves_other_tenants_and_repos_unchanged", |_, s| {
                !s.unrelated_invalidation
            }),
            Property::<Self>::sometimes(
                "scoped_purge_races_with_fetch_and_preserves_neighbors",
                |_, s| {
                    s.in_flight
                        .iter()
                        .flatten()
                        .any(|f| f.key == KEYS[0] && f.started_gen < s.repos[&f.key].purge_gen)
                        && KEYS[1..].iter().all(|k| s.repos[k].cache.is_some())
                },
            ),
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
            let repo = s.repos.get_mut(&KEYS[0]).unwrap();
            repo.control_plane_member = false;
            repo.cache = Some(Cache {
                member: true,
                expires: 2,
                generation: 0,
            });
            // Inject a stale entry to exercise the observer even when the
            // hardened publication guard makes this state unreachable.
            for (purge_gen, now, violation) in [(0, 0, false), (1, 2, true), (1, 3, false)] {
                s.repos.get_mut(&KEYS[0]).unwrap().purge_gen = purge_gen;
                s.now = now;
                let next = model
                    .next_state(&s, SaasAction::GatewayAuthorize(KEYS[0]))
                    .unwrap();
                assert_eq!(next.unauthorized_cache_use, violation);
            }
        }
    }

    #[test]
    fn negative_controls_find_fetch_invalidation_and_nonce_counterexamples() {
        let c = SaasPurgeModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_stale_membership_resurrection").is_some());
        assert!(c
            .discovery("cache_never_authorizes_revoked_member")
            .is_some());
        assert!(c
            .discovery("purge_leaves_other_tenants_and_repos_unchanged")
            .is_some());
        let c = HmacNonceModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_nonce_replay_is_accepted").is_some());
    }
}
