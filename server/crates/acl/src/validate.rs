//! Pure validation of a repository tree supplied by a caller.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::parse::{group_name, is_directory_path, permissions_dir, MAX_RIGHTS_FILE_BYTES};
use crate::push_policy::{
    fold, is_permissions_variant, prefixes, rights_kind, validate_directory, validate_group,
    validate_permissions, NO_ADMIN, NO_LOCAL_ADMIN,
};
use crate::resolve::{base_name, parent_dir};
use crate::workflow::{is_workflow_variant, parse_workflow, workflow_dir_or_root};
use crate::Acl;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TreeFile {
    pub path: String,
    pub size: u64,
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

    if strict {
        let mut folded: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for f in files {
            if f.path.chars().any(char::is_control) {
                issue(&mut issues, safe_path(&f.path), "control character in path");
            }
            if f.is_symlink || f.is_submodule || base_name(&f.path) == ".gitmodules" {
                issue(
                    &mut issues,
                    safe_path(&f.path),
                    "symlinks and submodules are not allowed",
                );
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
