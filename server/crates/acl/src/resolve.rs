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
        out.retain(|u| can_administer(self.users.get(u).map(|entry| entry.kind)));
        out
    }

    /// True for a service account of the directory.
    pub fn is_service(&self, name: &str) -> bool {
        self.users
            .get(name)
            .is_some_and(|e| e.kind == crate::model::IdentityKind::Service)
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

    #[test]
    fn service_account_never_admin_in_scope_or_path_for_all_role_combinations() {
        let roles = [Role::Read, Role::Write, Role::Admin];
        for &root in &roles {
            for &group in &roles {
                for &folder in &roles {
                    for &file in &roles {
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
                        let mut groups = BTreeSet::new();
                        groups.insert("agent-ci".to_string());
                        acl.groups.insert("ops".into(), groups);
                        let mut grants = std::collections::BTreeMap::new();
                        grants.insert("agent-ci".into(), root);
                        grants.insert(ALL_GROUP.to_string(), group);
                        grants.insert("@ops".into(), folder);
                        let scope = Scope {
                            inherit: true,
                            push_mode: None,
                            history_on_grant: None,
                            secrets_ci: BTreeSet::new(),
                            grants: grants.clone(),
                        };
                        acl.perms.insert(
                            "".into(),
                            crate::model::PermFile {
                                version: 2,
                                folder: scope,
                                files: std::collections::BTreeMap::new(),
                                symlinks: None,
                            },
                        );
                        let mut child_grants = std::collections::BTreeMap::new();
                        child_grants.insert("agent-ci".into(), folder);
                        let mut files = std::collections::BTreeMap::new();
                        files.insert(
                            "f".into(),
                            Scope {
                                inherit: true,
                                push_mode: None,
                                history_on_grant: None,
                                secrets_ci: BTreeSet::new(),
                                grants: [("agent-ci".to_string(), file)].into_iter().collect(),
                            },
                        );
                        acl.perms.insert(
                            "sub".into(),
                            crate::model::PermFile {
                                version: 2,
                                folder: Scope {
                                    inherit: true,
                                    push_mode: None,
                                    history_on_grant: None,
                                    secrets_ci: BTreeSet::new(),
                                    grants: child_grants,
                                },
                                files,
                                symlinks: None,
                            },
                        );
                        assert!(!acl.scope_admins(&acl.perms[""].folder).contains("agent-ci"));
                        assert_ne!(acl.dir_role("agent-ci", "sub"), Some(Role::Admin));
                        assert_ne!(acl.file_role("agent-ci", "sub/f"), Some(Role::Admin));
                    }
                }
            }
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
        assert_eq!(
            combine(scope.inherit, acc_a, acl.granted(&scope, "u")),
            combine(scope.inherit, acc_b, acl.granted(&scope, "u"))
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    #[kani::solver(kissat)]
    fn kani_service_never_admin_in_scope_or_path() {
        let roles = kani::any::<[[u8; 3]; 3]>();
        let counts = kani::any::<[usize; 3]>();
        let inherit = kani::any::<[bool; 3]>();
        let depth = kani::any::<usize>() % 4;
        let start = (kani::any::<u8>() % 4).checked_sub(1).map(role);
        let levels = || {
            (0..depth).map(|i| {
                (
                    inherit[i],
                    roles[i][..counts[i] % 4].iter().map(|r| role(*r)),
                )
            })
        };
        let service = role_along(IdentityKind::Service, start, levels());
        let person = role_along(IdentityKind::User, start, levels());
        let k = match kani::any::<u8>() % 3 {
            0 => None,
            1 => Some(IdentityKind::User),
            _ => Some(IdentityKind::Service),
        };
        kani::cover!(depth == 3 && person == Some(Role::Admin));
        kani::cover!(k == Some(IdentityKind::User));
        assert!(service != Some(Role::Admin));
        assert_eq!(service.is_none(), person.is_none());
        assert_eq!(service, person.map(|r| r.min(Role::Write)));
        assert_eq!(can_administer(k), k == Some(IdentityKind::User));
    }
}
