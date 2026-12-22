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
    /// Requested runner labels, all required. `None` means [`DEFAULT_RUNS_ON`].
    pub runs_on: Option<Vec<String>>,
    /// OCI image the job runs in (external runner pools only).
    pub image: Option<String>,
    /// Non-secret environment of the job.
    pub env: Option<BTreeMap<String, String>>,
}

impl JobSpec {
    /// Whether the job uses a workflow v2 field, which selects the v2 digest.
    pub fn uses_v2_fields(&self) -> bool {
        self.runs_on.is_some() || self.image.is_some() || self.env.is_some()
    }
}

/// Runner label of a job without `runs_on`.
pub const DEFAULT_RUNS_ON: &str = "managed:small";
const MANAGED_SIZES: [&str; 3] = ["managed:small", "managed:medium", "managed:large"];
const MAX_LABELS: usize = 8;
const MAX_ENV_ENTRIES: usize = 50;
const MAX_ENV_VALUE_BYTES: usize = 4096;
const MAX_IMAGE_BYTES: usize = 512;
// Same lists as web/lib/ci-secret-policy.ts: names that configure the runner's loader, shell,
// HTTP client or Git transport. testdata/workflow-v2.json checks both.
const RESERVED_ENV_NAMES: [&str; 25] = [
    "CI",
    "UID",
    "EUID",
    "PPID",
    "FTP_PROXY",
    "PATH",
    "HOME",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "SHELLOPTS",
    "ENV",
    "IFS",
    "CDPATH",
    "PS4",
    "LANG",
    "LANGUAGE",
    "TMPDIR",
    "TZ",
    "LOCPATH",
    "CALLBACK_TOKEN",
    "ALL_PROXY",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
];
const RESERVED_ENV_PREFIXES: [&str; 14] = [
    "GITHUB_",
    "GITFACET_",
    "FLY_",
    "LD_",
    "DYLD_",
    "BASH",
    "GIT_",
    "CURL_",
    "PYTHON",
    "SSL_",
    "LC_",
    "MALLOC_",
    "GCONV_",
    "OPENSSL_",
];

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
                "runs_on",
                "image",
                "env",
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
        let runs_on = parse_runs_on(get("runs_on"), id)?;
        let image = match get("image") {
            None => None,
            Some(Value::String(s)) if valid_image(s) => Some(s.clone()),
            Some(_) => {
                return Err(WorkflowError(format!(
                    "job \"{id}\": image must be an OCI image reference"
                )))
            }
        };
        let env = parse_env(get("env"), id)?;
        if let (Some(env), Some(folder)) = (&env, &secrets_from) {
            let declared = &acl.perms[folder].folder.secrets_ci;
            if let Some(name) = declared.iter().find(|name| env.contains_key(*name)) {
                return Err(WorkflowError(format!(
                    "job \"{id}\": env \"{name}\" is also a secret of secrets_from"
                )));
            }
        }
        out.insert(
            id.to_string(),
            JobSpec {
                on,
                paths,
                as_identity,
                secrets_from,
                run,
                timeout_minutes,
                runs_on,
                image,
                env,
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

fn valid_label(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || i > 0 && matches!(b, b'.' | b'_' | b':' | b'-')
        })
}
fn parse_runs_on(v: Option<&Value>, id: &str) -> Result<Option<Vec<String>>, WorkflowError> {
    let refused = |what: &str| WorkflowError(format!("job \"{id}\": {what}"));
    let labels = match v {
        None => return Ok(None),
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Sequence(xs)) if (1..=MAX_LABELS).contains(&xs.len()) => xs
            .iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| refused("runs_on entries must be label strings"))?,
        _ => {
            return Err(refused(
                "runs_on must be a label or a list of 1 to 8 labels",
            ))
        }
    };
    if labels.iter().any(|label| !valid_label(label)) {
        return Err(refused("runs_on has an invalid label"));
    }
    if labels.iter().collect::<BTreeSet<_>>().len() != labels.len() {
        return Err(refused("runs_on has a duplicate label"));
    }
    if labels.iter().any(|label| label.starts_with("managed:"))
        && !(labels.len() == 1 && MANAGED_SIZES.contains(&labels[0].as_str()))
    {
        return Err(refused(
            "a managed runner is exactly one of managed:small, managed:medium, managed:large",
        ));
    }
    Ok(Some(labels))
}

/// `[host[:port]/]path[:tag][@sha256:hex]`, the OCI distribution grammar in ASCII. No character
/// outside it is accepted, so the reference can never carry a flag, a space or shell syntax.
fn valid_image(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_IMAGE_BYTES {
        return false;
    }
    let name = match s.split_once('@') {
        None => s,
        Some((name, digest)) => {
            let hex = digest.strip_prefix("sha256:").unwrap_or("");
            if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return false;
            }
            name
        }
    };
    let (host, path) = match name.split_once('/') {
        Some((first, rest)) if first == "localhost" || first.contains(['.', ':']) => {
            (Some(first), rest)
        }
        _ => (None, name),
    };
    if host.is_some_and(|host| !valid_image_host(host)) {
        return false;
    }
    let path = match path.split_once(':') {
        None => path,
        Some((path, tag)) => {
            let ok = (1..=128).contains(&tag.len())
                && tag.bytes().enumerate().all(|(i, b)| {
                    b.is_ascii_alphanumeric() || b == b'_' || i > 0 && matches!(b, b'.' | b'-')
                });
            if !ok {
                return false;
            }
            path
        }
    };
    path.split('/').all(valid_image_component)
}
fn valid_image_host(s: &str) -> bool {
    let (host, port) = match s.split_once(':') {
        None => (s, None),
        Some((host, port)) => (host, Some(port)),
    };
    host.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) && port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}
/// `[a-z0-9]+` runs joined by `.`, `_`, `__` or any number of `-`.
fn valid_image_component(s: &str) -> bool {
    let alnum = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    s.starts_with(alnum)
        && s.ends_with(alnum)
        && s.split(alnum).all(|separator| {
            matches!(separator, "" | "." | "_" | "__") || separator.bytes().all(|b| b == b'-')
        })
}

fn valid_env_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_uppercase() || i > 0 && (b.is_ascii_digit() || b == b'_'))
        && !RESERVED_ENV_NAMES.contains(&s)
        && !RESERVED_ENV_PREFIXES.iter().any(|p| s.starts_with(p))
}
fn parse_env(
    v: Option<&Value>,
    id: &str,
) -> Result<Option<BTreeMap<String, String>>, WorkflowError> {
    let refused = |what: &str| WorkflowError(format!("job \"{id}\": {what}"));
    let map = match v {
        None => return Ok(None),
        Some(Value::Mapping(m)) if m.len() <= MAX_ENV_ENTRIES => m,
        _ => return Err(refused("env must be a mapping of at most 50 entries")),
    };
    let mut out = BTreeMap::new();
    for (name, value) in map {
        let name = name
            .as_str()
            .filter(|name| valid_env_name(name))
            .ok_or_else(|| refused("env has an invalid or reserved name"))?;
        let value = value
            .as_str()
            .filter(|value| {
                value.len() <= MAX_ENV_VALUE_BYTES
                    && !value
                        .chars()
                        .any(|c| c < ' ' && c != '\n' && c != '\t' || c == '\u{7f}')
            })
            .ok_or_else(|| {
                refused(&format!(
                    "env \"{name}\" must be a string of at most 4096 bytes without control characters"
                ))
            })?;
        out.insert(name.to_string(), value.to_string());
    }
    Ok(Some(out))
}

/// v2 layout: `gitfacet.workflow.v2\0`, then for each field its label, its number of values, and
/// each value preceded by its byte length, all NUL-terminated. Lengths make the encoding injective.
fn workflow_digest_v2(job: &JobSpec) -> String {
    let timeout = [job.timeout_minutes.to_string()];
    let env: Vec<String> = job
        .env
        .iter()
        .flatten()
        .flat_map(|(name, value)| [name.clone(), value.clone()])
        .collect();
    let fields: [(&str, &[String]); 9] = [
        ("on", &job.on),
        ("paths", &job.paths),
        ("run", &job.run),
        ("as", std::slice::from_ref(&job.as_identity)),
        ("secrets_from", job.secrets_from.as_slice()),
        ("timeout_minutes", &timeout),
        ("runs_on", job.runs_on.as_deref().unwrap_or(&[])),
        ("image", job.image.as_slice()),
        ("env", &env),
    ];
    let mut bytes = b"gitfacet.workflow.v2\0".to_vec();
    for (label, values) in fields {
        bytes.extend_from_slice(format!("{label}\0{}\0", values.len()).as_bytes());
        for value in values {
            bytes.extend_from_slice(format!("{}\0{value}\0", value.len()).as_bytes());
        }
    }
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Canonical digest used to bind dispatch and claim to the exact normalized job. A job without a
/// v2 field keeps its v1 digest.
pub fn workflow_digest(job: &JobSpec) -> String {
    if job.uses_v2_fields() {
        return workflow_digest_v2(job);
    }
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

    /// testdata/workflow-v2.json is also read by web/lib/ci-workflow.test.ts.
    #[test]
    fn workflow_v2_vectors_match_typescript() {
        let vectors: Value =
            yaml_serde::from_str(include_str!("../testdata/workflow-v2.json")).unwrap();
        let list = |name: &str| vectors[name].as_sequence().unwrap().clone();
        let parse = |fields: &str| {
            let text = format!(
                "version: 1\njobs:\n  deploy: {{on: push:main, as: agent-deploy, run: [./deploy.sh], {fields}}}\n"
            );
            parse_workflow("app/.gitfacet/ci.yaml", &text, "app", &acl())
        };
        for vector in list("digests") {
            let fields = vector["fields"].as_str().unwrap();
            let workflow = parse(fields).unwrap_or_else(|e| panic!("{fields}: {e}"));
            assert_eq!(
                workflow_digest(&workflow.jobs["deploy"]),
                vector["digest"].as_str().unwrap(),
                "{fields}"
            );
        }
        for fields in list("rejected") {
            let fields = fields.as_str().unwrap();
            assert!(parse(fields).is_err(), "{fields}");
        }
        for image in list("images") {
            assert!(valid_image(image.as_str().unwrap()), "{image:?}");
        }
        for image in list("rejected_images") {
            assert!(!valid_image(image.as_str().unwrap()), "{image:?}");
        }
        for name in list("rejected_env_names") {
            assert!(!valid_env_name(name.as_str().unwrap()), "{name:?}");
        }
    }

    #[test]
    fn workflow_v2_env_cannot_shadow_a_declared_secret_and_has_limits() {
        let parse = |fields: String| {
            let text = format!("version: 1\njobs:\n  deploy: {{on: push:main, as: agent-deploy, run: [./deploy.sh], {fields}}}\n");
            parse_workflow("app/.gitfacet/ci.yaml", &text, "app", &acl())
        };
        assert!(parse("secrets_from: app/prod, env: {DEPLOY_TOKEN: x}".into()).is_err());
        assert!(parse("secrets_from: app/prod, env: {DEPLOY_ENV: x}".into()).is_ok());
        let entries = |n: usize| {
            let list: Vec<String> = (0..n).map(|i| format!("V{i}: x")).collect();
            format!("env: {{{}}}", list.join(", "))
        };
        assert!(parse(entries(50)).is_ok());
        assert!(parse(entries(51)).is_err());
        assert!(parse(format!("env: {{A: {}}}", "x".repeat(4096))).is_ok());
        assert!(parse(format!("env: {{A: {}}}", "x".repeat(4097))).is_err());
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
