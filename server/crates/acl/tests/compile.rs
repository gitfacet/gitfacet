//! Tests against the real rules from etdej/git-acl-demo (copied in fixtures/demo)
//! and tests/fixtures/company-repo. Role cases mirror the web explorer ACL tests.

use std::path::Path;

use acl::{Acl, Claimed, DirectoryError, Role};

/// Fixture rules are stored as `.permissions.fixture`: GitFacet would enforce a tracked
/// `.permissions` as a real rule of this repository.
fn tree_name(name: String) -> String {
    assert_ne!(name, ".permissions", "store it as .permissions.fixture");
    if name == ".permissions.fixture" {
        ".permissions".into()
    } else {
        name
    }
}

fn load(root: &Path) -> Acl {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            if name == ".git" {
                continue;
            }
            let name = tree_name(name);
            let p = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &p, out);
            } else {
                out.push((p, std::fs::read_to_string(e.path()).unwrap()));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, "", &mut files);
    Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).unwrap()
}

fn demo() -> Acl {
    load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/demo"))
}

fn company() -> Acl {
    load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/company-repo"))
}

#[test]
fn roles_like_the_web_explorer() {
    let a = demo();
    assert_eq!(a.file_role("julien", "dev/stack.md"), Some(Role::Read));
    assert_eq!(a.file_role("bob", "dev/stack.md"), Some(Role::Write));
    assert_eq!(a.dir_role("alice", "dev"), Some(Role::Admin));
    assert_eq!(
        a.file_role("claire", "rh/politique-rh.md"),
        Some(Role::Write)
    );
    assert_eq!(a.file_role("claire", "rh/grille-salaires.md"), None);
    assert_eq!(
        a.file_role("carole", "rh/grille-salaires.md"),
        Some(Role::Admin)
    );
    assert_eq!(
        a.file_role("julien", "rh/politique-rh.md"),
        Some(Role::Write)
    );
    assert_eq!(a.dir_role("claire", "rh/confidentiel"), None);
    assert_eq!(
        a.file_role("julien", "direction/annonce-reorg.md"),
        Some(Role::Read)
    );
    assert_eq!(a.file_role("julien", "direction/strategie-2027.md"), None);
    // etienne is the repository admin (admin in the root .permissions), yet a personal space
    // that does not inherit stays closed to him.
    assert!(a.is_admin("etienne"));
    assert_eq!(a.dir_role("etienne", ""), Some(Role::Admin));
    assert_eq!(a.file_role("etienne", "users/alice/notes.md"), None);
    assert_eq!(a.file_role("bob", "users/alice/notes.md"), None);
}

#[test]
fn demo_filters() {
    let a = demo();
    let f = |u: &str| a.compile(u).unwrap();
    // The repository admin only sees what the rules grant him.
    assert_eq!(
        f("etienne").as_deref(),
        Some(":/:exclude[::rh/grille-salaires.md,::rh/confidentiel,::users/alice,::users/bob]")
    );
    assert_eq!(
        f("alice").as_deref(),
        Some(":[:/:exclude[::direction,::rh/grille-salaires.md,::rh/confidentiel,::users/bob],::direction/annonce-reorg.md]")
    );
    assert_eq!(
        f("bob").as_deref(),
        Some(":/:exclude[::direction,::rh/grille-salaires.md,::rh/confidentiel,::users/alice]")
    );
    assert_eq!(
        f("carole").as_deref(),
        Some(":/:exclude[::direction,::users/alice,::users/bob]")
    );
    assert_eq!(
        f("claire").as_deref(),
        Some(":/:exclude[::direction,::rh/grille-salaires.md,::rh/confidentiel,::users/alice,::users/bob]")
    );
    assert_eq!(
        f("julien").as_deref(),
        Some(":[:/:exclude[::direction,::rh/grille-salaires.md,::rh/confidentiel,::users/alice,::users/bob],::direction/annonce-reorg.md]")
    );
    // Built-in @all: an identity absent from all files reads what @all reads, even if
    // the legacy .org/groups/all.yaml does not list it (file ignored).
    assert_eq!(
        f("mallory").as_deref(),
        Some(":/:exclude[::direction,::rh/grille-salaires.md,::rh/confidentiel,::users/alice,::users/bob]")
    );
}

#[test]
fn company_filters_without_root_rules() {
    let a = company();
    let f = |u: &str| a.compile(u).unwrap();
    assert_eq!(
        f("claire").as_deref(),
        Some(":[::hr/:exclude[::hr/private],::skills/]")
    );
    assert_eq!(f("carole").as_deref(), Some(":[::hr/,::skills/]"));
    assert_eq!(f("alice").as_deref(), Some(":[::skills/,::users/alice/]"));
    // No root .permissions: nobody is a repository admin, whatever `admin: true` the directory
    // still carries, and antoine, granted nothing, sees nothing.
    assert!(a.admins.is_empty());
    assert_eq!(f("antoine"), None);
    assert_eq!(f("nobody"), None);
}

#[test]
fn compile_is_deterministic() {
    let a = demo();
    for u in ["alice", "bob", "carole", "claire", "julien"] {
        assert_eq!(a.compile(u).unwrap(), a.compile(u).unwrap());
    }
}

/// Rules plus a directory that declares every name these tests cite.
fn parse(files: &[(&str, &str)]) -> Result<Acl, acl::AclErrors> {
    const USERS: &str =
        "version: 2\nusers:\n  bob:\n    sub: b\n  carl:\n    admin: true\n    sub: c\n";
    Acl::from_files(std::iter::once((".org/users.yaml", USERS)).chain(files.iter().copied()))
}

#[test]
fn rejects_invalid_rules() {
    // Unknown key: an older version must never silently ignore a restriction.
    assert!(parse(&[(".permissions", "version: 2\ndeny:\n  bob: read\n")]).is_err());
    // Non-existent group.
    assert!(parse(&[(".permissions", "version: 1\ngrants:\n  \"@ghost\": read\n")]).is_err());
    // files: requires version 2.
    assert!(parse(&[(
        "a/.permissions",
        "version: 1\nfiles:\n  x.md:\n    grants: {}\n"
    )])
    .is_err());
    // Glob forbidden in files.
    assert!(parse(&[(
        "a/.permissions",
        "version: 2\nfiles:\n  \"*.md\":\n    inherit: false\n"
    )])
    .is_err());
    // Unknown role.
    assert!(parse(&[(".permissions", "version: 1\ngrants:\n  bob: owner\n")]).is_err());
    // Empty YAML.
    assert!(parse(&[(".permissions", "# nothing\n")]).is_err());
    // The directory itself is required.
    assert!(Acl::from_files([(".permissions", "version: 2\ngrants:\n  bob: read\n")]).is_err());
    assert!(parse(&[(".permissions", "version: 2\ngrants:\n  bob: read\n")]).is_ok());
}

#[test]
fn unsafe_path_fails_closed() {
    let a = parse(&[
        (".permissions", "version: 1\ngrants:\n  bob: read\n"),
        (
            "a b/.permissions",
            "version: 1\ninherit: false\ngrants:\n  carl: read\n",
        ),
    ])
    .unwrap();
    assert!(a.compile("bob").is_err());
}

#[test]
fn shared_web_parity_fixture() {
    let a = load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acl-parity"));
    assert_eq!(a.file_role("alice", "visible/readme.md"), Some(Role::Write));
    assert_eq!(a.file_role("alice", "visible/secret.md"), Some(Role::Admin));
    assert_eq!(a.file_role("bob", "visible/readme.md"), None);
    // `admin` carries only the legacy `admin: true` directory flag: no repository admin, no
    // right beyond the rules.
    assert!(!a.is_admin("admin"));
    assert_eq!(a.file_role("admin", "visible/secret.md"), None);
    assert_eq!(a.file_role("mallory", "hidden.md"), Some(Role::Read));
    assert_eq!(a.file_role("mallory", "visible/readme.md"), None);
    assert_eq!(a.dir_role("mallory", "visible"), None);
    assert_eq!(
        a.resolve_person(Claimed {
            issuer: Some("https://auth.example"),
            subject: "unknown_sub",
            email: Some("ghost@example"),
            derived: "ghost",
            machine: false,
        }),
        Err(DirectoryError::Unlisted)
    );
}
