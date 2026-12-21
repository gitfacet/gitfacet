//! Strict, main-governed `.gitfacet/ci.yaml` workflow parsing and CI authorization helpers.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;
use yaml_serde::Value;

use crate::push_policy::{has_anchor_or_alias, yaml_map};
use crate::{Acl, IdentityKind, Role};

/// A normalized workflow job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub on: Vec<String>,
    pub paths: Vec<String>,
    pub as_identity: String,
    pub secrets_from: Option<String>,
    pub run: Vec<String>,
    pub timeout_minutes: u8,
}

/// A normalized CI workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub version: u8,
    pub jobs: BTreeMap<String, JobSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowError(pub String);
impl std::fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for WorkflowError {}

/// Return the containing folder for an exact recognized workflow path.
pub fn workflow_dir(path: &str) -> Option<&str> {
    let prefix = path.strip_suffix("/.gitfacet/ci.yaml")?;
    if prefix.is_empty() || prefix == ".org" || prefix.starts_with(".org/") {
        return None;
    }
    if prefix
        .split('/')
        .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return None;
    }
    Some(prefix)
}

/// Root workflow is `.gitfacet/ci.yaml` and has the empty containing folder.
pub fn workflow_dir_or_root(path: &str) -> Option<&str> {
    if path == ".gitfacet/ci.yaml" {
        Some("")
    } else {
        workflow_dir(path)
    }
}

pub fn is_workflow_path(path: &str) -> bool {
    workflow_dir_or_root(path).is_some()
}

/// Case/Unicode folded workflow variant, used to produce a format refusal after authorization.
pub fn workflow_variant_dir(path: &str) -> Option<String> {
    let mut parts = path.split('/').collect::<Vec<_>>();
    if parts.len() < 2 {
        return None;
    }
    let ci = parts.pop()?;
    let facet = parts.pop()?;
    let fold = |value: &str| {
        value
            .nfc()
            .flat_map(char::to_lowercase)
            .nfc()
            .collect::<String>()
    };
    if fold(ci) != "ci.yaml" || fold(facet) != ".gitfacet" {
        return None;
    }
    let dir = parts.join("/");
    if dir == ".org"
        || dir.starts_with(".org/")
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    Some(dir)
}

pub fn is_workflow_variant(path: &str) -> bool {
    workflow_dir_or_root(path).is_none() && workflow_variant_dir(path).is_some()
}

/// Parse a strict workflow. `workflow_dir` is empty for a root workflow.
pub fn parse_workflow(
    path: &str,
    text: &str,
    workflow_dir: &str,
    acl: &Acl,
) -> Result<Workflow, WorkflowError> {
    if text.len() > crate::MAX_RIGHTS_FILE_BYTES as usize {
        return Err(WorkflowError(format!(
            "{path}: file exceeds {} bytes",
            crate::MAX_RIGHTS_FILE_BYTES
        )));
    }
    if has_anchor_or_alias(text) {
        return Err(WorkflowError(
            "YAML anchors, aliases, and tags are not allowed".into(),
        ));
    }
    let root_value: Value =
        yaml_serde::from_str(text).map_err(|e| WorkflowError(format!("invalid YAML: {e}")))?;
    if contains_unsafe_yaml(&root_value) {
        return Err(WorkflowError(
            "YAML anchors, aliases, tags, and null values are not allowed".into(),
        ));
    }
    let map = yaml_map(text).map_err(WorkflowError)?;
    let allowed = ["version", "jobs"];
    for (k, _) in &map {
        if !allowed.contains(&k.as_str()) {
            return Err(WorkflowError(format!("unknown key \"{k}\"")));
        }
    }
    let version = match map.iter().find(|(k, _)| k == "version").map(|(_, v)| v) {
        Some(Value::Number(n)) if n.as_u64() == Some(1) => 1,
        _ => return Err(WorkflowError("version must be integer 1".into())),
    };
    let jobs = match map.iter().find(|(k, _)| k == "jobs").map(|(_, v)| v) {
        Some(Value::Mapping(m)) if !m.is_empty() => m,
        _ => return Err(WorkflowError("jobs must be a non-empty mapping".into())),
    };
    let mut out = BTreeMap::new();
    for (key, value) in jobs {
        let id = key
            .as_str()
            .ok_or_else(|| WorkflowError("job id must be a string".into()))?;
        if !valid_job_id(id) {
            return Err(WorkflowError(format!("invalid job id \"{id}\"")));
        }
        let fields = match value {
            Value::Mapping(m) => m,
            _ => return Err(WorkflowError(format!("job \"{id}\" must be a mapping"))),
        };
        let get = |name: &str| {
            fields
                .iter()
                .find(|(k, _)| k.as_str() == Some(name))
                .map(|(_, v)| v)
        };
        for (k, _) in fields {
            let k = k
                .as_str()
                .ok_or_else(|| WorkflowError("job key must be a string".into()))?;
            if ![
                "on",
                "paths",
                "as",
                "secrets_from",
                "run",
                "timeout_minutes",
            ]
            .contains(&k)
            {
                return Err(WorkflowError(format!("job \"{id}\": unknown key \"{k}\"")));
            }
        }
        let on = parse_triggers(get("on"))?;
        let paths = parse_paths(get("paths"), workflow_dir)?;
        let as_identity = match get("as") {
            Some(Value::String(s)) if s.starts_with("agent-") => s.clone(),
            _ => {
                return Err(WorkflowError(format!(
                    "job \"{id}\": as must name a service identity"
                )))
            }
        };
        match acl.users.get(&as_identity) {
            Some(e) if e.kind == IdentityKind::Service => {}
            _ => {
                return Err(WorkflowError(format!(
                    "job \"{id}\": service identity \"{as_identity}\" is not declared"
                )))
            }
        }
        let secrets_from = match get("secrets_from") {
            None => None,
            Some(Value::String(s)) => {
                validate_folder_path(s)?;
                let p = acl.perms.get(s).ok_or_else(|| {
                    WorkflowError(format!(
                        "job \"{id}\": secrets_from must name a declared folder"
                    ))
                })?;
                if p.folder.inherit || p.folder.secrets_ci.is_empty() {
                    return Err(WorkflowError(format!("job \"{id}\": secrets_from must be a closed folder with non-empty secrets.ci")));
                }
                if acl.dir_role(&as_identity, s) < Some(Role::Read) {
                    return Err(WorkflowError(format!(
                        "job \"{id}\": service identity lacks read+ on secrets_from"
                    )));
                }
                Some(s.clone())
            }
            Some(_) => {
                return Err(WorkflowError(format!(
                    "job \"{id}\": secrets_from must be a folder path"
                )))
            }
        };
        let run = parse_run(get("run"), id)?;
        let timeout_minutes = match get("timeout_minutes") {
            None => 15,
            Some(Value::Number(n)) => {
                let n = n.as_u64().ok_or_else(|| {
                    WorkflowError(format!("job \"{id}\": timeout_minutes must be an integer"))
                })?;
                if !(1..=60).contains(&n) {
                    return Err(WorkflowError(format!(
                        "job \"{id}\": timeout_minutes must be between 1 and 60"
                    )));
                }
                n as u8
            }
            Some(_) => {
                return Err(WorkflowError(format!(
                    "job \"{id}\": timeout_minutes must be an integer"
                )))
            }
        };
        out.insert(
            id.to_string(),
            JobSpec {
                on,
                paths,
                as_identity,
                secrets_from,
                run,
                timeout_minutes,
            },
        );
    }
    Ok(Workflow { version, jobs: out })
}

/// Extract `secrets_from` folder names without validating the rest of the workflow. This is used
/// for P-14 authorization ordering, so an unauthorized caller receives no format or existence leak.
fn workflow_jobs_raw(text: &str) -> BTreeMap<String, (Option<String>, String)> {
    let Ok(Value::Mapping(root)) = yaml_serde::from_str::<Value>(text) else {
        return BTreeMap::new();
    };
    let Some(Value::Mapping(jobs)) = root
        .iter()
        .find(|(k, _)| k.as_str() == Some("jobs"))
        .map(|(_, v)| v)
    else {
        return BTreeMap::new();
    };
    jobs.iter()
        .filter_map(|(id, value)| {
            let id = id.as_str()?.to_string();
            let Value::Mapping(fields) = value else {
                return None;
            };
            let secret = fields
                .iter()
                .find(|(k, _)| k.as_str() == Some("secrets_from"))
                .and_then(|(_, v)| v.as_str())
                .map(str::to_string);
            let canonical = yaml_serde::to_string(value).ok()?;
            Some((id, (secret, canonical)))
        })
        .collect()
}

/// Returns secret-folder references for jobs whose full raw job definition changed.
pub fn workflow_changed_secret_dirs(old: Option<&str>, new: Option<&str>) -> Vec<String> {
    let old = old.map(workflow_jobs_raw).unwrap_or_default();
    let new = new.map(workflow_jobs_raw).unwrap_or_default();
    let ids: BTreeSet<String> = old.keys().chain(new.keys()).cloned().collect();
    ids.into_iter()
        .filter(|id| old.get(id) != new.get(id))
        .flat_map(|id| {
            [
                old.get(&id).and_then(|j| j.0.as_ref()),
                new.get(&id).and_then(|j| j.0.as_ref()),
            ]
        })
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn workflow_secret_jobs(text: &str) -> BTreeMap<String, String> {
    workflow_jobs_raw(text)
        .into_iter()
        .filter_map(|(id, (secret, _))| secret.map(|s| (id, s)))
        .collect()
}

pub fn workflow_secret_dirs(text: &str) -> Vec<String> {
    workflow_secret_jobs(text).into_values().collect()
}

pub fn parse_workflow_text(
    path: &str,
    text: &str,
    workflow_dir: &str,
    acl: &Acl,
) -> Result<Workflow, WorkflowError> {
    parse_workflow(path, text, workflow_dir, acl)
}

fn contains_unsafe_yaml(value: &Value) -> bool {
    match value {
        Value::Null | Value::Tagged(_) => true,
        Value::Sequence(xs) => xs.iter().any(contains_unsafe_yaml),
        Value::Mapping(m) => m
            .iter()
            .any(|(k, v)| contains_unsafe_yaml(k) || contains_unsafe_yaml(v)),
        _ => false,
    }
}

fn valid_job_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && (s.as_bytes()[0].is_ascii_lowercase() || s.as_bytes()[0].is_ascii_digit())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}
fn parse_triggers(v: Option<&Value>) -> Result<Vec<String>, WorkflowError> {
    let values = match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Sequence(xs)) if !xs.is_empty() => xs
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| WorkflowError("on entries must be trigger strings".into()))
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => {
            return Err(WorkflowError(
                "on must be a trigger string or non-empty list".into(),
            ))
        }
    };
    let allowed = ["push:main", "push:branch", "pull_request"];
    let mut seen = BTreeSet::new();
    for x in &values {
        if !allowed.contains(&x.as_str()) {
            return Err(WorkflowError(format!("unknown trigger \"{x}\"")));
        }
        if !seen.insert(x) {
            return Err(WorkflowError(format!("duplicate trigger \"{x}\"")));
        }
    }
    Ok(values)
}
fn parse_paths(v: Option<&Value>, dir: &str) -> Result<Vec<String>, WorkflowError> {
    let Some(v) = v else { return Ok(vec![]) };
    let Value::Sequence(xs) = v else {
        return Err(WorkflowError("paths must be a non-empty list".into()));
    };
    if xs.is_empty() {
        return Err(WorkflowError("paths must be a non-empty list".into()));
    }
    let mut out = Vec::new();
    for x in xs {
        let s = x
            .as_str()
            .ok_or_else(|| WorkflowError("paths entries must be strings".into()))?;
        if s.is_empty()
            || s.starts_with('/')
            || s.split('/').any(|p| p.is_empty() || p == "..")
            || (s == "." || s.starts_with("./"))
        {
            return Err(WorkflowError(format!(
                "path glob \"{s}\" escapes its workflow folder"
            )));
        }
        if !dir.is_empty() && !(s == dir || s.starts_with(&format!("{dir}/"))) {
            return Err(WorkflowError(format!("path glob \"{s}\" is outside {dir}")));
        }
        out.push(s.to_string());
    }
    Ok(out)
}
fn validate_folder_path(s: &str) -> Result<(), WorkflowError> {
    if s.is_empty()
        || s.starts_with('/')
        || s.ends_with('/')
        || s.split('/').any(|p| p.is_empty() || p == "." || p == "..")
    {
        Err(WorkflowError(format!(
            "invalid secrets_from folder \"{s}\""
        )))
    } else {
        Ok(())
    }
}
fn parse_run(v: Option<&Value>, id: &str) -> Result<Vec<String>, WorkflowError> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(s
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()),
        Some(Value::Sequence(xs)) if !xs.is_empty() => {
            let mut out = Vec::new();
            for x in xs {
                let s = x.as_str().ok_or_else(|| {
                    WorkflowError(format!("job \"{id}\": run entries must be strings"))
                })?;
                if s.trim().is_empty() {
                    return Err(WorkflowError(format!(
                        "job \"{id}\": run entries must be non-empty"
                    )));
                }
                out.push(s.to_string());
            }
            Ok(out)
        }
        _ => Err(WorkflowError(format!(
            "job \"{id}\": run must be a non-empty string or list"
        ))),
    }
}

/// Canonical digest used to bind dispatch and claim to the exact normalized job.
pub fn workflow_digest(job: &JobSpec) -> String {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"gitfacet.workflow.v1\0");
    for (label, values) in [("on", &job.on), ("paths", &job.paths), ("run", &job.run)] {
        bytes.extend_from_slice(label.as_bytes());
        bytes.push(0);
        for v in values {
            bytes.extend_from_slice(v.as_bytes());
            bytes.push(0);
        }
    }
    bytes.extend_from_slice(b"as\0");
    bytes.extend_from_slice(job.as_identity.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(b"secrets_from\0");
    if let Some(s) = &job.secrets_from {
        bytes.extend_from_slice(s.as_bytes());
    }
    bytes.push(0);
    bytes.extend_from_slice(b"timeout_minutes\0");
    bytes.extend_from_slice(job.timeout_minutes.to_string().as_bytes());
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn derive_secret_runner_repo(
    workspace_id: &str,
    repo_id: &str,
    canonical_secret_dir: &str,
) -> String {
    derive(&format!(
        "secret\0{workspace_id}\0{repo_id}\0{canonical_secret_dir}"
    ))
}
pub fn derive_nosecret_runner_repo(workspace_id: &str, repo_id: &str) -> String {
    derive(&format!("nosecret\0{workspace_id}\0{repo_id}"))
}
fn derive(input: &str) -> String {
    let d = Sha256::digest(input.as_bytes());
    format!(
        "ci-{}",
        d.iter()
            .take(12)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

pub fn can_identities_dispatch_job(
    acl: &Acl,
    workflow_dir: &str,
    job: &JobSpec,
    identities: &[String],
) -> bool {
    let mut folders = BTreeSet::new();
    folders.insert(workflow_dir.to_string());
    for dir in acl.perms.keys() {
        if acl.dir_role(&job.as_identity, dir) >= Some(Role::Read) {
            folders.insert(dir.clone());
        }
    }
    if let Some(s) = &job.secrets_from {
        folders.insert(s.clone());
    }
    identities.iter().all(|id| {
        folders
            .iter()
            .all(|folder| acl.dir_role(id, folder) >= Some(Role::Read))
    })
}
pub fn job_log_scope_folders(acl: &Acl, workflow_dir: &str, job: &JobSpec) -> BTreeSet<String> {
    let mut folders = BTreeSet::from([workflow_dir.to_string()]);
    for dir in acl.perms.keys() {
        if acl.dir_role(&job.as_identity, dir) >= Some(Role::Read) {
            folders.insert(dir.clone());
        }
    }
    if let Some(s) = &job.secrets_from {
        folders.insert(s.clone());
    }
    folders
}
pub fn caller_can_view_run(
    acl: &Acl,
    workflow_dir: &str,
    log_scope_folders: &BTreeSet<String>,
    caller: &str,
) -> bool {
    acl.dir_role(caller, workflow_dir) >= Some(Role::Read)
        && log_scope_folders
            .iter()
            .all(|folder| acl.dir_role(caller, folder) >= Some(Role::Read))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acl() -> Acl {
        Acl::from_files([
            (".org/identities.yaml", "version: 3\nidentities:\n  alice:\n    sub: alice\n  agent-deploy:\n    type: service\n    sub: deploy\n"),
            (".permissions", "version: 2\ngrants:\n  alice: admin\n"),
            ("app/.permissions", "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-deploy: read\n"),
            ("app/prod/.permissions", "version: 2\ninherit: false\ngrants:\n  alice: admin\n  agent-deploy: read\nsecrets:\n  ci: [DEPLOY_TOKEN]\n"),
        ]).unwrap()
    }

    #[test]
    fn strict_workflow_normalizes_and_digests_jobs() {
        let workflow = parse_workflow("app/.gitfacet/ci.yaml", "version: 1\njobs:\n  deploy:\n    on: [push:main, pull_request]\n    paths: [app/src/**]\n    as: agent-deploy\n    secrets_from: app/prod\n    run: |\n      cargo build\n      cargo test\n    timeout_minutes: 20\n", "app", &acl()).unwrap();
        let job = workflow.jobs.get("deploy").unwrap();
        assert_eq!(job.run, ["cargo build", "cargo test"]);
        assert_eq!(job.timeout_minutes, 20);
        assert_eq!(workflow_digest(job).len(), 64);
    }

    #[test]
    fn workflow_rejects_unsafe_shapes_and_paths() {
        let a = acl();
        for text in [
            "version: 2\njobs: {build: {on: push:main, as: agent-deploy, run: [echo]}}\n",
            "version: 1\njobs: {build: {on: push:main, as: agent-deploy, run: [echo], paths: [../secret]}}\n",
            "version: 1\njobs: {build: {on: push:main, as: alice, run: [echo]}}\n",
            "version: 1\njobs: {build: {on: push:main, as: agent-deploy, run: [echo], timeout_minutes: 61}}\n",
        ] { assert!(parse_workflow("app/.gitfacet/ci.yaml", text, "app", &a).is_err(), "{text}"); }
    }

    #[test]
    fn workflow_variants_fold_case_and_job_changes_include_secret_sources() {
        assert_eq!(
            workflow_variant_dir("app/.Gitfacet/CI.YAML").as_deref(),
            Some("app")
        );
        assert!(is_workflow_variant("app/.gitfacet/CI.YAML"));
        let old = "version: 1\njobs:\n  deploy:\n    on: push:main\n    as: agent-deploy\n    secrets_from: app/prod\n    run: [echo old]\n";
        let new = old.replace("echo old", "echo new");
        assert_eq!(
            workflow_changed_secret_dirs(Some(old), Some(&new)),
            vec!["app/prod"]
        );
    }

    #[test]
    fn runner_names_are_domain_separated() {
        let secret = derive_secret_runner_repo("w", "r", "__nosecrets__");
        let none = derive_nosecret_runner_repo("w", "r");
        assert_ne!(secret, none);
        assert!(secret.starts_with("ci-") && secret.len() == 27);
        assert_eq!(secret, derive_secret_runner_repo("w", "r", "__nosecrets__"));
    }
}
