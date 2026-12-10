//! Annuaire des personnes (`.org/users.yaml`) : du sujet prouvé par le fournisseur d'identité au
//! nom utilisé dans les règles.
//!
//! La clé d'identité est le couple (`iss`, `sub`) : unique chez l'émetteur et jamais réattribué,
//! contrairement à l'email. Les règles gardent des noms lisibles (`etienne`, `@dev`) ;
//! l'annuaire est le seul endroit qui relie un nom à un sujet.

use crate::model::{Acl, UserEntry};

/// Ce que le fournisseur d'identité a prouvé.
#[derive(Debug, Clone, Copy)]
pub struct Claimed<'a> {
    /// Émetteur du jeton. `None` : fournisseur sans émetteur (identité `dev` de test), dont le
    /// nom est pris tel quel.
    pub issuer: Option<&'a str>,
    /// Revendication `sub`.
    pub subject: &'a str,
    /// Email vérifié, en minuscules.
    pub email: Option<&'a str>,
    /// Nom calculé par le fournisseur (partie locale de l'email, ou revendication choisie).
    pub derived: &'a str,
}

/// Nom retenu pour une requête.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Person {
    /// Provider without issuer (`dev` test identity): the provider's name.
    Derived(String),
    /// Couple (`iss`, `sub`) trouvé dans l'annuaire.
    Bound(String),
    /// Entrée sans `sub` reconnue par son email vérifié : à lier en ajoutant `sub`.
    Pending(String),
    /// Inconnu de l'annuaire : un nom qui n'y figure pas, donc qui n'a que les droits de `@all`.
    Unlisted(String),
}

impl Person {
    pub fn name(&self) -> &str {
        match self {
            Person::Derived(n) | Person::Bound(n) | Person::Pending(n) | Person::Unlisted(n) => n,
        }
    }
}

/// Refus : le nom calculé appartient à une autre personne de l'annuaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameTaken(pub String);

fn issuer_matches(entry: &UserEntry, issuer: &str) -> bool {
    entry
        .iss
        .as_deref()
        .is_none_or(|want| want == issuer.trim_end_matches('/'))
}

impl Acl {
    /// Nom de la personne `who` au regard de l'annuaire.
    ///
    /// 1. Without issuer (`dev`): the provider's name.
    /// 2. (`iss`, `sub`) déclaré : le nom de l'entrée.
    /// 3. Entrée sans `sub` dont l'email vaut l'email vérifié : le nom de l'entrée (en attente).
    /// 4. Sinon le nom du fournisseur, s'il n'est pas déclaré ; déclaré pour quelqu'un d'autre :
    ///    refus, pour qu'un autre compte ne prenne jamais les droits d'un nom déjà attribué.
    pub fn resolve_person(&self, who: Claimed<'_>) -> Result<Person, NameTaken> {
        let users = &self.users;
        let Some(issuer) = who.issuer else {
            return Ok(Person::Derived(who.derived.to_string()));
        };
        if let Some((name, _)) = users
            .iter()
            .find(|(_, e)| e.sub.as_deref() == Some(who.subject) && issuer_matches(e, issuer))
        {
            return Ok(Person::Bound(name.clone()));
        }
        if let Some(email) = who.email {
            if let Some((name, _)) = users.iter().find(|(_, e)| {
                e.sub.is_none() && e.email.as_deref() == Some(email) && issuer_matches(e, issuer)
            }) {
                return Ok(Person::Pending(name.clone()));
            }
        }
        if users.contains_key(who.derived) {
            return Err(NameTaken(who.derived.to_string()));
        }
        Ok(Person::Unlisted(who.derived.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = "https://clerk.acme.test";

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
        }
    }

    const DIR: &str = "version: 2\nusers:\n  etienne:\n    admin: true\n    iss: https://clerk.acme.test/\n    sub: user_1\n    email: Etienne@acme.test\n  claire:\n    email: claire@acme.test\n";

    #[test]
    fn the_directory_is_required() {
        let e = Acl::from_files(vec![(".permissions", "version: 2\ngrants:\n  bob: read\n")])
            .unwrap_err()
            .to_string();
        assert!(e.contains(".org/users.yaml : missing"), "{e}");
        let v1 = "version: 1\nusers:\n  bob:\n    sub: a\n";
        let e = Acl::from_files(vec![(".org/users.yaml", v1)])
            .unwrap_err()
            .to_string();
        assert!(e.contains("version must be 2"), "{e}");
    }

    #[test]
    fn admins_come_from_the_directory() {
        let a = acl(DIR);
        assert!(a.is_admin("etienne"));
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
            a.resolve_person(who("user_1", Some("et@gmail.com"), "et")),
            Ok(Person::Bound("etienne".into()))
        );
    }

    #[test]
    fn another_issuer_is_another_person() {
        let a = acl(DIR);
        let mut w = who("user_1", None, "zoe");
        w.issuer = Some("https://other.test");
        assert_eq!(a.resolve_person(w), Ok(Person::Unlisted("zoe".into())));
    }

    #[test]
    fn email_binds_only_entries_without_subject() {
        let a = acl(DIR);
        assert_eq!(
            a.resolve_person(who("user_9", Some("claire@acme.test"), "claire")),
            Ok(Person::Pending("claire".into()))
        );
        // etienne a un sub : son email ne suffit plus.
        assert_eq!(
            a.resolve_person(who("user_9", Some("etienne@acme.test"), "etienne")),
            Err(NameTaken("etienne".into()))
        );
    }

    #[test]
    fn a_declared_name_is_never_taken_by_another_account() {
        let a = acl(DIR);
        assert_eq!(
            a.resolve_person(who("user_7", Some("etienne@gmail.com"), "etienne")),
            Err(NameTaken("etienne".into()))
        );
        assert_eq!(
            a.resolve_person(who("user_7", Some("zoe@gmail.com"), "zoe")),
            Ok(Person::Unlisted("zoe".into()))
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
        assert!(e.contains("\"etiene\" absent"), "{e}");
        assert!(e.contains("\"bob\" absent"), "{e}");
        assert!(e.contains("\"alice\" absent"), "{e}");
        assert!(!e.contains("agent-ci"), "{e}");
        assert!(!e.contains("\"etienne\" absent"), "{e}");
    }

    #[test]
    fn directory_entries_are_checked() {
        let bad = [
            (
                "version: 2\nusers:\n  Etienne:\n    sub: a\n",
                "nom invalide",
            ),
            (
                "version: 2\nusers:\n  e:\n    iss: x\n",
                "sans sub ni email",
            ),
            (
                "version: 2\nusers:\n  a:\n    sub: s\n  b:\n    sub: s\n",
                "même sub",
            ),
            (
                "version: 2\nusers:\n  a:\n    email: X@a.t\n  b:\n    email: x@a.t\n",
                "même email",
            ),
            (
                "version: 2\nusers:\n  a:\n    email: nope\n",
                "email invalide",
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
        // Même sub chez deux émetteurs : deux personnes distinctes.
        let ok = "version: 2\nusers:\n  a:\n    iss: https://one\n    sub: s\n  b:\n    iss: https://two\n    sub: s\n";
        assert!(Acl::from_files(vec![(".org/users.yaml", ok)]).is_ok());
    }
}
