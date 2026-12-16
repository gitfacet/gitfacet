//! Effective role of a user on a path (algorithm from permissions-spec.md §2).

use crate::model::{Acl, Role, Scope};

pub fn parent_dir(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

pub fn base_name(path: &str) -> &str {
    path.rfind('/').map_or(path, |i| &path[i + 1..])
}

/// Folders from root down to `dir` inclusive: `""`, `a`, `a/b`, …
fn dir_chain(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::once("").chain(
        dir.match_indices('/')
            .map(|(i, _)| &dir[..i])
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
    pub(crate) fn root_admins(&self) -> std::collections::BTreeSet<String> {
        let Some(root) = self.perms.get("") else {
            return Default::default();
        };
        let mut out = std::collections::BTreeSet::new();
        for (principal, role) in &root.folder.grants {
            if *role != Role::Admin {
                continue;
            }
            match principal.strip_prefix('@') {
                Some(crate::model::ALL_GROUP) => out.extend(self.users.keys().cloned()),
                Some(g) => out.extend(self.groups.get(g).into_iter().flatten().cloned()),
                None => {
                    out.insert(principal.clone());
                }
            }
        }
        out.retain(|u| !self.is_service(u));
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
        if self.is_service(user) {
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

    /// `@all` (built-in) matches every authenticated person, without a group file. Service
    /// accounts are not part of it: they only get what is granted to them by name.
    pub(crate) fn matches(&self, principal: &str, user: &str) -> bool {
        match principal.strip_prefix('@') {
            Some(crate::model::ALL_GROUP) => !self.is_service(user),
            Some(g) => {
                !self.is_service(user) && self.groups.get(g).is_some_and(|m| m.contains(user))
            }
            None => principal == user,
        }
    }

    fn apply(&self, scope: &Scope, user: &str, acc: Option<Role>) -> Option<Role> {
        let base = if scope.inherit { acc } else { None };
        scope
            .grants
            .iter()
            .filter(|(p, _)| self.matches(p, user))
            .map(|(_, r)| *r)
            .fold(base, |a, r| a.max(Some(r)))
    }

    /// Role on a folder (`""` = root). `None` = invisible.
    pub fn dir_role(&self, user: &str, dir: &str) -> Option<Role> {
        let role = dir_chain(dir).fold(None, |acc, d| match self.perms.get(d) {
            Some(p) => self.apply(&p.folder, user, acc),
            None => acc,
        });
        self.cap(user, role)
    }

    /// Role on a file, including `files:` overrides. `None` = invisible.
    pub fn file_role(&self, user: &str, path: &str) -> Option<Role> {
        let dir = parent_dir(path);
        let role = self.dir_role(user, dir);
        match self
            .perms
            .get(dir)
            .and_then(|p| p.files.get(base_name(path)))
        {
            Some(entry) => self.cap(user, self.apply(entry, user, role)),
            None => role,
        }
    }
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
}
