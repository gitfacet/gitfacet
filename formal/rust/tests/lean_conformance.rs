//! Conformance with the executable Lean policy. No fixture-specific policy exceptions.
use acl::push_policy::{
    check_branch_push, check_push, needs_text, Change, Entry, PushCommit, PushContext,
};
use acl::{
    Acl, Claimed, DirectoryError, Move, PeriodError, Person, RightsHistory, RightsState, Role,
};
use gitacl_core::types::is_person_id;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type Files = BTreeMap<String, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vectors<T> {
    schema_version: u32,
    scenarios: Vec<T>,
}

fn scenarios<T: serde::de::DeserializeOwned>(json: &str, count: usize) -> Vec<T> {
    let vectors: Vectors<T> = serde_json::from_str(json).unwrap();
    assert_eq!(vectors.schema_version, 1, "unsupported vector schema");
    assert_eq!(vectors.scenarios.len(), count);
    vectors.scenarios
}

fn parse(id: &str, files: &Files) -> Acl {
    Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())))
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[derive(Deserialize)]
struct Policy {
    id: String,
    files: Files,
    repo_admins: BTreeSet<String>,
    directory_checks: Vec<Claim>,
    role_checks: Vec<RoleCheck>,
    visibility_checks: Vec<VisibilityCheck>,
}

#[derive(Deserialize)]
struct Claim {
    id: String,
    issuer: String,
    subject: String,
    email: Option<String>,
    derived: String,
    machine: bool,
    expected: Resolution,
}

#[derive(Deserialize)]
#[serde(tag = "status", content = "name", rename_all = "snake_case")]
enum Resolution {
    Bound(String),
    Pending(String),
    NameTaken(String),
    Unlisted,
}

#[derive(Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Dir,
    File,
}

#[derive(Deserialize)]
struct RoleCheck {
    id: String,
    user: String,
    path: String,
    kind: Kind,
    expected_role: String,
}

#[derive(Deserialize)]
struct VisibilityCheck {
    id: String,
    user: String,
    path: String,
    kind: Kind,
    entries: Vec<(String, Kind)>,
    expected_visibility: String,
}

fn role(acl: &Acl, user: &str, path: &str, kind: Kind) -> Option<Role> {
    match kind {
        Kind::Dir => acl.dir_role(user, path),
        Kind::File => acl.file_role(user, path),
    }
}

#[test]
fn acl_conformance() {
    let mut checks = 0;
    for s in scenarios::<Policy>(include_str!("../../vectors/acl_conformance.json"), 5) {
        let acl = parse(&s.id, &s.files);
        assert_eq!(acl.admins, s.repo_admins, "{}", s.id);
        assert!(acl.admins.iter().all(|n| is_person_id(n)), "{}", s.id);
        checks += s.directory_checks.len() + s.role_checks.len() + s.visibility_checks.len();
        for c in s.directory_checks {
            let actual = acl.resolve_person(Claimed {
                issuer: Some(&c.issuer),
                subject: &c.subject,
                email: c.email.as_deref(),
                derived: &c.derived,
                machine: c.machine,
            });
            let expected = match c.expected {
                Resolution::Bound(n) => Ok(Person::Bound(n)),
                Resolution::Pending(n) => Ok(Person::Pending(n)),
                Resolution::NameTaken(n) => Err(DirectoryError::NameTaken(n)),
                Resolution::Unlisted => Err(DirectoryError::Unlisted),
            };
            assert_eq!(actual, expected, "{}", c.id);
        }
        for c in s.role_checks {
            let actual = match role(&acl, &c.user, &c.path, c.kind) {
                Some(Role::Admin) => "admin",
                Some(Role::Write) => "write",
                Some(Role::Read) => "read",
                None => "none",
            };
            assert_eq!(actual, c.expected_role, "{}", c.id);
            if c.kind == Kind::File {
                let native = acl.compile_native(&c.user).unwrap();
                assert_eq!(
                    native.is_some_and(|r| r.matches_path(&c.path)),
                    c.expected_role != "none",
                    "{}",
                    c.id
                );
            }
        }
        for c in s.visibility_checks {
            // The resolver takes an empty login for a caller absent from the directory.
            let user = if acl.users.contains_key(&c.user) {
                &c.user
            } else {
                ""
            };
            let visible = |p: &str, k| role(&acl, user, p, k).is_some();
            let prefix = format!("{}/", c.path);
            let actual = if visible(&c.path, c.kind) {
                "full"
            } else if c.kind == Kind::Dir
                && c.entries
                    .iter()
                    .any(|(p, k)| p.starts_with(&prefix) && visible(p, *k))
            {
                "traverse"
            } else {
                "hidden"
            };
            assert_eq!(actual, c.expected_visibility, "{}", c.id);
        }
    }
    assert_eq!(checks, 45);
}

#[derive(Deserialize)]
struct Period {
    id: String,
    user: String,
    path: String,
    states: Vec<State>,
    moves: Vec<Rename>,
    expected_period_start: Option<usize>,
    expected_visible_at: Vec<Probe>,
}

#[derive(Deserialize)]
struct State {
    commit: String,
    files: Option<Files>,
}
#[derive(Deserialize)]
struct Rename {
    state: usize,
    rank: usize,
    src: String,
    dst: String,
}
#[derive(Deserialize)]
struct Probe {
    state: usize,
    rank: usize,
    visible: bool,
}

#[test]
fn periods_conformance() {
    for s in scenarios::<Period>(include_str!("../../vectors/periods_conformance.json"), 12) {
        let mut history = RightsHistory {
            from_root: true,
            states: s
                .states
                .iter()
                .map(|state| RightsState {
                    commit: state.commit.clone(),
                    acl: state.files.as_ref().map(|f| Arc::new(parse(&s.id, f))),
                })
                .collect(),
            moves: vec![],
        };
        let mut positions = BTreeMap::new();
        for (i, state) in s.states.iter().enumerate() {
            assert!(positions.insert(state.commit.clone(), (i, 0)).is_none());
        }
        let position = |commit: Option<&String>| commit.map_or((0, 0), |c| positions[c]);
        // Lean's periodStart is the ACL floor, before any retained-move masks.
        let view = history.view_native(&s.user);
        let invalid = s.states.last().unwrap().files.is_none();
        let start = if invalid {
            assert_eq!(view, Err(PeriodError::InvalidHead), "{}", s.id);
            None
        } else {
            view.unwrap().and_then(|v| {
                v.periods
                    .iter()
                    .find(|r| r.matches_path(&s.path))
                    .map(|r| position(r.start_main.as_ref()).0)
            })
        };
        assert_eq!(start, s.expected_period_start, "{}", s.id);
        for m in s.moves {
            let state = &s.states[m.state];
            // Rank zero is the state commit. Renames sharing a later rank share a commit.
            let commit = if m.rank == 0 {
                state.commit.clone()
            } else {
                let oid = format!("f{:019x}{:020x}", m.state, m.rank);
                positions.insert(oid.clone(), (m.state, m.rank));
                oid
            };
            history.moves.push(Move {
                commit,
                state: m.state,
                from: m.src,
                to: m.dst,
            });
        }
        let view = match history.view_native(&s.user) {
            Err(PeriodError::InvalidHead) if invalid => None,
            result => result.unwrap(),
        };
        assert!(!s.expected_visible_at.is_empty());
        for p in s.expected_visible_at {
            assert!(p.state < s.states.len());
            let key = (p.state, p.rank);
            let active = view.as_ref().and_then(|v| {
                v.periods
                    .iter()
                    .rev()
                    .find(|r| r.start_main.as_ref().is_none_or(|c| positions[c] <= key))
            });
            assert_eq!(
                active.is_some_and(|r| r.matches_path(&s.path)),
                p.visible,
                "{} at {key:?}",
                s.id
            );
        }
    }
}

#[derive(Deserialize)]
struct Projection {
    id: String,
    user: String,
    files: Files,
    upstream_tree: Files,
    upstream_tree_alt: Files,
    client_tree: Files,
    expected_filtered: Files,
    expected_replayed: Files,
}

#[test]
fn projection_conformance() {
    for s in scenarios::<Projection>(
        include_str!("../../vectors/projection_conformance.json"),
        10,
    ) {
        let acl = parse(&s.id, &s.files);
        let native = acl.compile_native(&s.user).unwrap();
        let role = |path: &str| acl.file_role(&s.user, path);
        for tree in [&s.upstream_tree, &s.upstream_tree_alt] {
            let mut direct = tree.clone();
            direct.retain(|p, _| role(p).is_some());
            assert_eq!(direct, s.expected_filtered, "{} by role", s.id);
            let mut compiled = tree.clone();
            compiled.retain(|p, _| native.as_ref().is_some_and(|r| r.matches_path(p)));
            assert_eq!(compiled, s.expected_filtered, "{} by native rule", s.id);
        }
        let writable = |p: &str| role(p).is_some_and(|r| r >= Role::Write);
        let mut replayed = s.upstream_tree;
        replayed.retain(|p, _| !writable(p));
        replayed.extend(s.client_tree.into_iter().filter(|(p, _)| writable(p)));
        assert_eq!(replayed, s.expected_replayed, "{}", s.id);
    }
}

#[derive(Deserialize)]
struct Push {
    id: String,
    user: String,
    branch: String,
    base_files: Files,
    commits: Vec<Commit>,
    expected_accepted: bool,
}
#[derive(Deserialize)]
struct Commit {
    ops: Vec<Op>,
}
#[derive(Deserialize)]
struct Op {
    path: String,
    kind: String,
    content: Option<String>,
}

#[test]
fn push_conformance() {
    for s in scenarios::<Push>(include_str!("../../vectors/push_conformance.json"), 13) {
        let base = parse(&s.id, &s.base_files);
        // base_files supplies policy text. A first modify/delete also witnesses a
        // pre-existing upstream blob, even when its old bytes are immaterial.
        let mut files = s.base_files.clone();
        let mut seen = BTreeSet::new();
        for op in s.commits.iter().flat_map(|c| &c.ops) {
            if seen.insert(&op.path) && op.kind != "create" {
                files
                    .entry(op.path.clone())
                    .or_insert_with(|| format!("original {}", op.path));
            }
        }
        let upstream_paths: Vec<_> = files.keys().cloned().collect();
        let ctx = PushContext {
            user: &s.user,
            base: &base,
            base_rights: &s.base_files,
            upstream_paths: &upstream_paths,
            max_file_bytes: 1_048_576,
        };
        // Intern content so equal blobs have equal OIDs across commits.
        let mut oids = BTreeMap::new();
        let mut entry = |path: &str, text: &str| {
            let next = oids.len() + 1;
            Entry {
                mode: 0o100644,
                oid: format!("{:040x}", oids.entry(text.to_owned()).or_insert(next)),
                size: text.len() as u64,
                text: needs_text(path).then(|| text.to_owned()),
            }
        };
        let mut commits = vec![];
        for (i, c) in s.commits.iter().enumerate() {
            let mut changes = vec![];
            for op in &c.ops {
                let old = files.remove(&op.path).map(|t| entry(&op.path, &t));
                assert_eq!(old.is_some(), op.kind != "create", "{}", s.id);
                let new = match op.kind.as_str() {
                    "create" | "modify" => {
                        let text = op.content.as_ref().unwrap();
                        files.insert(op.path.clone(), text.clone());
                        Some(entry(&op.path, text))
                    }
                    "delete" => None,
                    _ => panic!("{}: unknown op {}", s.id, op.kind),
                };
                changes.push(Change {
                    path: op.path.clone(),
                    old,
                    new,
                });
            }
            commits.push(PushCommit {
                id: format!("{:040x}", i + 1),
                changes,
            });
        }
        let refusals = match s.branch.as_str() {
            "default" => check_push(&ctx, &commits),
            "side" => {
                let visible = upstream_paths
                    .iter()
                    .map(String::as_str)
                    .filter(|p| base.file_role(&s.user, p).is_some())
                    .collect();
                check_branch_push(
                    &ctx,
                    &commits,
                    "refs/heads/feature",
                    &upstream_paths,
                    &visible,
                )
            }
            _ => panic!("{}: unknown branch", s.id),
        };
        assert_eq!(
            refusals.is_empty(),
            s.expected_accepted,
            "{}: {refusals:?}",
            s.id
        );
    }
}
