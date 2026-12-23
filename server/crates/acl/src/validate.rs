//! Pure validation of a repository tree supplied by a caller.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::parse::{group_name, is_directory_path, permissions_dir, MAX_RIGHTS_FILE_BYTES};
use crate::push_policy::{
    fold, is_permissions_variant, prefixes, rights_kind, validate_directory, validate_group,
    validate_permissions, NO_ADMIN, NO_LOCAL_ADMIN, NO_SPECIAL_FILES, UNUSABLE_TARGET,
};
use crate::resolve::{base_name, parent_dir};
use crate::symlink::{is_policy_path, resolve_read_target, Audience, LinkTree, Node};
use crate::workflow::{is_workflow_variant, parse_workflow, workflow_dir_or_root};
use crate::{parse_permissions, Acl, SymlinkPolicy};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeFile {
    pub path: String,
    /// Bytes of the file, or of the target of a symbolic link.
    pub size: u64,
    /// Text of a policy file, or target of a symbolic link; `None` when it is not UTF-8.
    pub text: Option<String>,
    pub is_symlink: bool,
    pub is_submodule: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidateOptions {
    pub strict: bool,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self { strict: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationIssue {
    pub path: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub files_checked: usize,
    pub identities: usize,
    pub groups: usize,
    pub permissions_files: usize,
    pub repository_admins: Vec<String>,
    pub issues: Vec<ValidationIssue>,
}

fn issue(issues: &mut Vec<ValidationIssue>, path: impl Into<String>, message: impl Into<String>) {
    issues.push(ValidationIssue {
        path: path.into(),
        code: "format".into(),
        message: message.into(),
    });
}

fn safe_path(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn recognized(path: &str, strict: bool) -> bool {
    if strict {
        rights_kind(path).is_some()
    } else {
        permissions_dir(path).is_some() || is_directory_path(path) || group_name(path).is_some()
    }
}

/// Symbolic link policy of the root `.permissions` (ADR-029); an unreadable file allows none.
fn symlink_policy(files: &[TreeFile]) -> SymlinkPolicy {
    files
        .iter()
        .find(|f| f.path == ".permissions" && !f.is_symlink && !f.is_submodule)
        .and_then(|f| f.text.as_deref())
        .and_then(|text| parse_permissions(".permissions", text).ok()?.symlinks)
        .unwrap_or_default()
}

/// Checks every symbolic link of a repository that allows them. Without valid rules (`acl`
/// absent), readers cannot be compared: only the targets are.
fn check_links(files: &[TreeFile], acl: Option<&Acl>, issues: &mut Vec<ValidationIssue>) {
    let special = files
        .iter()
        .filter(|f| f.is_symlink || f.is_submodule)
        .map(|f| {
            let node = if f.is_submodule {
                Node::Other
            } else {
                Node::Link(f.text.as_ref().map(|t| t.as_bytes().to_vec()))
            };
            (f.path.clone(), node)
        })
        .collect();
    let mut tree = LinkTree::new(files.iter().map(|f| f.path.as_str()).collect(), special);
    let mut audience = acl.map(Audience::new);
    for f in files
        .iter()
        .filter(|f| f.is_symlink && !is_policy_path(&f.path))
    {
        // As for a push: the reason when the target itself is wrong, one answer for the rest.
        if let Err(why) = resolve_read_target(&f.path, f.size, f.text.as_deref()) {
            issue(issues, safe_path(&f.path), why.explanation());
            continue;
        }
        let usable = tree
            .chain(&f.path)
            .is_ok_and(|chain| audience.as_mut().is_none_or(|a| a.covers(&chain)));
        if !usable {
            issue(issues, safe_path(&f.path), UNUSABLE_TARGET);
        }
    }
}

pub fn validate_tree(files: &[TreeFile], opts: &ValidateOptions) -> ValidationReport {
    let strict = opts.strict;
    let mut issues = Vec::new();
    let policy: Vec<&TreeFile> = files
        .iter()
        .filter(|f| recognized(&f.path, strict))
        .collect();
    let permissions_files = files
        .iter()
        .filter(|f| permissions_dir(&f.path).is_some())
        .count();

    let links_allowed = symlink_policy(files) == SymlinkPolicy::IntraFacet;

    if strict {
        let mut folded: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for f in files {
            if f.path.chars().any(char::is_control) {
                issue(&mut issues, safe_path(&f.path), "control character in path");
            }
            if (f.is_symlink && (!links_allowed || is_policy_path(&f.path)))
                || f.is_submodule
                || base_name(&f.path) == ".gitmodules"
            {
                issue(&mut issues, safe_path(&f.path), NO_SPECIAL_FILES);
            }
            let name = base_name(&f.path);
            if is_permissions_variant(name) {
                issue(
                    &mut issues,
                    safe_path(&f.path),
                    "reserved name, only lowercase .permissions is accepted",
                );
            }
            if is_workflow_variant(&f.path) {
                issue(
                    &mut issues,
                    safe_path(&f.path),
                    "reserved name, only lowercase .gitfacet/ci.yaml is accepted",
                );
            }
            folded
                .entry(fold(&f.path))
                .or_default()
                .insert(f.path.clone());
            for prefix in prefixes(&f.path) {
                folded
                    .entry(fold(prefix))
                    .or_default()
                    .insert(prefix.to_string());
            }
            if f.path.starts_with(".org/") && rights_kind(&f.path).is_none() {
                issue(&mut issues, safe_path(&f.path), "file not allowed in .org/");
            }
            if name == ".permissions" && crate::check_filter_path(parent_dir(&f.path)).is_err() {
                issue(&mut issues, safe_path(&f.path), "unsupported folder name");
            }
        }
        for names in folded.values().filter(|s| s.len() > 1) {
            for path in names {
                issue(
                    &mut issues,
                    safe_path(path),
                    "ambiguous name: two paths differ only by case or Unicode normalization",
                );
            }
        }
    }

    let mut groups = BTreeSet::new();
    for f in &policy {
        if let Some(name) = group_name(&f.path) {
            if name != crate::ALL_GROUP {
                groups.insert(name.to_string());
            }
        }
    }
    let mut readable = Vec::new();
    let mut strict_failed = BTreeSet::new();
    let mut skipped_directory = false;
    for f in &policy {
        if f.is_symlink || f.is_submodule {
            if !strict {
                issue(
                    &mut issues,
                    safe_path(&f.path),
                    "symlinks and submodules are not allowed",
                );
            }
            if is_directory_path(&f.path) {
                skipped_directory = true;
            }
            continue;
        }
        if f.size > MAX_RIGHTS_FILE_BYTES {
            issue(
                &mut issues,
                &f.path,
                format!(
                    "permission file is {} bytes, limit {} bytes",
                    f.size, MAX_RIGHTS_FILE_BYTES
                ),
            );
            if is_directory_path(&f.path) {
                skipped_directory = true;
            }
            continue;
        }
        let Some(text) = &f.text else {
            issue(
                &mut issues,
                &f.path,
                "unreadable permission file: UTF-8 encoding expected",
            );
            if is_directory_path(&f.path) {
                skipped_directory = true;
            }
            continue;
        };
        readable.push((f.path.as_str(), text.as_str()));
        if strict {
            match crate::push_policy::yaml_map(text) {
                Err(e) => {
                    strict_failed.insert(f.path.clone());
                    issue(&mut issues, &f.path, e);
                }
                Ok(map) => match rights_kind(&f.path) {
                    Some(crate::push_policy::RightsKind::Permissions) => {
                        if let Err(e) =
                            validate_permissions(&map, &groups, f.path == ".permissions")
                        {
                            strict_failed.insert(f.path.clone());
                            issue(&mut issues, &f.path, e);
                        }
                    }
                    Some(crate::push_policy::RightsKind::Group(name)) => {
                        if let Err(e) = validate_group(&name, &map) {
                            strict_failed.insert(f.path.clone());
                            issue(&mut issues, &f.path, e);
                        }
                    }
                    Some(crate::push_policy::RightsKind::Workflow) => {}
                    Some(crate::push_policy::RightsKind::Directory) => {
                        if let Err(e) = validate_directory(&f.path, &map) {
                            strict_failed.insert(f.path.clone());
                            issue(&mut issues, &f.path, e);
                        }
                    }
                    None => {}
                },
            }
        }
    }

    let mut parsed_acl = None;
    if !skipped_directory {
        match Acl::from_files(readable.iter().copied()) {
            Ok(acl) => {
                if strict {
                    for f in &policy {
                        if !matches!(
                            rights_kind(&f.path),
                            Some(crate::push_policy::RightsKind::Workflow)
                        ) || strict_failed.contains(&f.path)
                        {
                            continue;
                        }
                        let Some(text) = &f.text else { continue };
                        let Some(dir) = workflow_dir_or_root(&f.path) else {
                            continue;
                        };
                        if let Err(error) = parse_workflow(&f.path, text, dir, &acl) {
                            strict_failed.insert(f.path.clone());
                            issue(&mut issues, &f.path, error.to_string());
                        }
                    }
                }
                if strict && acl.admins.is_empty() {
                    issue(&mut issues, ".permissions", NO_ADMIN);
                }
                if strict {
                    for (dir, perm) in &acl.perms {
                        if !dir.is_empty()
                            && !perm.folder.inherit
                            && acl.scope_admins(&perm.folder).is_empty()
                        {
                            issue(&mut issues, format!("{dir}/.permissions"), NO_LOCAL_ADMIN);
                        }
                    }
                }
                let mut identities: Vec<String> = acl.users.keys().cloned().collect();
                let has_all = acl.perms.values().any(|perm| {
                    std::iter::once(&perm.folder)
                        .chain(perm.files.values())
                        .any(|scope| scope.grants.contains_key("@all"))
                });
                if !strict || has_all {
                    identities.push("__git_acl_all__".into());
                }
                for user in &identities {
                    if let Err(e) = acl.compile(user) {
                        issue(&mut issues, ".permissions", e.to_string());
                    }
                }
                parsed_acl = Some(acl);
            }
            Err(errors) => {
                for msg in errors.0 {
                    let cross_file = msg.contains("missing from")
                        || msg.contains("replaced by")
                        || msg.contains("service account")
                        || msg.contains("same sub")
                        || msg.contains("same email")
                        || msg.contains("owner ");
                    if !cross_file
                        && strict_failed.iter().any(|path| {
                            msg.starts_with(&format!("{path}:"))
                                || permissions_dir(path).is_some_and(|dir| {
                                    msg.starts_with(&format!("/{dir} "))
                                        || msg.starts_with(&format!("/{dir}:"))
                                })
                        })
                    {
                        continue;
                    }
                    let (path, text) =
                        if let Some((dir, why)) = crate::push_policy::split_folder_error(&msg) {
                            let path = if dir.is_empty() {
                                ".permissions".to_string()
                            } else {
                                format!("{dir}/.permissions")
                            };
                            (path, why.to_string())
                        } else {
                            let path = msg
                                .split_once(": ")
                                .map(|(p, _)| p.to_string())
                                .filter(|p| p.starts_with('.') || p.ends_with(".permissions"))
                                .unwrap_or_else(|| directory_path_for_report(&policy));
                            let text = msg
                                .split_once(": ")
                                .map(|(_, why)| why.to_string())
                                .unwrap_or(msg);
                            (path, text)
                        };
                    issue(&mut issues, path, text);
                }
            }
        }
    }

    if strict && links_allowed {
        check_links(files, parsed_acl.as_ref(), &mut issues);
    }

    issues.sort_by(|a, b| (&a.path, &a.code, &a.message).cmp(&(&b.path, &b.code, &b.message)));
    issues.dedup();
    let (identities, repository_admins) = parsed_acl
        .as_ref()
        .map(|a| (a.users.len(), a.admins.iter().cloned().collect()))
        .unwrap_or((0, Vec::new()));
    ValidationReport {
        valid: issues.is_empty(),
        files_checked: policy.len(),
        identities,
        groups: groups.len(),
        permissions_files,
        repository_admins,
        issues,
    }
}

fn directory_path_for_report(files: &[&TreeFile]) -> String {
    files
        .iter()
        .find(|f| is_directory_path(&f.path))
        .map(|f| f.path.clone())
        .unwrap_or_else(|| ".permissions".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symlink::{TargetError, MAX_TARGET_BYTES};

    fn file(path: &str, text: &str) -> TreeFile {
        TreeFile {
            path: path.into(),
            size: text.len() as u64,
            text: Some(text.into()),
            is_symlink: false,
            is_submodule: false,
        }
    }

    #[test]
    fn strict_validation_reports_path_and_format_issues() {
        let report = validate_tree(
            &[
                file(
                    ".org/users.yaml",
                    "version: 2\nusers:\n  alice:\n    sub: alice\n",
                ),
                file(".permissions", "version: 1\ngrants:\n  alice: admin\n"),
                file(".Permissions", "x"),
            ],
            &ValidateOptions::default(),
        );
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".permissions" && i.message.contains("version must be 2")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".Permissions" && i.message.contains("reserved name")));
    }

    #[test]
    fn strict_validation_checks_workflow_schema_against_declared_acl() {
        let base = [
            file(".org/identities.yaml", "version: 3\nidentities:\n  alice:\n    sub: alice\n  agent-deploy:\n    type: service\n    sub: deploy\n"),
            file(".permissions", "version: 2\ngrants:\n  alice: admin\n"),
            file("app/.permissions", "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-deploy: read\n"),
        ];
        let invalid = file(
            "app/.gitfacet/ci.yaml",
            "version: 1\njobs:\n  deploy:\n    on: push:main\n    as: alice\n    run: [echo]\n",
        );
        let mut files = base.to_vec();
        files.push(invalid);
        let report = validate_tree(&files, &ValidateOptions::default());
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.path == "app/.gitfacet/ci.yaml"
                && issue.message.contains("service identity")));
    }

    #[test]
    fn read_compat_matches_head_compatibility_rules() {
        let users = file(
            ".org/users.yaml",
            "version: 2\nusers:\n  alice:\n    sub: alice\n",
        );
        // Legacy version: 1 without files: is accepted.
        let v1_report = validate_tree(
            &[
                users.clone(),
                file(".permissions", "version: 1\ngrants:\n  alice: admin\n"),
            ],
            &ValidateOptions { strict: false },
        );
        assert!(v1_report.valid, "{v1_report:?}");
        assert_eq!(v1_report.identities, 1);

        // Legacy version: 2 with files: is accepted.
        let v2_files_report = validate_tree(
            &[
                users.clone(),
                file(
                    ".permissions",
                    "version: 2\nfiles:\n  secret.txt:\n    grants:\n      alice: read\ngrants:\n  alice: admin\n",
                ),
            ],
            &ValidateOptions { strict: false },
        );
        assert!(v2_files_report.valid, "{v2_files_report:?}");

        // Invalid combination: version: 1 with files: is rejected even in read-compat mode.
        let invalid_v1_files = validate_tree(
            &[
                users,
                file(
                    ".permissions",
                    "version: 1\nfiles: {}\ngrants:\n  alice: admin\n",
                ),
            ],
            &ValidateOptions { strict: false },
        );
        assert!(!invalid_v1_files.valid, "{invalid_v1_files:?}");
        assert!(invalid_v1_files
            .issues
            .iter()
            .any(|i| i.path == ".permissions" && i.message.contains("requires version: 2")));
    }

    #[test]
    fn read_compat_rejects_symlinked_directory_without_missing_noise() {
        let report = validate_tree(
            &[
                TreeFile {
                    path: ".org/users.yaml".into(),
                    size: 0,
                    text: None,
                    is_symlink: true,
                    is_submodule: false,
                },
                file(".permissions", "version: 2\ngrants:\n  alice: admin\n"),
            ],
            &ValidateOptions { strict: false },
        );
        assert!(!report.valid);
        assert_eq!(report.issues.len(), 1, "{report:?}");
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".org/users.yaml" && i.message.contains("symlinks")));
    }

    #[test]
    fn oversized_policy_is_rejected_before_yaml_parsing() {
        let text = "x".repeat(MAX_RIGHTS_FILE_BYTES as usize + 1);
        let report = validate_tree(
            &[TreeFile {
                path: ".permissions".into(),
                size: text.len() as u64,
                text: Some(text),
                is_symlink: false,
                is_submodule: false,
            }],
            &ValidateOptions::default(),
        );
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("limit 65536 bytes")));
    }

    #[test]
    fn empty_tree_reports_missing_directory() {
        let report = validate_tree(&[], &ValidateOptions::default());
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("missing (required)")));
    }

    #[test]
    fn symlink_policy_reports_only_the_symlink_issue() {
        let report = validate_tree(
            &[TreeFile {
                path: ".permissions".into(),
                size: 0,
                text: None,
                is_symlink: true,
                is_submodule: false,
            }],
            &ValidateOptions::default(),
        );
        assert_eq!(report.issues.len(), 2);
        assert!(report.issues.iter().any(|i| i.message.contains("symlinks")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("missing (required)")));
        assert!(!report.issues.iter().any(|i| i.message.contains("UTF-8")));
    }

    fn link(path: &str, target: &str) -> TreeFile {
        TreeFile {
            is_symlink: true,
            ..file(path, target)
        }
    }

    #[test]
    fn symlink_unreadable_target_reports_its_own_reason() {
        let unreadable = |size| TreeFile {
            size,
            text: None,
            ..link("dev/raw", "")
        };
        let reasons = |size| {
            let files = [
                file(
                    ".permissions",
                    "version: 2\nsymlinks: intra-facet\ngrants:\n  alice: admin\n",
                ),
                unreadable(size),
                link("dev/outer", "raw"),
            ];
            validate_tree(&files, &ValidateOptions::default())
                .issues
                .into_iter()
                .filter(|i| i.path.starts_with("dev/"))
                .map(|i| (i.path, i.message))
                .collect::<Vec<_>>()
        };
        for (size, why) in [
            (4, TargetError::Encoding),
            (MAX_TARGET_BYTES as u64 + 1, TargetError::TooLong),
        ] {
            let found = reasons(size);
            assert!(found.contains(&("dev/raw".into(), why.explanation().into())));
            assert!(found.contains(&("dev/outer".into(), UNUSABLE_TARGET.into())));
            assert_eq!(found.len(), 2);
        }
    }

    #[test]
    fn symlink_validation_follows_the_root_policy() {
        let tree = |root: &str, links: Vec<TreeFile>| {
            let mut files = vec![
                file(
                    ".org/users.yaml",
                    "version: 2\nusers:\n  alice:\n    sub: alice\n",
                ),
                file(
                    ".permissions",
                    &format!("version: 2\n{root}grants:\n  alice: admin\n  '@all': read\n"),
                ),
                file(
                    "secret/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  alice: admin\n",
                ),
                file("secret/f", ""),
                file("docs/f", ""),
            ];
            files.extend(links);
            validate_tree(&files, &ValidateOptions::default())
        };
        let ok = || {
            vec![
                link("docs/a", "f"),
                link("b", "docs/a"),
                link("secret/c", "../b"),
            ]
        };
        for root in ["", "symlinks: forbid\n"] {
            let report = tree(root, ok());
            assert_eq!(report.issues.len(), 3, "{report:?}");
            assert!(report.issues.iter().all(|i| i.message == NO_SPECIAL_FILES));
        }
        let report = tree("symlinks: intra-facet\n", ok());
        assert!(report.valid, "{report:?}");
        for (bad, why) in [
            (link("docs/x", "/etc/passwd"), "absolute"),
            (link("docs/x", "../secret/f"), "readable by everyone"),
            (link("docs/x", "nope"), "readable by everyone"),
            (link("docs/x", "../.permissions"), "permissions"),
            (link("docs/.permissions", "f"), "not allowed"),
            (link("docs/x", "../secret"), "readable by everyone"),
            (link("docs/x", "../docs"), "readable by everyone"),
            (link("docs/x", "sub/"), "trailing"),
        ] {
            let report = tree("symlinks: intra-facet\n", vec![bad]);
            assert!(
                report.issues.iter().any(|i| i.message.contains(why)),
                "{why}: {report:?}"
            );
        }
    }

    #[test]
    fn symlink_validation_accepts_a_folder_with_the_readers_of_its_link() {
        let inside = |path: &str| format!(".agents/skills/openspec{path}");
        let validate = |target: &str, extra: Vec<TreeFile>| {
            let mut files = vec![
                file(
                    ".org/users.yaml",
                    "version: 2\nusers:\n  alice:\n    sub: alice\n",
                ),
                file(
                    ".permissions",
                    "version: 2\nsymlinks: intra-facet\ngrants:\n  alice: admin\n  '@all': read\n",
                ),
                file(&inside("/SKILL.md"), ""),
                file(&inside("/references/a.md"), ""),
                link(".claude/skills/openspec", target),
            ];
            files.extend(extra);
            validate_tree(&files, &ValidateOptions::default())
        };
        let target = "../../.agents/skills/openspec";
        let report = validate(target, vec![]);
        assert!(report.valid, "{report:?}");
        let closed = "version: 2\ninherit: false\ngrants:\n  alice: admin\n";
        for extra in [
            file(&inside("/references/.permissions"), closed),
            file(&inside("/.permissions"), "version: 2\ninherit: true\n"),
            link(&inside("/link"), "SKILL.md"),
        ] {
            let path = extra.path.clone();
            let report = validate(target, vec![extra]);
            assert!(
                report
                    .issues
                    .iter()
                    .any(|i| i.path == ".claude/skills/openspec" && i.message == UNUSABLE_TARGET),
                "{path}: {report:?}"
            );
        }
        // Through a second link, and to the folder of the directory.
        let hop = vec![link("hop", ".agents/skills/openspec")];
        assert_eq!(validate("../../hop", hop).issues.len(), 1);
        assert_eq!(validate("../../.org", vec![]).issues.len(), 1);
    }

    #[test]
    fn strict_validation_catches_path_and_cross_file_errors() {
        let report = validate_tree(
            &[
                file(
                    ".org/users.yaml",
                    "version: 2\nusers:\n  alice:\n    sub: alice\n",
                ),
                file(".permissions", "version: 2\ngrants:\n  ghost: read\n"),
                file(".org/notes.md", "notes"),
                file("dev/.Permissions", "x"),
                file(
                    "dev/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  '@none': admin\n",
                ),
            ],
            &ValidateOptions::default(),
        );
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("missing from")));
        assert!(report.issues.iter().any(|i| i.path == ".org/notes.md"));
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("reserved name")));
    }

    #[test]
    fn read_compat_still_rejects_bad_encoding_and_oversize() {
        let report = validate_tree(
            &[
                file(
                    ".org/users.yaml",
                    "version: 2\nusers:\n  alice:\n    sub: alice\n",
                ),
                TreeFile {
                    path: ".permissions".into(),
                    size: MAX_RIGHTS_FILE_BYTES + 1,
                    text: None,
                    is_symlink: false,
                    is_submodule: false,
                },
            ],
            &ValidateOptions { strict: false },
        );
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|i| i.message.contains("limit 65536")));
    }

    #[test]
    fn root_non_existent_group_reports_on_root_without_duplicates_in_strict_and_compat() {
        let users = file(
            ".org/users.yaml",
            "version: 2\nusers:\n  alice:\n    sub: alice\n",
        );
        let root = file(
            ".permissions",
            "version: 2\ngrants:\n  alice: admin\n  '@ghost': read\n",
        );
        for strict in [true, false] {
            let report = validate_tree(&[users.clone(), root.clone()], &ValidateOptions { strict });
            assert!(!report.valid, "strict={strict}: {report:?}");
            assert_eq!(report.issues.len(), 1, "strict={strict}: {report:?}");
            assert_eq!(report.issues[0].path, ".permissions", "{report:?}");
            assert!(
                !report
                    .issues
                    .iter()
                    .any(|i| i.path == "folder/.permissions"),
                "{report:?}"
            );
            if !strict {
                assert!(
                    report.issues[0]
                        .message
                        .contains("non-existent group \"@ghost\""),
                    "{report:?}"
                );
            }
        }
    }

    #[test]
    fn closed_folder_and_root_require_effective_human_admins() {
        let empty_group_report = validate_tree(
            &[
                file(
                    ".org/identities.yaml",
                    "version: 3\nidentities:\n  alice:\n    sub: alice\n",
                ),
                file(".org/groups/empty.yaml", "version: 1\nmembers: []\n"),
                file(".permissions", "version: 2\ngrants:\n  '@empty': admin\n"),
                file(
                    "secret/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  '@empty': admin\n",
                ),
            ],
            &ValidateOptions::default(),
        );
        assert!(!empty_group_report.valid);
        assert!(empty_group_report
            .issues
            .iter()
            .any(|i| i.path == ".permissions" && i.message == NO_ADMIN));
        assert!(empty_group_report
            .issues
            .iter()
            .any(|i| i.path == "secret/.permissions" && i.message == NO_LOCAL_ADMIN));

        let service_report = validate_tree(
            &[
                file(
                    ".org/identities.yaml",
                    "version: 3\nidentities:\n  alice:\n    sub: alice\n  agent-ci:\n    type: service\n    owner: alice\n    sub: mch_1\n",
                ),
                file(
                    ".org/groups/bots.yaml",
                    "version: 1\nmembers:\n  - agent-ci\n",
                ),
                file(".permissions", "version: 2\ngrants:\n  alice: admin\n"),
                file(
                    "secret/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  '@bots': admin\n",
                ),
                file(
                    "direct/.permissions",
                    "version: 2\ninherit: false\ngrants:\n  agent-ci: admin\n",
                ),
            ],
            &ValidateOptions::default(),
        );
        assert!(!service_report.valid);
        assert!(service_report
            .issues
            .iter()
            .any(|i| i.path == "secret/.permissions" && i.message.contains("cannot have admin")));
        assert!(service_report
            .issues
            .iter()
            .any(|i| i.path == "direct/.permissions" && i.message.contains("cannot have admin")));
    }

    #[test]
    fn validates_group_members_collisions_exotic_paths_control_chars_submodules_and_duplicates() {
        let report = validate_tree(
            &[
                file(
                    ".org/identities.yaml",
                    "version: 3\nidentities:\n  alice:\n    sub: shared\n    email: a@example.com\n  bob:\n    sub: shared\n    email: A@example.com\n",
                ),
                file(
                    ".org/groups/dev.yaml",
                    "version: 1\nmembers:\n  - alice\n  - ghost\n",
                ),
                file(".permissions", "version: 2\ngrants:\n  alice: admin\n"),
                file("dev/Notes.md", "a"),
                file("dev/notes.md", "b"),
                file(
                    "dev/name with space/.permissions",
                    "version: 2\ninherit: true\ngrants: {}\n",
                ),
                file("dev/bad\nname.md", "c"),
                TreeFile {
                    path: "vendor/sub".into(),
                    size: 0,
                    text: None,
                    is_symlink: false,
                    is_submodule: true,
                },
                file(".gitmodules", "[submodule \"vendor/sub\"]\n"),
            ],
            &ValidateOptions::default(),
        );
        assert!(!report.valid);
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".org/groups/dev.yaml"
                && i.message.contains("\"ghost\" missing from")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == "dev/notes.md" && i.message.contains("ambiguous name")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == "dev/name with space/.permissions"
                && i.message.contains("unsupported folder name")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == "dev/bad?name.md" && i.message.contains("control character")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == "vendor/sub" && i.message.contains("submodule")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".gitmodules" && i.message.contains("submodule")));
        assert!(report
            .issues
            .iter()
            .any(|i| i.path == ".org/identities.yaml" && i.message.contains("share the same sub")));
        assert!(report.issues.iter().any(
            |i| i.path == ".org/identities.yaml" && i.message.contains("share the same email")
        ));
    }
}
