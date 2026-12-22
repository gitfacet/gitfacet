//! Differential properties against the production ACL and core crates.
#![allow(clippy::type_complexity)]
use acl::push_policy::{
    check_branch_push, check_push, Change, Code, Entry, PushCommit, PushContext,
};
use acl::{Acl, IdentityKind, NativePeriodRule, Role, Scope, UserEntry};
use gitacl_core::types::TenantContext;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn service_identity_never_becomes_admin(grant in prop::sample::select(vec!["read", "write", "admin"]), legacy_admin in any::<bool>()) {
        let permissions = format!("version: 2\ngrants:\n  agent-ci: {grant}\n");
        let directory = if legacy_admin { "version: 3\nidentities:\n  agent-ci:\n    type: service\n    sub: mch_ci\n    admin: true\n" } else { "version: 3\nidentities:\n  agent-ci:\n    type: service\n    sub: mch_ci\n" };
        let parsed = Acl::from_files([(".org/identities.yaml", directory), (".permissions", permissions.as_str())]);
        if grant == "admin" { prop_assert!(parsed.is_err()); return Ok(()); }
        let acl = parsed.unwrap();
        prop_assert!(!acl.is_admin("agent-ci"));
        prop_assert!(!acl.scope_admins(&acl.perms[""] .folder).contains("agent-ci"));
        prop_assert!(acl.dir_role("agent-ci", "").is_none_or(|r| r <= Role::Write));
        prop_assert!(acl.file_role("agent-ci", "readme").is_none_or(|r| r <= Role::Write));
    }

    #[test]
    fn inherit_false_is_non_interfering(parent_role in prop::sample::select(vec!["read", "write", "admin"]), child_role in prop::sample::select(vec!["read", "write", "admin"])) {
        let dir = "version: 2\nusers:\n  alice:\n    sub: alice\n";
        let parent_a = format!("version: 2\ngrants:\n  alice: {parent_role}\n");
        let parent_b = "version: 2\ngrants:\n  alice: read\n";
        let child = format!("version: 2\ninherit: false\ngrants:\n  alice: {child_role}\n");
        let a = Acl::from_files([(".org/users.yaml",dir),(".permissions",parent_a.as_str()),("private/.permissions",child.as_str())]).unwrap();
        let b = Acl::from_files([(".org/users.yaml",dir),(".permissions",parent_b),("private/.permissions",child.as_str())]).unwrap();
        prop_assert_eq!(a.dir_role("alice", "private"), b.dir_role("alice", "private"));
        prop_assert_eq!(a.file_role("alice", "private/data"), b.file_role("alice", "private/data"));
    }

    #[test]
    fn josh_native_and_acl_resolution_are_equivalent(path in safe_path(), role in prop::sample::select(vec!["read", "write", "admin"]), with_file_override in any::<bool>()) {
        let file_block = if with_file_override { format!("\nfiles:\n  {}:\n    inherit: false\n    grants:\n      alice: {}\n", path.rsplit('/').next().unwrap(), role) } else { String::new() };
        let text = format!("version: 2\ngrants:\n  alice: {role}{file_block}\n");
        let acl = Acl::from_files([(".org/users.yaml", "version: 2\nusers:\n  alice:\n    sub: alice\n"), (".permissions", text.as_str())]).unwrap();
        let expected = acl.file_role("alice", &path).is_some();
        let native = acl.compile_native("alice").unwrap();
        let actual = native.as_ref().is_some_and(|r| r.matches_path(&path));
        prop_assert_eq!(actual, expected);
        if expected { prop_assert!(native.is_some()); }
    }

    #[test]
    fn historical_view_fails_closed_on_revocation(path in safe_path(), commit_number in 1u8..200) {
        let allow = acl_from_permissions("read");
        let deny = acl_from_permissions("");
        let history = acl::RightsHistory { states: vec![
            acl::RightsState { commit: format!("{commit_number:040x}"), acl: Some(Arc::new(allow)) },
            acl::RightsState { commit: format!("{:040x}", commit_number as u64 + 1), acl: Some(Arc::new(deny)) },
        ], from_root: true, moves: vec![] };
        let view = history.view_native("alice").unwrap();
        prop_assert!(view.as_ref().is_none_or(|v| v.periods.iter().all(|period| !period.matches_path(&path))));

        let invalid = acl::RightsHistory { states: vec![
            acl::RightsState { commit: "a".repeat(40), acl: Some(Arc::new(acl_from_permissions("read"))) },
            acl::RightsState { commit: "b".repeat(40), acl: None },
        ], from_root: true, moves: vec![] };
        prop_assert!(matches!(invalid.view_native("alice"), Err(acl::PeriodError::InvalidHead)));
    }

    #[test]
    fn unauthorized_permissions_commit_cannot_self_elevate(extra_commits in 0u8..4) {
        let base = acl_from_permissions("read");
        let old = Entry { mode: 0o100644, oid: "1".repeat(40), size: 20, text: Some("version: 2\ngrants:\n  alice: read\n".into()) };
        let proposed = Entry { mode: 0o100644, oid: "2".repeat(40), size: 25, text: Some("version: 2\ngrants:\n  alice: write\n".into()) };
        let mut commits = vec![PushCommit { id: "c1abcdef".into(), changes: vec![Change { path: ".permissions".into(), old: Some(old), new: Some(proposed) }] }];
        for i in 0..extra_commits { commits.push(PushCommit { id: format!("c{i:07}"), changes: vec![Change { path: format!("new/{i}"), old: None, new: Some(Entry { mode: 0o100644, oid: format!("{i:040x}"), size: 1, text: None }) }] }); }
        let ctx = PushContext { user: "alice", base: &base, base_rights: &BTreeMap::from([(String::from(".permissions"), String::from("version: 2\ngrants:\n  alice: read\n"))]), upstream_paths: &[String::from(".permissions"), String::from("old")], max_file_bytes: 1000 };
        let refusals = check_push(&ctx, &commits);
        prop_assert!(refusals.iter().any(|r| r.code == Code::Unauthorized && r.path == ".permissions"));
        for i in 0..extra_commits {
            let path = format!("new/{i}");
            prop_assert!(refusals.iter().any(|r| r.path == path && r.code == Code::Unauthorized), "missing refusal for {path}");
        }
    }

    #[test]
    fn side_branch_policy_paths_are_always_rejected(touches_org in any::<bool>()) {
        let base = acl_from_permissions("admin");
        let path = if touches_org { ".org/users.yaml" } else { "sub/.permissions" };
        let entry = Entry { mode: 0o100644, oid: "3".repeat(40), size: 10, text: Some("version: 2\nusers:\n  alice:\n    sub: alice\n".into()) };
        let commit = PushCommit { id: "deadbeef".into(), changes: vec![Change { path: path.into(), old: None, new: Some(entry) }] };
        let main_paths = vec![String::from("README")];
        let visible = BTreeSet::from(["README"]);
        let ctx = PushContext { user: "alice", base: &base, base_rights: &BTreeMap::new(), upstream_paths: &main_paths, max_file_bytes: 1000 };
        let refusals = check_branch_push(&ctx, &[commit], "refs/heads/feature", &main_paths, &visible);
        prop_assert!(refusals.iter().any(|r| r.code == Code::Branch || r.code == Code::Unauthorized));
    }

    #[test]
    fn tenant_cache_keys_separate(id_a in tenant_id(), repo_a in repo_path(), id_b in tenant_id(), repo_b in repo_path()) {
        prop_assume!(id_a != id_b || repo_a != repo_b);
        let a = TenantContext { id: id_a, repo: repo_a, branch: "main".into() }.cache_key();
        let b = TenantContext { id: id_b, repo: repo_b, branch: "main".into() }.cache_key();
        prop_assert_ne!(a, b);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]
    #[test]
    fn nested_acl_tree_resolution_equivalence(
    folders in nested_folders(),
    alice_role in prop::sample::select(vec!["read", "write"]),
    inherit in any::<bool>(),
) {
    let acl = nested_acl(&folders, alice_role, inherit);
    let paths: Vec<String> = folders.iter().map(|f| format!("{f}/note.txt")).chain(std::iter::once("root.txt".into())).collect();
    let filter = acl.compile("alice").unwrap();
    let native = acl.compile_native("alice").unwrap();
    for path in &paths {
        let expected = acl.file_role("alice", path).is_some();
        let native_seen = native.as_ref().is_some_and(|rule| rule.matches_path(path));
        prop_assert_eq!(native_seen, expected, "native mismatch at {}", path);
        if let Some(ref filter) = filter {
            // The production compiler must produce a safe filter whenever a role exists.
            prop_assert!(!filter.is_empty());
        } else {
            prop_assert!(!expected);
        }
    }
}

#[test]
fn nested_inherit_false_isolated(
    folders in nested_folders(),
    ancestor_role in prop::sample::select(vec!["read", "write"]),
) {
    let leaf = folders.last().unwrap();
    let a = nested_acl_with_ancestor(&folders, ancestor_role, false);
    let b = nested_acl_with_ancestor(&folders, "write", false);
    prop_assert_eq!(a.dir_role("alice", leaf), b.dir_role("alice", leaf));
    prop_assert_eq!(a.file_role("alice", &format!("{leaf}/note.txt")), b.file_role("alice", &format!("{leaf}/note.txt")));
    }
}

fn acl_from_permissions(role: &str) -> Acl {
    let permissions = if role.is_empty() {
        String::from("version: 2\ngrants: {}\n")
    } else {
        format!("version: 2\ngrants:\n  alice: {role}\n")
    };
    Acl::from_files([
        (
            ".org/users.yaml",
            "version: 2\nusers:\n  alice:\n    sub: alice\n",
        ),
        (".permissions", permissions.as_str()),
    ])
    .unwrap()
}

fn nested_folders() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec("[a-z]{1,4}", 2..=4).prop_map(|mut v| {
        v.dedup();
        if v.len() < 2 {
            v.push("nested".into());
            v.push("leaf".into());
        }
        v
    })
}
fn nested_acl(folders: &[String], role: &str, inherit: bool) -> Acl {
    nested_acl_with_ancestor(folders, role, inherit)
}
fn nested_acl_with_ancestor(folders: &[String], role: &str, inherit: bool) -> Acl {
    let identities = "version: 3\nidentities:\n  alice:\n    sub: alice\n  bob:\n    sub: bob\n  agent-ci:\n    type: service\n    sub: mch_ci\n";
    let group = "version: 1\nmembers: [alice, agent-ci]\n";
    let mut files: Vec<(String, String)> = vec![
        (".org/identities.yaml".into(), identities.into()),
        (".org/groups/eng.yaml".into(), group.into()),
    ];
    files.push((
        ".permissions".into(),
        "version: 2\ngrants:\n  \"@all\": read\n  \"@eng\": write\n".to_string(),
    ));
    for (i, folder) in folders.iter().enumerate() {
        let inh = if i + 1 == folders.len() {
            inherit
        } else {
            true
        };
        let folder_role = if i + 1 == folders.len() { "read" } else { role };
        files.push((format!("{folder}/.permissions"), format!("version: 2\ninherit: {inh}\ngrants:\n  alice: {folder_role}\n  bob: read\nfiles:\n  note.txt:\n    inherit: true\n    grants:\n      alice: read\n")));
    }
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    Acl::from_files(refs).unwrap()
}

fn safe_path() -> impl Strategy<Value = String> {
    ("[a-z]{1,6}", prop::option::of("[a-z]{1,6}"))
        .prop_map(|(a, b)| b.map_or(a.clone(), |x| format!("{a}/{x}")))
}
fn tenant_id() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9-]{0,8}".prop_map(String::from)
}
fn repo_path() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9_-]{0,8}".prop_map(String::from)
}

#[allow(dead_code)]
fn _real_types_are_linked() {
    let _ = IdentityKind::Service;
    let _ = Scope {
        inherit: true,
        push_mode: None,
        history_on_grant: None,
        grants: BTreeMap::<String, Role>::new(),
        secrets_ci: BTreeSet::new(),
    };
    let _ = NativePeriodRule {
        start_main: None,
        include_dirs: vec![],
        include_files: vec![],
        exclude_paths: vec![],
        history_no_splice: false,
    };
    let _ = UserEntry::default();
}
