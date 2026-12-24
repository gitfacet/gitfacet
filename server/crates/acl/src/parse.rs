//! Strict parsing of `.permissions` and `.org/` files.
//!
//! Any error invalidates the entire ACL: access must never be opened because a rule
//! could not be parsed (guardrail #4).

use std::collections::{BTreeMap, BTreeSet};

use serde::{
    de::{DeserializeOwned, Error as DeError},
    Deserialize,
};
use yaml_serde::Value;

use crate::model::{
    Acl, HistoryOnGrant, IdentityKind, PermFile, PushMode, Role, Scope, SymlinkPolicy, UserEntry,
    ALL_GROUP,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPerm {
    version: u8,
    #[serde(default = "yes")]
    inherit: bool,
    push_mode: Option<PushMode>,
    history_on_grant: Option<HistoryOnGrant>,
    #[serde(default)]
    grants: BTreeMap<String, Role>,
    files: Option<BTreeMap<String, RawFileEntry>>,
    secrets: Option<RawSecrets>,
    /// Only declared so the field is known: its value is checked by `parse_symlinks`.
    #[allow(dead_code)]
    symlinks: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFileEntry {
    #[serde(default = "yes")]
    inherit: bool,
    push_mode: Option<PushMode>,
    history_on_grant: Option<HistoryOnGrant>,
    #[serde(default)]
    grants: BTreeMap<String, Role>,
    secrets: Option<RawSecrets>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSecrets {
    ci: Option<Vec<String>>,
    local: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGroup {
    version: u8,
    #[serde(default)]
    #[allow(dead_code)]
    owners: Vec<String>,
    #[serde(default)]
    members: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUsers {
    version: u8,
    #[serde(default)]
    users: BTreeMap<String, RawUser>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUser {
    #[serde(default)]
    admin: bool,
    iss: Option<String>,
    sub: Option<String>,
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentities {
    version: u8,
    #[serde(default)]
    identities: BTreeMap<String, RawIdentity>,
}

#[derive(Deserialize, Default, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawKind {
    #[default]
    User,
    Service,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentity {
    #[serde(default, rename = "type")]
    kind: RawKind,
    #[serde(default)]
    admin: bool,
    iss: Option<String>,
    sub: Option<String>,
    email: Option<String>,
    owner: Option<String>,
}

/// Path of the directory of identities (people and service accounts). Required: it names every
/// identity. Who administers the repository is said by the root `.permissions`, not here.
pub const IDENTITIES_PATH: &str = ".org/identities.yaml";

/// Version of the `.org/identities.yaml` format (3: `identities:` map, `type: user|service`).
pub const IDENTITIES_VERSION: u8 = 3;

/// Legacy path of the people directory, still read when `.org/identities.yaml` is absent.
pub const USERS_PATH: &str = ".org/users.yaml";

/// Version of the legacy `.org/users.yaml` format (2: `admin` flag, replaces `.org/admins.yaml`).
pub const USERS_VERSION: u8 = 2;

/// Maximum size of a permission file in bytes.
pub const MAX_RIGHTS_FILE_BYTES: u64 = 65_536;

/// Prefix of every service account name.
pub const SERVICE_PREFIX: &str = "agent-";

/// True for the directory, in its current or legacy location.
pub fn is_directory_path(path: &str) -> bool {
    path == IDENTITIES_PATH || path == USERS_PATH
}

/// Return whether a path is a recognized policy file.
pub fn is_policy_file(path: &str) -> bool {
    permissions_dir(path).is_some() || is_directory_path(path) || group_name(path).is_some()
}

/// Onboarding adds a bound user without any legacy admin flag, even a false
/// one. The parsed ACL intentionally treats an absent flag as false.
pub fn onboarding_entry_without_admin(directory: &str, name: &str) -> bool {
    from_str_strict::<Value>(directory).is_ok_and(|value| {
        value["identities"][name]
            .as_mapping()
            .is_some_and(|entry| !entry.contains_key("admin"))
    })
}

/// Legacy `.org/users.yaml` (version 2): people only.
fn parse_users(text: &str, errors: &mut Vec<String>) -> Option<BTreeMap<String, UserEntry>> {
    let raw = match from_str_strict::<RawUsers>(text) {
        Ok(r) => r,
        Err(e) => {
            errors.push(format!("{USERS_PATH}: {e}"));
            return None;
        }
    };
    if raw.version != USERS_VERSION {
        errors.push(format!(
            "{USERS_PATH}: version must be {USERS_VERSION} (found {})",
            raw.version
        ));
    }
    let entries = raw.users.into_iter().map(|(name, u)| {
        let raw = RawIdentity {
            kind: RawKind::User,
            admin: u.admin,
            iss: u.iss,
            sub: u.sub,
            email: u.email,
            owner: None,
        };
        (name, raw)
    });
    Some(check_entries(USERS_PATH, entries, errors))
}

/// `.org/identities.yaml` (version 3): people and service accounts.
fn parse_identities(text: &str, errors: &mut Vec<String>) -> Option<BTreeMap<String, UserEntry>> {
    let raw = match from_str_strict::<RawIdentities>(text) {
        Ok(r) => r,
        Err(e) => {
            errors.push(format!("{IDENTITIES_PATH}: {e}"));
            return None;
        }
    };
    if raw.version != IDENTITIES_VERSION {
        errors.push(format!(
            "{IDENTITIES_PATH}: version must be {IDENTITIES_VERSION} (found {})",
            raw.version
        ));
    }
    Some(check_entries(IDENTITIES_PATH, raw.identities, errors))
}

/// Valid names, each person bound (`sub`) or pending (`email`), each service account bound (and
/// owned by a person when it names an owner), unique (`iss`, `sub`) pairs and emails.
fn check_entries(
    path: &str,
    raw: impl IntoIterator<Item = (String, RawIdentity)>,
    errors: &mut Vec<String>,
) -> BTreeMap<String, UserEntry> {
    let clean = |v: Option<String>| v.map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let mut users = BTreeMap::new();
    let mut subjects = BTreeMap::new();
    let mut emails = BTreeMap::new();
    for (name, u) in raw {
        if !is_valid_name(&name) || name != name.to_lowercase() {
            errors.push(format!("{path}: invalid name \"{name}\""));
            continue;
        }
        let service = u.kind == RawKind::Service;
        if service != name.starts_with(SERVICE_PREFIX) {
            errors.push(if service {
                format!("{path}: service account \"{name}\" must be named {SERVICE_PREFIX}…")
            } else {
                format!("{path}: invalid name \"{name}\" ({SERVICE_PREFIX}… is reserved for type: service)")
            });
            continue;
        }
        let entry = UserEntry {
            kind: if service {
                IdentityKind::Service
            } else {
                IdentityKind::User
            },
            owner: clean(u.owner),
            admin: u.admin,
            iss: clean(u.iss).map(|i| i.trim_end_matches('/').to_string()),
            sub: clean(u.sub),
            email: clean(u.email).map(|e| e.to_lowercase()),
        };
        if service {
            if entry.sub.is_none() {
                errors.push(format!("{path}: service account \"{name}\" missing sub"));
            }
            if entry.email.is_some() {
                errors.push(format!(
                    "{path}: service account \"{name}\" cannot have an email"
                ));
            }
        } else {
            if entry.owner.is_some() {
                errors.push(format!(
                    "{path}: \"{name}\": owner is only for type: service"
                ));
            }
            if entry.sub.is_none() && entry.email.is_none() {
                errors.push(format!("{path}: \"{name}\" missing sub and email"));
            }
        }
        if entry
            .sub
            .as_deref()
            .is_some_and(|s| s.len() > 255 || s.chars().any(char::is_control))
        {
            errors.push(format!("{path}: \"{name}\": invalid sub"));
        }
        if entry.email.as_deref().is_some_and(|e| !e.contains('@')) {
            errors.push(format!("{path}: \"{name}\": invalid email"));
        }
        if let Some(sub) = &entry.sub {
            let key = (entry.iss.clone(), sub.clone());
            if let Some(other) = subjects.insert(key, name.clone()) {
                errors.push(format!(
                    "{path}: \"{name}\" and \"{other}\" share the same sub"
                ));
            }
        }
        if let Some(email) = &entry.email {
            if let Some(other) = emails.insert(email.clone(), name.clone()) {
                errors.push(format!(
                    "{path}: \"{name}\" and \"{other}\" share the same email"
                ));
            }
        }
        users.insert(name, entry);
    }
    // Owner (optional): a person of the directory, never another service account.
    for (name, e) in &users {
        if let Some(owner) = &e.owner {
            if users
                .get(owner)
                .is_none_or(|o| o.kind != IdentityKind::User)
            {
                errors.push(format!(
                    "{path}: owner \"{owner}\" of \"{name}\" is not a user of the directory"
                ));
            }
        }
    }
    users
}

fn yes() -> bool {
    true
}

/// Deserialize YAML only after the value tree has rejected duplicate mapping keys at every
/// nesting level. Serde's typed `BTreeMap` visitor otherwise keeps the last value for a duplicate.
fn from_str_strict<T: DeserializeOwned>(text: &str) -> Result<T, yaml_serde::Error> {
    let value: yaml_serde::Value = yaml_serde::from_str(text)?;
    if value_has_tag(&value) || has_anchor_or_alias(text) {
        return Err(yaml_serde::Error::custom(
            "YAML anchors, aliases, and tags are not allowed",
        ));
    }
    yaml_serde::from_str(text)
}

fn secrets_value_has_null(value: &Value) -> bool {
    let Value::Mapping(map) = value else {
        return false;
    };
    map.iter()
        .find(|(k, _)| k.as_str() == Some("secrets"))
        .is_some_and(|(_, v)| contains_null(v))
}
fn contains_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Sequence(xs) => xs.iter().any(contains_null),
        Value::Mapping(m) => m.iter().any(|(k, v)| contains_null(k) || contains_null(v)),
        _ => false,
    }
}

fn value_has_tag(value: &Value) -> bool {
    match value {
        Value::Tagged(_) => true,
        Value::Sequence(items) => items.iter().any(value_has_tag),
        Value::Mapping(items) => items
            .iter()
            .any(|(k, v)| value_has_tag(k) || value_has_tag(v)),
        _ => false,
    }
}

fn has_anchor_or_alias(text: &str) -> bool {
    for line in text.lines() {
        let mut single = false;
        let mut double = false;
        let mut prev = ' ';
        for c in line.chars() {
            match c {
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '#' if !single && !double && (prev == ' ' || prev == '\t') => break,
                '&' | '*' | '!'
                    if !single && !double && matches!(prev, ' ' | '\t' | '[' | ',' | '{') =>
                {
                    return true
                }
                _ => {}
            }
            prev = c;
        }
    }
    false
}

/// Parsing or validation errors, one per problem found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AclErrors(pub Vec<String>);

impl std::fmt::Display for AclErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.join("; "))
    }
}

impl std::error::Error for AclErrors {}

/// Valid login or group name (see `permissions.schema.json`).
pub fn is_valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn valid_file_key(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains(['*', '?', '[', ']'])
        && !matches!(name, ".permissions" | "." | "..")
}

fn scope(
    inherit: bool,
    push_mode: Option<PushMode>,
    history_on_grant: Option<HistoryOnGrant>,
    grants: BTreeMap<String, Role>,
    secrets: BTreeSet<String>,
) -> Scope {
    Scope {
        secrets_ci: secrets,
        inherit,
        push_mode,
        history_on_grant,
        grants,
    }
}

/// `symlinks:` (ADR-029): root `.permissions`, version 2, `forbid` or `intra-facet`. A null or
/// unknown value is an error, never a silent default.
pub(crate) fn parse_symlinks(
    root: bool,
    version: u64,
    value: Option<&Value>,
) -> Result<Option<SymlinkPolicy>, &'static str> {
    let Some(value) = value else {
        return Ok(None);
    };
    if !root {
        return Err(SYMLINKS_ROOT_ONLY);
    }
    if version != 2 {
        return Err("symlinks requires version: 2");
    }
    match value.as_str() {
        Some("forbid") => Ok(Some(SymlinkPolicy::Forbid)),
        Some("intra-facet") => Ok(Some(SymlinkPolicy::IntraFacet)),
        _ => Err("symlinks must be forbid or intra-facet"),
    }
}

/// Refusal of `symlinks:` below the repository root.
pub(crate) const SYMLINKS_ROOT_ONLY: &str =
    "symlinks is only allowed in the root .permissions: it applies to the whole repository";

fn parse_secrets(
    path: &str,
    raw: Option<RawSecrets>,
    errors: &mut Vec<String>,
) -> BTreeSet<String> {
    let Some(raw) = raw else {
        return BTreeSet::new();
    };
    if raw.local.is_some() {
        errors.push(format!("{path}: secrets.local is not supported in V1; only write-only secrets.ci is supported, and secrets.local is reserved for a future OIDC-vault-backed local feature"));
    }
    let Some(names) = raw.ci else {
        return BTreeSet::new();
    };
    if names.len() > 100 {
        errors.push(format!("{path}: secrets.ci allows at most 100 entries"));
    }
    let mut out = BTreeSet::new();
    for name in names {
        if !out.insert(name.clone()) {
            errors.push(format!("{path}: duplicate secrets.ci name \"{name}\""));
        }
        let valid = !name.is_empty()
            && name.len() <= 64
            && name.as_bytes()[0].is_ascii_uppercase()
            && name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        if !valid {
            errors.push(format!(
                "{path}: invalid secrets.ci name \"{name}\" (expected ^[A-Z][A-Z0-9_]{{0,63}}$)"
            ));
        }
        for prefix in ["GITHUB_", "GITFACET_"] {
            if name.starts_with(prefix) {
                errors.push(format!(
                    "{path}: secrets.ci name \"{name}\" uses reserved prefix {prefix}"
                ));
            }
        }
    }
    out
}

/// Parses a `.permissions` file (without verifying that referenced groups exist).
pub fn parse_permissions(path: &str, text: &str) -> Result<PermFile, AclErrors> {
    let value: Value =
        yaml_serde::from_str(text).map_err(|e| AclErrors(vec![format!("{path}: {e}")]))?;
    if has_anchor_or_alias(text) || value_has_tag(&value) || secrets_value_has_null(&value) {
        return Err(AclErrors(vec![format!(
            "{path}: YAML anchors, aliases, tags, and null values are not allowed"
        )]));
    }
    let raw: RawPerm =
        from_str_strict(text).map_err(|e| AclErrors(vec![format!("{path}: {e}")]))?;
    let mut errors = Vec::new();
    if raw.version != 1 && raw.version != 2 {
        errors.push(format!("{path}: invalid version ({})", raw.version));
    }
    let mut files = BTreeMap::new();
    if let Some(raw_files) = raw.files {
        if raw.version != 2 {
            errors.push(format!("{path}: files: requires version: 2"));
        }
        for (name, e) in raw_files {
            if !valid_file_key(&name) {
                errors.push(format!("{path}: invalid files key \"{name}\""));
                continue;
            }
            files.insert(
                name,
                scope(
                    e.inherit,
                    e.push_mode,
                    e.history_on_grant,
                    e.grants,
                    parse_secrets(path, e.secrets, &mut errors),
                ),
            );
        }
    }
    // Read from the raw mapping: serde turns an explicit null into an absent field.
    let symlinks = parse_symlinks(
        path == ".permissions",
        raw.version.into(),
        value.get("symlinks"),
    )
    .unwrap_or_else(|why| {
        errors.push(format!("{path}: {why}"));
        None
    });
    let folder_secrets = parse_secrets(path, raw.secrets, &mut errors);
    if !folder_secrets.is_empty() {
        let dir = permissions_dir(path).unwrap_or("");
        if dir.is_empty() {
            errors.push(format!(
                "{path}: non-empty secrets.ci is forbidden on the root .permissions"
            ));
        }
        if !raw.inherit { /* expected closed folder */
        } else if !dir.is_empty() {
            errors.push(format!(
                "{path}: non-empty secrets.ci requires explicit inherit: false"
            ));
        }
        if raw.grants.contains_key("@all") {
            errors.push(format!(
                "{path}: non-empty secrets.ci cannot be used with grants @all"
            ));
        }
        if !raw.grants.values().any(|r| *r == Role::Admin) && !raw.inherit {
            errors.push(format!("{path}: inherit: false needs at least one admin in this file: repository admins don't see inside"));
        }
    }
    if !errors.is_empty() {
        return Err(AclErrors(errors));
    }
    Ok(PermFile {
        version: raw.version,
        folder: scope(
            raw.inherit,
            raw.push_mode,
            raw.history_on_grant,
            raw.grants,
            folder_secrets,
        ),
        files,
        symlinks,
    })
}

/// Folder carrying a `.permissions` file (`""` for root), or `None` if not a `.permissions` file.
pub fn permissions_dir(path: &str) -> Option<&str> {
    if path == ".permissions" {
        Some("")
    } else {
        path.strip_suffix("/.permissions")
    }
}

pub(crate) fn group_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix(".org/groups/")?;
    let name = name
        .strip_suffix(".yaml")
        .or_else(|| name.strip_suffix(".yml"))?;
    (!name.contains('/')).then_some(name)
}

impl Acl {
    /// Builds an ACL from a commit's files (`(path, content)`).
    /// Paths that are neither `.permissions` nor `.org/` are ignored.
    pub fn from_files<'a>(
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Acl, AclErrors> {
        let mut acl = Acl::default();
        let mut errors = Vec::new();
        let mut legacy = None;
        let mut legacy_seen = false;
        let mut identities = None;
        let mut identities_seen = false;

        for (path, text) in files {
            let recognized = permissions_dir(path).is_some()
                || path == IDENTITIES_PATH
                || path == USERS_PATH
                || group_name(path).is_some();
            if recognized {
                if path == IDENTITIES_PATH {
                    identities_seen = true;
                } else if path == USERS_PATH {
                    legacy_seen = true;
                }
                if text.len() > MAX_RIGHTS_FILE_BYTES as usize {
                    errors.push(format!(
                        "{path}: permission file is {} bytes, limit {MAX_RIGHTS_FILE_BYTES} bytes",
                        text.len()
                    ));
                    continue;
                }
            }
            if let Some(dir) = permissions_dir(path) {
                match parse_permissions(path, text) {
                    Ok(p) => {
                        acl.perms.insert(dir.to_string(), p);
                    }
                    Err(e) => errors.extend(e.0),
                }
            } else if path == IDENTITIES_PATH {
                identities = parse_identities(text, &mut errors);
            } else if path == USERS_PATH {
                legacy = parse_users(text, &mut errors);
            } else if let Some(name) = group_name(path) {
                if name == crate::model::ALL_GROUP {
                    // @all is built-in: a legacy all.yaml is ignored (never a restriction).
                    continue;
                }
                match from_str_strict::<RawGroup>(text) {
                    Ok(g) => {
                        if g.version != 1 {
                            errors.push(format!(
                                "{path}: invalid version ({}) (groups require version: 1)",
                                g.version
                            ));
                            continue;
                        }
                        acl.groups.insert(
                            name.to_string(),
                            g.members.into_iter().collect::<BTreeSet<_>>(),
                        );
                    }
                    Err(e) => errors.push(format!("{path}: {e}")),
                }
            }
        }

        // The directory is required: without it nobody is an admin and no name can be checked.
        // `.org/identities.yaml` replaces `.org/users.yaml`; both at once would be ambiguous.
        let (users, dir_path) = match (identities_seen, legacy_seen) {
            (true, true) => {
                errors.push(format!(
                    "{USERS_PATH}: replaced by {IDENTITIES_PATH}, remove it"
                ));
                (None, IDENTITIES_PATH)
            }
            (true, false) => (identities, IDENTITIES_PATH),
            (false, true) => (legacy, USERS_PATH),
            (false, false) => {
                errors.push(format!("{IDENTITIES_PATH}: missing (required)"));
                (None, IDENTITIES_PATH)
            }
        };
        acl.directory_path = dir_path;
        let directory_read = users.is_some();
        if let Some(users) = users {
            acl.users = users;
        }
        acl.admins = acl.root_admins();

        // Principals: valid syntax and existing groups.
        for (dir, p) in &acl.perms {
            let scopes = std::iter::once(("folder".to_string(), &p.folder))
                .chain(p.files.iter().map(|(n, s)| (format!("files[\"{n}\"]"), s)));
            for (label, s) in scopes {
                for principal in s.grants.keys() {
                    let name = principal.strip_prefix('@').unwrap_or(principal);
                    if !is_valid_name(name) {
                        errors.push(format!("/{dir} {label}: invalid principal \"{principal}\""));
                    } else if principal.starts_with('@')
                        && name != crate::model::ALL_GROUP
                        && !acl.groups.contains_key(name)
                    {
                        errors.push(format!(
                            "/{dir} {label}: non-existent group \"{principal}\""
                        ));
                    }
                }
            }
        }

        // Every person named in the rules must be declared in the directory: a typo is refused
        // at push instead of opening a free name.
        if directory_read {
            let mut named: BTreeSet<(String, String)> = BTreeSet::new();
            for (g, members) in &acl.groups {
                for m in members {
                    named.insert((format!(".org/groups/{g}.yaml"), m.clone()));
                }
            }
            for (dir, p) in &acl.perms {
                let scopes = std::iter::once(&p.folder).chain(p.files.values());
                for s in scopes {
                    for principal in s.grants.keys().filter(|k| !k.starts_with('@')) {
                        named.insert((format!("/{dir}"), principal.clone()));
                    }
                }
            }
            // The legacy directory has no service accounts: `agent-…` names stay free there.
            let legacy = dir_path == USERS_PATH;
            for (place, name) in named {
                let exempt = legacy && name.starts_with(SERVICE_PREFIX);
                if !exempt && !acl.users.contains_key(&name) {
                    errors.push(format!("{place}: \"{name}\" missing from {dir_path}"));
                }
            }
            // A service account never administers a folder (neither directly nor through a named
            // group; `@all` caps services at `write` during resolution).
            for (dir, p) in &acl.perms {
                for s in std::iter::once(&p.folder).chain(p.files.values()) {
                    for (principal, role) in &s.grants {
                        if *role != Role::Admin {
                            continue;
                        }
                        if acl.is_service(principal) {
                            errors.push(format!(
                                "/{dir}: service account \"{principal}\" cannot have admin"
                            ));
                        } else if let Some(group) =
                            principal.strip_prefix('@').filter(|g| *g != ALL_GROUP)
                        {
                            if let Some(members) = acl.groups.get(group) {
                                for m in members.iter().filter(|m| acl.is_service(m)) {
                                    errors.push(format!(
                                        "/{dir}: service account \"{m}\" in group \"{principal}\" cannot have admin"
                                    ));
                                }
                            }
                        }
                    }
                }
                // The file alone cannot tell: the admin may be a legacy `agent-…` name or a group
                // without any person.
                if !p.folder.secrets_ci.is_empty() && acl.scope_admins(&p.folder).is_empty() {
                    errors.push(format!(
                        "/{dir}: non-empty secrets.ci requires an admin who is a declared person"
                    ));
                }
            }
        }

        if errors.is_empty() {
            Ok(acl)
        } else {
            Err(AclErrors(errors))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symlinks_field_is_root_only_and_fail_closed() {
        let parse = |path: &str, text: &str| parse_permissions(path, text).map(|p| p.symlinks);
        assert_eq!(parse(".permissions", "version: 2\n"), Ok(None));
        for (value, policy) in [
            ("forbid", SymlinkPolicy::Forbid),
            ("intra-facet", SymlinkPolicy::IntraFacet),
        ] {
            let text = format!("version: 2\nsymlinks: {value}\n");
            assert_eq!(parse(".permissions", &text), Ok(Some(policy)));
            let nested = parse("dev/.permissions", &text).unwrap_err().0;
            assert_eq!(nested.len(), 1);
            assert!(nested[0].starts_with("dev/.permissions: symlinks is only allowed in the root"));
        }
        for text in [
            "version: 2\nsymlinks:\n",
            "version: 2\nsymlinks: null\n",
            "version: 2\nsymlinks: Intra-Facet\n",
            "version: 2\nsymlinks: true\n",
            "version: 2\nsymlinks: [intra-facet]\n",
            "version: 1\nsymlinks: intra-facet\n",
            "version: 2\nsymlinks: forbid\nsymlinks: intra-facet\n",
            "version: 2\nfiles:\n  a:\n    symlinks: intra-facet\n",
        ] {
            assert!(parse(".permissions", text).is_err(), "{text:?}");
        }
        assert_eq!(Acl::default().symlink_policy(), SymlinkPolicy::Forbid);
    }

    #[test]
    fn group_version_must_match_push_policy() {
        for version in [0, 2] {
            let group = format!("version: {version}\nmembers: [alice]\n");
            let err = Acl::from_files([
                (USERS_PATH, "version: 2\nusers:\n  alice: {sub: alice}\n"),
                (".org/groups/dev.yaml", group.as_str()),
            ])
            .expect_err("unsupported group version");
            assert_eq!(
                err.to_string(),
                format!(
                    ".org/groups/dev.yaml: invalid version ({version}) (groups require version: 1)"
                )
            );
        }
    }

    #[test]
    fn duplicate_yaml_keys_are_rejected_with_a_parse_error() {
        let error = parse_permissions(
            ".permissions",
            "version: 2\nversion: 2\ngrants:\n  alice: admin\n",
        )
        .expect_err("duplicate keys must not be accepted");
        assert!(error.to_string().contains("duplicate"), "{error}");

        let error = parse_permissions(
            ".permissions",
            "version: 2\ngrants:\n  alice: read\n  alice: admin\n",
        )
        .expect_err("duplicate mapping keys must not be accepted");
        assert!(error.to_string().contains("duplicate"), "{error}");

        let error = Acl::from_files([
            (
                ".org/users.yaml",
                "version: 2\nusers:\n  alice:\n    sub: one\n    sub: two\n",
            ),
            (".permissions", "version: 2\ngrants:\n  alice: admin\n"),
        ])
        .expect_err("duplicate nested keys must not be accepted");
        assert!(error.to_string().contains("duplicate"), "{error}");
    }

    #[test]
    fn groups_accept_only_version_one() {
        let identities = "version: 3\nidentities:\n  alice:\n    sub: alice\n";
        let root = "version: 2\ngrants:\n  alice: admin\n";
        for version in [0, 2, 255] {
            let group = format!("version: {version}\nmembers: [alice]\n");
            let error = Acl::from_files([
                (IDENTITIES_PATH, identities),
                (".permissions", root),
                (".org/groups/eng.yaml", group.as_str()),
            ])
            .expect_err("unsupported group versions must fail closed");
            assert!(error.to_string().contains("groups require version: 1"));
        }
    }

    #[test]
    fn permission_files_are_limited_at_read_time() {
        let directory = "version: 2\nusers:\n  alice:\n    sub: alice\n";
        let root = "version: 2\ngrants:\n  alice: admin\n";
        assert!(Acl::from_files([(".org/users.yaml", directory), (".permissions", root)]).is_ok());
        let oversized = format!("{root}{}", "x".repeat(MAX_RIGHTS_FILE_BYTES as usize));
        let error = Acl::from_files([
            (".org/users.yaml", directory),
            (".permissions", oversized.as_str()),
        ])
        .expect_err("oversized policy must be refused");
        assert!(error.to_string().contains("limit 65536 bytes"));

        fn pad(mut text: String) -> String {
            let target = MAX_RIGHTS_FILE_BYTES as usize;
            if text.len() < target {
                text.push_str(&format!("#{}\n", "x".repeat(target - text.len() - 2)));
            }
            assert_eq!(text.len(), target);
            text
        }
        let directory_exact = pad(directory.to_string());
        let root_exact = pad(root.to_string());
        let group_exact = pad("version: 1\nmembers: []\n".to_string());
        let all_exact = pad("# legacy built-in\n".to_string());
        assert!(Acl::from_files([
            (".org/users.yaml", directory_exact.as_str()),
            (".permissions", root_exact.as_str()),
            (".org/groups/dev.yaml", group_exact.as_str()),
            (".org/groups/all.yaml", all_exact.as_str()),
        ])
        .is_ok());
        for path in [
            ".permissions",
            ".org/users.yaml",
            ".org/groups/dev.yaml",
            ".org/groups/all.yaml",
        ] {
            let text = match path {
                ".permissions" => root_exact.clone(),
                ".org/users.yaml" => directory_exact.clone(),
                _ => group_exact.clone(),
            } + "x";
            let result = Acl::from_files([
                (".org/users.yaml", directory),
                (path, text.as_str()),
                (".permissions", root),
            ]);
            assert!(result.is_err(), "{path} over the limit must fail");
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("limit 65536 bytes"));
        }
    }
}

#[cfg(test)]
mod ci_secret_tests {
    use super::*;

    #[test]
    fn ci_secret_names_are_sorted_and_legacy_files_remain_valid() {
        let p = parse_permissions(
            "app/.permissions",
            "version: 2\ninherit: false\ngrants: {alice: admin}\nsecrets:\n  ci: [ZED, ALPHA]\n",
        )
        .unwrap();
        assert_eq!(
            p.folder.secrets_ci.iter().cloned().collect::<Vec<_>>(),
            ["ALPHA", "ZED"]
        );
        assert!(parse_permissions(".permissions", "version: 2\ngrants: {alice: admin}\n").is_ok());
    }

    #[test]
    fn ci_secrets_require_a_declared_human_admin() {
        let v3 = "version: 3\nidentities:\n  alice:\n    sub: alice\n  agent-ci:\n    type: service\n    sub: ci\n";
        let legacy = "version: 2\nusers:\n  alice:\n    sub: alice\n";
        let load = |path, directory, grants: &str, members: &str, secrets: &str| {
            let app = format!("version: 2\ninherit: false\ngrants: {{{grants}}}\n{secrets}");
            let group = format!("version: 1\nmembers: [{members}]\n");
            Acl::from_files([
                (path, directory),
                (".permissions", "version: 2\ngrants: {alice: admin}\n"),
                (".org/groups/ops.yaml", group.as_str()),
                ("app/.permissions", app.as_str()),
            ])
        };
        let secrets = "secrets: {ci: [TOKEN]}\n";
        for (path, directory) in [(IDENTITIES_PATH, v3), (USERS_PATH, legacy)] {
            for (grants, members) in [
                ("agent-ci: admin", "alice"),
                ("'@ops': admin", ""),
                ("'@ops': admin", "agent-ci"),
                ("agent-ci: admin, alice: write", "alice"),
            ] {
                let error = load(path, directory, grants, members, secrets).unwrap_err();
                assert!(
                    error.to_string().contains("/app: non-empty secrets.ci"),
                    "{path} {grants}: {error}"
                );
            }
            for (grants, members) in [("alice: admin", ""), ("'@ops': admin", "alice")] {
                assert!(load(path, directory, grants, members, secrets).is_ok());
            }
        }
        // Folders without secrets keep their previous behavior.
        assert!(load(USERS_PATH, legacy, "agent-ci: admin", "", "").is_ok());
        assert!(load(IDENTITIES_PATH, v3, "'@ops': admin", "", "").is_ok());
    }

    #[test]
    fn ci_secret_reserved_local_duplicate_and_isolation_rules_are_rejected() {
        for text in [
            "version: 2\nsecrets: {ci: [GITHUB_TOKEN]}\n",
            "version: 2\nsecrets: {local: {vault: x}}\n",
            "version: 2\nsecrets: {ci: [TOKEN, TOKEN]}\n",
            "version: 2\nsecrets: {ci: [TOKEN]}\n",
        ] {
            assert!(parse_permissions(".permissions", text).is_err());
        }
        assert!(
            parse_permissions("app/.permissions", "version: 2\nsecrets: {ci: [TOKEN]}\n").is_err()
        );
    }
}
