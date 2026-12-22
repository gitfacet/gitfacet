//! Effective role of a user on a path (algorithm from permissions-spec.md §2).

use std::collections::BTreeSet;

use crate::model::{Acl, IdentityKind, Role, Scope, ALL_GROUP};

pub fn parent_dir(path: &str) -> &str {
    for (i, byte) in path.as_bytes().iter().enumerate().rev() {
        if *byte == b'/' {
            return &path[..i];
        }
    }
    ""
}

pub fn base_name(path: &str) -> &str {
    for (i, byte) in path.as_bytes().iter().enumerate().rev() {
        if *byte == b'/' {
            return &path[i + 1..];
        }
    }
    path
}

fn can_administer(kind: Option<IdentityKind>) -> bool {
    kind == Some(IdentityKind::User)
}

/// Folders from root down to `dir` inclusive: `""`, `a`, `a/b`, …
pub(crate) fn dir_chain(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").chain(
        dir.as_bytes()
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'/')
            .map(move |(i, _)| &dir[..i])
            .chain((!dir.is_empty()).then_some(dir)),
    )
}

impl Acl {
    /// Repository admin: granted `admin` in the root `.permissions`. Changes `.org/`; has no
    /// right beyond what the rules give (an `inherit: false` folder stays closed to them).
    pub fn is_admin(&self, user: &str) -> bool {
        self.admins.contains(user)
    }

    /// People granted `admin` in the root `.permissions`: by name, through a group, or through
    /// `@all` (every person of the directory). Service accounts never are.
    pub(crate) fn root_admins(&self) -> BTreeSet<String> {
        self.perms
            .get("")
            .map(|root| self.scope_admins(&root.folder))
            .unwrap_or_default()
    }

    /// Human users granted administrator access by a scope.
    pub fn scope_admins(&self, scope: &Scope) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (principal, role) in &scope.grants {
            if *role != Role::Admin {
                continue;
            }
            match principal.strip_prefix('@') {
                Some(ALL_GROUP) => out.extend(self.users.keys().cloned()),
                Some(group) => out.extend(self.groups.get(group).into_iter().flatten().cloned()),
                None => {
                    out.insert(principal.clone());
                }
            }
        }
        out.retain(|u| {
            can_administer(self.users.get(u).map(|entry| entry.kind))
        });
        out
    }

    /// True for a service account of the directory.
    pub fn is_service(&self, name: &str) -> bool {
        self.users
            .get(name)
            .is_some_and(|e| e.kind == crate::model::IdentityKind::Service)
    }

    /// A service account reads and writes at most: `admin` would let it change its own rights.
    fn cap(&self, user: &str, role: Option<Role>) -> Option<Role> {
        let kind = self
            .users
            .get(user)
            .map_or(IdentityKind::User, |entry| entry.kind);
        Self::cap_role(kind, role)
    }

    fn cap_role(kind: IdentityKind, role: Option<Role>) -> Option<Role> {
        if kind == IdentityKind::Service {
            role.map(|r| r.min(Role::Write))
        } else {
            role
        }
    }

    /// True if `user` has a write role anywhere (any scope granting `write` or `admin`). False:
    /// any push by this identity will be rejected, so the gateway responds without reading the
    /// body (SEC-04).
    pub fn may_write_somewhere(&self, user: &str) -> bool {
        self.perms.values().any(|p| {
            std::iter::once(&p.folder).chain(p.files.values()).any(|s| {
                s.grants
                    .iter()
                    .any(|(pr, r)| *r >= Role::Write && self.matches(pr, user))
            })
        })
    }

    /// `@all` (built-in) matches every directory identity, without a group file. This includes
    /// service accounts. Named groups use the same identity set and may contain services.
    pub(crate) fn matches(&self, principal: &str, user: &str) -> bool {
        match principal.strip_prefix('@') {
            Some(crate::model::ALL_GROUP) => !user.is_empty(),
            Some(g) => self.groups.get(g).is_some_and(|m| m.contains(user)),
            None => principal == user,
        }
    }

    fn apply(&self, scope: &Scope, user: &str, acc: Option<Role>) -> Option<Role> {
        combine(scope.inherit, acc, self.granted(scope, user))
    }

    fn granted<'a>(&'a self, scope: &'a Scope, user: &'a str) -> impl Iterator<Item = Role> + 'a {
        scope
            .grants
            .iter()
            .filter(move |(p, _)| self.matches(p, user))
            .map(|(_, r)| *r)
    }

    fn kind(&self, user: &str) -> IdentityKind {
        self.users
            .get(user)
            .map_or(IdentityKind::User, |entry| entry.kind)
    }

    /// Role on a folder (`""` = root). `None` = invisible.
    pub fn dir_role(&self, user: &str, dir: &str) -> Option<Role> {
        let levels = dir_chain(dir)
            .filter_map(|d| self.perms.get(d))
            .map(|p| (p.folder.inherit, self.granted(&p.folder, user)));
        role_along(self.kind(user), None, levels)
    }

    /// Role on a file, including `files:` overrides. `None` = invisible.
    pub fn file_role(&self, user: &str, path: &str) -> Option<Role> {
        let dir = parent_dir(path);
        let entry = self
            .perms
            .get(dir)
            .and_then(|p| p.files.get(base_name(path)))
            .map(|entry| (entry.inherit, self.granted(entry, user)));
        role_along(self.kind(user), self.dir_role(user, dir), entry.into_iter())
    }
}

/// One level: grants add to what is inherited, or replace it when `inherit` is false.
fn combine(inherit: bool, acc: Option<Role>, grants: impl Iterator<Item = Role>) -> Option<Role> {
    let base = if inherit { acc } else { None };
    grants.fold(base, |a, r| a.max(Some(r)))
}

/// Role after every level from the root down, capped for the kind of identity.
fn role_along<G: Iterator<Item = Role>>(
    kind: IdentityKind,
    start: Option<Role>,
    levels: impl Iterator<Item = (bool, G)>,
) -> Option<Role> {
    Acl::cap_role(
        kind,
        levels.fold(start, |acc, (inherit, grants)| {
            combine(inherit, acc, grants)
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain() {
        assert_eq!(dir_chain("").collect::<Vec<_>>(), vec![""]);
        assert_eq!(
            dir_chain("a/b/c").collect::<Vec<_>>(),
            vec!["", "a", "a/b", "a/b/c"]
        );
    }

    #[test]
    fn path_components_handle_all_separators_and_utf8() {
        for (path, parent, base) in [
            ("", "", ""),
            ("plain", "", "plain"),
            ("/root", "", "root"),
            ("trailing/", "trailing", ""),
            ("a//b", "a/", "b"),
            ("café/élément", "café", "élément"),
        ] {
            assert_eq!(parent_dir(path), parent, "parent of {path:?}");
            assert_eq!(base_name(path), base, "base of {path:?}");
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn role(value: u8) -> Role {
        match value % 3 {
            0 => Role::Read,
            1 => Role::Write,
            _ => Role::Admin,
        }
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_cap_never_allows_service_admin() {
        let r = role(kani::any());
        kani::cover!(r == Role::Admin);
        assert_ne!(
            Acl::cap_role(IdentityKind::Service, Some(r)),
            Some(Role::Admin)
        );
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn kani_apply_inherit_false_severs_previous_role() {
        let acl = Acl::default();
        let has_grant = kani::any::<bool>();
        let grant = role(kani::any());
        let mut grants = std::collections::BTreeMap::new();
        if has_grant {
            grants.insert("u".to_string(), grant);
        }
        let scope = Scope {
            inherit: false,
            push_mode: None,
            history_on_grant: None,
            secrets_ci: std::collections::BTreeSet::new(),
            grants,
        };
        let a = kani::any::<u8>();
        let b = kani::any::<u8>();
        let acc_a = (a % 4).checked_sub(1).map(role);
        let acc_b = (b % 4).checked_sub(1).map(role);
        kani::cover!(acc_a != acc_b);
        assert_eq!(acl.apply(&scope, "u", acc_a), acl.apply(&scope, "u", acc_b));
    }

    fn service_acl(root_role: Role) -> Acl {
        let group_role = role(kani::any());
        let child_role = role(kani::any());
        let mut acl = Acl::default();
        acl.users.insert(
            "agent-ci".into(),
            crate::model::UserEntry {
                kind: IdentityKind::Service,
                owner: Some("alice".into()),
                admin: false,
                iss: None,
                sub: None,
                email: None,
            },
        );
        acl.users.insert(
            "alice".into(),
            crate::model::UserEntry {
                kind: IdentityKind::User,
                owner: None,
                admin: false,
                iss: None,
                sub: None,
                email: None,
            },
        );
        let mut ops = std::collections::BTreeSet::new();
        ops.insert("agent-ci".into());
        acl.groups.insert("ops".into(), ops);
        let mut root_grants = std::collections::BTreeMap::new();
        root_grants.insert("agent-ci".into(), root_role);
        root_grants.insert(ALL_GROUP.to_string(), group_role);
        root_grants.insert("@ops".into(), child_role);
        acl.perms.insert(
            "".into(),
            crate::model::PermFile {
                version: 2,
                folder: Scope {
                    secrets_ci: std::collections::BTreeSet::new(),
                    inherit: true,
                    push_mode: None,
                    history_on_grant: None,
                    grants: root_grants,
                },
                files: std::collections::BTreeMap::new(),
            },
        );
        let mut child_grants = std::collections::BTreeMap::new();
        child_grants.insert("agent-ci".into(), role(kani::any()));
        let mut files = std::collections::BTreeMap::new();
        files.insert(
            "f".into(),
            Scope {
                secrets_ci: std::collections::BTreeSet::new(),
                inherit: true,
                push_mode: None,
                history_on_grant: None,
                grants: child_grants.clone(),
            },
        );
        acl.perms.insert(
            "sub".into(),
            crate::model::PermFile {
                version: 2,
                folder: Scope {
                    secrets_ci: std::collections::BTreeSet::new(),
                    inherit: true,
                    push_mode: None,
                    history_on_grant: None,
                    grants: child_grants.clone(),
                },
                files,
            },
        );
        acl
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn kani_service_never_admin_scope() {
        let root_role = role(kani::any());
        let acl = service_acl(root_role);
        kani::cover!(root_role == Role::Admin);
        assert!(!acl.scope_admins(&acl.perms[""].folder).contains("agent-ci"));
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn kani_service_never_admin_dir() {
        let root_role = role(kani::any());
        let acl = service_acl(root_role);
        kani::cover!(root_role == Role::Admin);
        assert!(acl.dir_role("agent-ci", "sub") != Some(Role::Admin));
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn kani_service_never_admin_file() {
        let root_role = role(kani::any());
        let acl = service_acl(root_role);
        kani::cover!(root_role == Role::Admin);
        assert!(acl.file_role("agent-ci", "sub/f") != Some(Role::Admin));
    }
}
