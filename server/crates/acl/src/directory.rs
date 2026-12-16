//! Directory of identities (`.org/identities.yaml`, legacy `.org/users.yaml`): maps the subject
//! proven by the identity provider to the name used in permission rules, for people and service
//! accounts alike.
//!
//! The identity key is the (`iss`, `sub`) pair: unique at the issuer and never reassigned,
//! unlike email. Rules keep human-readable names (`etienne`, `@dev`); the directory is the
//! only place that binds a name to a subject.

use crate::model::{Acl, IdentityKind, UserEntry};

/// What the identity provider proved.
#[derive(Debug, Clone, Copy)]
pub struct Claimed<'a> {
    /// Token issuer. `None`: issuerless provider (`dev` test identity), whose name is kept as-is.
    pub issuer: Option<&'a str>,
    /// `sub` claim.
    pub subject: &'a str,
    /// Verified email, lowercased.
    pub email: Option<&'a str>,
    /// Name derived by the provider (email local part, or configured claim).
    pub derived: &'a str,
    /// Machine token (`sub` = `mch_…`): matches service accounts only, never a person.
    pub machine: bool,
}

/// Resolved name for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Person {
    /// Provider without issuer (`dev` test identity): the provider's name.
    Derived(String),
    /// (`iss`, `sub`) pair found in the directory.
    Bound(String),
    /// Entry without `sub` matched by verified email: bind by adding `sub`.
    Pending(String),
}

impl Person {
    pub fn name(&self) -> &str {
        match self {
            Person::Derived(n) | Person::Bound(n) | Person::Pending(n) => n,
        }
    }
}

/// Refusal: the person is absent from the directory (`Unlisted`), or the derived name belongs to
/// another person in the directory (`NameTaken`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryError {
    Unlisted,
    NameTaken(String),
}

fn issuer_matches(entry: &UserEntry, issuer: &str) -> bool {
    entry
        .iss
        .as_deref()
        .is_none_or(|want| want == issuer.trim_end_matches('/'))
}

impl Acl {
    /// Resolved name for `who` according to the directory.
    ///
    /// 1. Without issuer (`dev`): the provider's name.
    /// 2. Declared (`iss`, `sub`): the entry's name.
    /// 3. Entry without `sub` whose email matches the verified email: the entry's name (pending).
    /// 4. Otherwise reject: [`DirectoryError::NameTaken`] if the provider's name is declared for
    ///    someone else, so another account can never assume the permissions of an already-assigned
    ///    name; [`DirectoryError::Unlisted`] if the person is not in the directory at all.
    pub fn resolve_person(&self, who: Claimed<'_>) -> Result<Person, DirectoryError> {
        let Some(issuer) = who.issuer else {
            return Ok(Person::Derived(who.derived.to_string()));
        };
        // A person's token never opens a service account, and a machine never opens a person.
        let want = if who.machine {
            IdentityKind::Service
        } else {
            IdentityKind::User
        };
        let users = self.users.iter().filter(|(_, e)| e.kind == want);
        if let Some((name, _)) = users
            .clone()
            .find(|(_, e)| e.sub.as_deref() == Some(who.subject) && issuer_matches(e, issuer))
        {
            return Ok(Person::Bound(name.clone()));
        }
        if who.machine {
            return Err(DirectoryError::Unlisted);
        }
        if let Some(email) = who.email {
            if let Some((name, _)) = users.clone().find(|(_, e)| {
                e.sub.is_none() && e.email.as_deref() == Some(email) && issuer_matches(e, issuer)
            }) {
                return Ok(Person::Pending(name.clone()));
            }
        }
        if self.users.contains_key(who.derived) {
            return Err(DirectoryError::NameTaken(who.derived.to_string()));
        }
        Err(DirectoryError::Unlisted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = "https://auth.acme.test";

    fn acl(users: &str) -> Acl {
        let files = vec![
            (".org/users.yaml", users),
            (
                ".permissions",
                "version: 2\ngrants:\n  \"@all\": read\n  etienne: admin\n",
            ),
        ];
        Acl::from_files(files).unwrap()
    }

    fn who<'a>(sub: &'a str, email: Option<&'a str>, derived: &'a str) -> Claimed<'a> {
        Claimed {
            issuer: Some(ISS),
            subject: sub,
            email,
            derived,
            machine: false,
        }
    }

    const DIR: &str = "version: 2\nusers:\n  etienne:\n    admin: true\n    iss: https://auth.acme.test/\n    sub: user_1\n    email: Etienne@acme.test\n  claire:\n    email: claire@acme.test\n";

    #[test]
    fn the_directory_is_required() {
        let e = Acl::from_files(vec![(".permissions", "version: 2\ngrants:\n  bob: read\n")])
            .unwrap_err()
            .to_string();
        assert!(e.contains(".org/identities.yaml: missing"), "{e}");
        let v1 = "version: 1\nusers:\n  bob:\n    sub: a\n";
        let e = Acl::from_files(vec![(".org/users.yaml", v1)])
            .unwrap_err()
            .to_string();
        assert!(e.contains("version must be 2"), "{e}");
    }

    #[test]
    fn admins_come_from_the_root_permissions() {
        let a = acl(DIR);
        assert!(a.is_admin("etienne"));
        assert!(!a.is_admin("claire"));
        // A legacy `admin: true` entry without an `admin` grant at the root is not an admin.
        let dir = "version: 2\nusers:\n  etienne:\n    admin: true\n    sub: user_1\n  claire:\n    admin: true\n    email: claire@acme.test\n";
        let a = acl(dir);
        assert!(a.is_admin("etienne"));
        assert!(!a.is_admin("claire"));
        // `admin` granted only below the root does not make a repository admin.
        let a = Acl::from_files(vec![
            (".org/users.yaml", DIR),
            (".permissions", "version: 2\ngrants:\n  etienne: admin\n"),
            ("dev/.permissions", "version: 2\ngrants:\n  claire: admin\n"),
        ])
        .unwrap();
        assert!(!a.is_admin("claire"));
        // A legacy .org/admins.yaml grants nothing.
        let a = Acl::from_files(vec![
            (".org/users.yaml", DIR),
            (".org/admins.yaml", "version: 1\nadmins:\n  - claire\n"),
        ])
        .unwrap();
        assert!(!a.is_admin("claire"));
    }

    #[test]
    fn subject_wins_over_email_and_derived_name() {
        let a = acl(DIR);
        assert_eq!(
            a.resolve_person(who("user_1", Some("et@example.test"), "et")),
            Ok(Person::Bound("etienne".into()))
        );
    }

    #[test]
    fn another_issuer_is_another_person() {
        let a = acl(DIR);
        let mut w = who("user_1", None, "zoe");
        w.issuer = Some("https://other.test");
        assert_eq!(a.resolve_person(w), Err(DirectoryError::Unlisted));
    }

    #[test]
    fn email_binds_only_entries_without_subject() {
        let a = acl(DIR);
        assert_eq!(
            a.resolve_person(who("user_9", Some("claire@acme.test"), "claire")),
            Ok(Person::Pending("claire".into()))
        );
        // etienne has a sub: email alone is no longer enough.
        assert_eq!(
            a.resolve_person(who("user_9", Some("etienne@acme.test"), "etienne")),
            Err(DirectoryError::NameTaken("etienne".into()))
        );
    }

    #[test]
    fn a_declared_name_is_never_taken_by_another_account() {
        let a = acl(DIR);
        assert_eq!(
            a.resolve_person(who("user_7", Some("etienne@example.test"), "etienne")),
            Err(DirectoryError::NameTaken("etienne".into()))
        );
        assert_eq!(
            a.resolve_person(who("user_7", Some("zoe@example.test"), "zoe")),
            Err(DirectoryError::Unlisted)
        );
    }

    /// Issue #187: `a+b@…` and `a-b@…` both derive `a-b`. The derived name is only a hint: each
    /// account gets the entry bound to its own subject or exact email, never the other's.
    #[test]
    fn a_shared_derived_name_never_shares_rights() {
        let dir = "version: 3\nidentities:\n  jdoe2-qa:\n    admin: true\n    iss: https://auth.acme.test\n    sub: user_qa\n    email: jdoe2+qa@example.com\n  a-b:\n    email: a-b@other.test\n";
        let a = Acl::from_files(vec![(".org/identities.yaml", dir)]).unwrap();
        assert_eq!(
            a.resolve_person(who("user_qa", Some("jdoe2+qa@example.com"), "jdoe2-qa")),
            Ok(Person::Bound("jdoe2-qa".into()))
        );
        // Another account deriving the same name: refused, even with a similar address.
        assert_eq!(
            a.resolve_person(who("user_other", Some("jdoe2-qa@example.com"), "jdoe2-qa")),
            Err(DirectoryError::NameTaken("jdoe2-qa".into()))
        );
        // `a+b@other.test` derives `a-b` but is not the pending `a-b@other.test`.
        assert_eq!(
            a.resolve_person(who("user_ab", Some("a+b@other.test"), "a-b")),
            Err(DirectoryError::NameTaken("a-b".into()))
        );
        assert_eq!(
            a.resolve_person(who("user_ab", Some("a-b@other.test"), "a-b")),
            Ok(Person::Pending("a-b".into()))
        );
        // Same local part at another domain: a different person, refused.
        assert_eq!(
            a.resolve_person(who("user_x", Some("jdoe2+qa@other.test"), "jdoe2-qa")),
            Err(DirectoryError::NameTaken("jdoe2-qa".into()))
        );
    }

    #[test]
    fn issuerless_provider_keeps_its_name() {
        let a = acl(DIR);
        let mut w = who("etienne", None, "etienne");
        w.issuer = None;
        assert_eq!(a.resolve_person(w), Ok(Person::Derived("etienne".into())));
    }

    #[test]
    fn names_in_rules_must_be_declared() {
        let files = vec![
            (
                ".org/users.yaml",
                "version: 2\nusers:\n  etienne:\n    admin: true\n    sub: user_1\n",
            ),
            (
                ".org/groups/dev.yaml",
                "version: 1\nmembers:\n  - bob\n  - etiene\n",
            ),
            (
                "dev/.permissions",
                "version: 2\ngrants:\n  \"@dev\": write\n  alice: admin\n  agent-ci: read\n",
            ),
        ];
        let e = Acl::from_files(files).unwrap_err().to_string();
        assert!(e.contains("\"etiene\" missing"), "{e}");
        assert!(e.contains("\"bob\" missing"), "{e}");
        assert!(e.contains("\"alice\" missing"), "{e}");
        assert!(!e.contains("agent-ci"), "{e}");
        assert!(!e.contains("\"etienne\" missing"), "{e}");
    }

    #[test]
    fn directory_entries_are_checked() {
        let bad = [
            (
                "version: 2\nusers:\n  Etienne:\n    sub: a\n",
                "invalid name",
            ),
            (
                "version: 2\nusers:\n  e:\n    iss: x\n",
                "missing sub and email",
            ),
            (
                "version: 2\nusers:\n  a:\n    sub: s\n  b:\n    sub: s\n",
                "share the same sub",
            ),
            (
                "version: 2\nusers:\n  a:\n    email: X@a.t\n  b:\n    email: x@a.t\n",
                "share the same email",
            ),
            (
                "version: 2\nusers:\n  a:\n    email: nope\n",
                "invalid email",
            ),
            (
                "version: 2\nusers:\n  a:\n    sub: s\n    phone: 1\n",
                "unknown field",
            ),
            (
                "version: 2\nusers:\n  a:\n    sub: s\n    admin: yes-please\n",
                "admin",
            ),
        ];
        for (text, want) in bad {
            let e = Acl::from_files(vec![(".org/users.yaml", text)])
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{text} → {e}");
        }
        // Same sub at two different issuers: two distinct people.
        let ok = "version: 2\nusers:\n  a:\n    iss: https://one\n    sub: s\n  b:\n    iss: https://two\n    sub: s\n";
        assert!(Acl::from_files(vec![(".org/users.yaml", ok)]).is_ok());
    }

    const IDS: &str = "version: 3\nidentities:\n  etienne:\n    admin: true\n    iss: https://auth.acme.test\n    sub: user_1\n  claire:\n    email: claire@acme.test\n  agent-ci:\n    type: service\n    owner: etienne\n    iss: https://auth.acme.test\n    sub: mch_1\n";

    fn ids(perms: &str) -> Result<Acl, crate::AclErrors> {
        Acl::from_files(vec![(".org/identities.yaml", IDS), (".permissions", perms)])
    }

    #[test]
    fn identities_hold_people_and_service_accounts() {
        let a = ids("version: 2\ngrants:\n  \"@all\": read\n  agent-ci: write\n").unwrap();
        assert!(a.is_service("agent-ci"));
        assert!(!a.is_service("etienne"));
        let mut m = who("mch_1", None, "machine");
        m.machine = true;
        assert_eq!(a.resolve_person(m), Ok(Person::Bound("agent-ci".into())));
        // A person's token with the machine's subject never opens the service account.
        assert_eq!(
            a.resolve_person(who("mch_1", None, "x")),
            Err(DirectoryError::Unlisted)
        );
        // A machine token never opens a person, even with a person's subject.
        let mut m = who("user_1", None, "machine");
        m.machine = true;
        assert_eq!(a.resolve_person(m), Err(DirectoryError::Unlisted));
    }

    #[test]
    fn service_accounts_are_not_in_all_and_never_admin() {
        let a = ids("version: 2\ngrants:\n  \"@all\": read\n  etienne: admin\n").unwrap();
        assert_eq!(a.dir_role("claire", ""), Some(crate::Role::Read));
        assert_eq!(a.dir_role("agent-ci", ""), None);
        let e = ids("version: 2\ngrants:\n  agent-ci: admin\n")
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("service account \"agent-ci\" cannot have admin"),
            "{e}"
        );
    }

    #[test]
    fn group_and_all_admin_grants_at_the_root_make_admins_but_never_service_accounts() {
        let a = Acl::from_files([
            (".org/identities.yaml", IDS),
            (".org/groups/ops.yaml", "version: 1\nmembers:\n  - claire\n"),
            (".permissions", "version: 2\ngrants:\n  \"@ops\": admin\n"),
        ])
        .unwrap();
        assert!(a.is_admin("claire"));
        assert!(!a.is_admin("etienne"));
        assert!(!a.is_admin("agent-ci"));
        let a = ids("version: 2\ngrants:\n  \"@all\": admin\n").unwrap();
        assert!(a.is_admin("claire"));
        assert!(a.is_admin("etienne"));
        assert!(!a.is_admin("agent-ci"));
        // A group granted admin below the root only: nobody is a repository admin.
        let a = Acl::from_files([
            (".org/identities.yaml", IDS),
            (".org/groups/ops.yaml", "version: 1\nmembers:\n  - claire\n"),
            (
                "dev/.permissions",
                "version: 2\ngrants:\n  \"@ops\": admin\n",
            ),
        ])
        .unwrap();
        assert!(a.admins.is_empty());
    }

    #[test]
    fn service_accounts_cannot_be_group_members() {
        let e = Acl::from_files([
            (".org/identities.yaml", IDS),
            (
                ".org/groups/ci.yaml",
                "version: 1\nmembers:\n  - agent-ci\n",
            ),
            (".permissions", "version: 2\ngrants:\n  \"@ci\": write\n"),
        ])
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("service account \"agent-ci\" cannot be a group member"),
            "{e}"
        );
    }

    #[test]
    fn service_names_must_be_declared_in_identities() {
        let e = ids("version: 2\ngrants:\n  agent-other: read\n")
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("\"agent-other\" missing from .org/identities.yaml"),
            "{e}"
        );
    }

    #[test]
    fn identity_entries_are_checked() {
        let bad = [
            ("  agent-x:\n    sub: mch_2\n", "reserved for type: service"),
            (
                "  bot:\n    type: service\n    owner: etienne\n    sub: mch_2\n",
                "must be named agent-",
            ),
            (
                "  agent-x:\n    type: service\n    owner: claire2\n    sub: mch_2\n",
                "is not a user",
            ),
            (
                "  agent-x:\n    type: service\n    owner: agent-ci\n    sub: mch_2\n",
                "is not a user",
            ),
            (
                "  agent-x:\n    type: service\n    owner: etienne\n",
                "missing sub",
            ),
            (
                "  agent-x:\n    type: service\n    owner: etienne\n    sub: m\n    email: a@b.c\n",
                "cannot have an email",
            ),
            (
                "  bob:\n    owner: etienne\n    sub: s\n",
                "owner is only for type: service",
            ),
        ];
        for (extra, want) in bad {
            let text = format!("{IDS}{extra}");
            let e = Acl::from_files(vec![(".org/identities.yaml", text.as_str())])
                .unwrap_err()
                .to_string();
            assert!(e.contains(want), "{extra} → {e}");
        }
        // The owner is optional.
        let text = format!("{IDS}  agent-x:\n    type: service\n    sub: mch_2\n");
        assert!(Acl::from_files(vec![(".org/identities.yaml", text.as_str())]).is_ok());
        // The legacy `admin` flag is accepted on a service account too, and grants nothing.
        let text = format!("{IDS}  agent-x:\n    type: service\n    sub: mch_2\n    admin: true\n");
        let a = Acl::from_files(vec![
            (".org/identities.yaml", text.as_str()),
            (".permissions", "version: 2\ngrants:\n  etienne: admin\n"),
        ])
        .unwrap();
        assert!(!a.is_admin("agent-x"));
        let e = Acl::from_files(vec![(
            ".org/identities.yaml",
            "version: 2\nidentities: {}\n",
        )])
        .unwrap_err()
        .to_string();
        assert!(e.contains("version must be 3"), "{e}");
    }

    #[test]
    fn both_directories_at_once_are_refused() {
        let e = Acl::from_files(vec![
            (".org/identities.yaml", IDS),
            (".org/users.yaml", DIR),
        ])
        .unwrap_err()
        .to_string();
        assert!(e.contains("replaced by .org/identities.yaml"), "{e}");
        assert_eq!(acl(DIR).directory_path, ".org/users.yaml");
    }
}
