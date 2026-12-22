//! M2: tenant-qualified policy, advertisement and token caches.
use gitacl_core::types::TenantContext;
use stateright::{Model, Property};
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Tenant {
    A,
    B,
}
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum Action {
    Populate(Tenant),
    Advertise(Tenant),
    ClientRead(Tenant),
    Revoke(Tenant),
    Purge(Tenant),
}
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct State {
    pub policy_cache: BTreeMap<String, Tenant>,
    pub advertisements: BTreeMap<String, Tenant>,
    pub tokens: BTreeMap<String, Tenant>,
    pub revoked_a: bool,
    pub revoked_b: bool,
    pub cross_tenant_read: bool,
    pub observations: u8,
}
#[derive(Debug, Clone, Copy)]
pub struct TenantModel {
    pub scoped: bool,
}
impl TenantModel {
    pub fn new(scoped: bool) -> Self {
        Self { scoped }
    }
}
fn cache_key(scoped: bool, tenant: Tenant) -> String {
    let id = match tenant {
        Tenant::A => "tenant-a",
        Tenant::B => "tenant-b",
    };
    if scoped {
        TenantContext {
            id: id.into(),
            repo: "template".into(),
            branch: "main".into(),
        }
        .cache_key()
        .as_str()
        .into()
    } else {
        "template".into()
    }
}
fn key(scoped: bool, tenant: Tenant, kind: &str) -> String {
    format!("{}\0H\0alice\0{kind}", cache_key(scoped, tenant))
}
fn revoked(s: &State, t: Tenant) -> bool {
    matches!(t, Tenant::A) && s.revoked_a || matches!(t, Tenant::B) && s.revoked_b
}
impl Model for TenantModel {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        vec![State {
            policy_cache: BTreeMap::new(),
            advertisements: BTreeMap::new(),
            tokens: BTreeMap::new(),
            revoked_a: false,
            revoked_b: false,
            cross_tenant_read: false,
            observations: 0,
        }]
    }
    fn actions(&self, s: &State, a: &mut Vec<Action>) {
        for t in [Tenant::A, Tenant::B] {
            if s.observations < 4 {
                a.push(Action::ClientRead(t));
            }
            a.extend([
                Action::Populate(t),
                Action::Advertise(t),
                Action::Revoke(t),
                Action::Purge(t),
            ]);
        }
    }
    fn next_state(&self, s: &State, action: Action) -> Option<State> {
        let mut n = s.clone();
        match action {
            Action::Populate(t) => {
                if !revoked(&n, t) {
                    let k = key(self.scoped, t, "policy");
                    n.policy_cache.insert(k.clone(), t);
                    n.tokens.insert(key(self.scoped, t, "token"), t);
                }
            }
            Action::Advertise(t) => {
                if !revoked(&n, t) {
                    n.advertisements.insert(key(self.scoped, t, "advert"), t);
                }
            }
            Action::ClientRead(t) => {
                n.observations += 1;
                let k = key(self.scoped, t, "policy");
                if let Some(owner) = n.policy_cache.get(&k) {
                    if *owner != t {
                        n.cross_tenant_read = true;
                    }
                }
                let k = key(self.scoped, t, "advert");
                if let Some(owner) = n.advertisements.get(&k) {
                    if *owner != t {
                        n.cross_tenant_read = true;
                    }
                }
                let k = key(self.scoped, t, "token");
                if let Some(owner) = n.tokens.get(&k) {
                    if *owner != t {
                        n.cross_tenant_read = true;
                    }
                }
            }
            Action::Revoke(t) => match t {
                Tenant::A => n.revoked_a = true,
                Tenant::B => n.revoked_b = true,
            },
            Action::Purge(t) => {
                for map in [&mut n.policy_cache, &mut n.advertisements, &mut n.tokens] {
                    map.retain(|k, owner| {
                        *owner != t && !k.starts_with(&cache_key(self.scoped, t))
                    });
                }
            }
        }
        Some(n)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::<Self>::always("no_cross_tenant_read", |_, s| !s.cross_tenant_read),
            Property::<Self>::sometimes("shared_sha_cache_interleavings_are_reachable", |_, s| {
                s.observations > 0
                    && (!s.policy_cache.is_empty()
                        || !s.advertisements.is_empty()
                        || !s.tokens.is_empty())
            }),
        ]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use stateright::{Checker, Model};
    #[test]
    fn hardened_keys_are_safe() {
        let c = TenantModel::new(true).checker().spawn_bfs().join();
        assert!(c.unique_state_count() >= 15);
        c.assert_properties();
    }
    #[test]
    fn unscoped_keys_have_counterexample() {
        let c = TenantModel::new(false).checker().spawn_bfs().join();
        assert!(c.discovery("no_cross_tenant_read").is_some());
    }
}
