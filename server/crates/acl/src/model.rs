//! Access rule model (docs/permissions-spec.md).

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

/// Built-in group: every authenticated directory identity. `.org/groups/all.yaml` is ignored on read
/// (backwards compatibility) and rejected on push.
pub const ALL_GROUP: &str = "all";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Read,
    Write,
    Admin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PushMode {
    Direct,
    Pr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryOnGrant {
    None,
    Full,
}

/// What the repository does with symbolic links (ADR-029). Declared by the root `.permissions`
/// only; an absent field means [`SymlinkPolicy::Forbid`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymlinkPolicy {
    /// No symbolic link is accepted, projected or read.
    #[default]
    Forbid,
    /// Relative links whose whole chain stays readable by every reader of the link.
    IntraFacet,
}

/// A scope: the whole folder, or a `files.<name>` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Write-only CI secret names declared for this scope.
    pub secrets_ci: BTreeSet<String>,
    pub inherit: bool,
    pub push_mode: Option<PushMode>,
    pub history_on_grant: Option<HistoryOnGrant>,
    /// Principal (`login` or `@group`) → role.
    pub grants: BTreeMap<String, Role>,
}

/// A parsed `.permissions` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermFile {
    pub version: u8,
    pub folder: Scope,
    /// Direct child file name → override.
    pub files: BTreeMap<String, Scope>,
    /// `symlinks:`, accepted in the root file only.
    pub symlinks: Option<SymlinkPolicy>,
}

/// All rules for a commit: `.org/` + every `**/.permissions`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Acl {
    /// Repository admins: the people granted `admin` in the root `.permissions` (by name, group or
    /// `@all`; never a service account). Computed by `Acl::from_files`. They alone change `.org/`.
    pub admins: BTreeSet<String>,
    /// Group name (without `@`) → members.
    pub groups: BTreeMap<String, BTreeSet<String>>,
    /// Folder (`""` = root, without trailing `/`) → rules.
    pub perms: BTreeMap<String, PermFile>,
    /// Directory (required): name → identity at the provider, users and service accounts.
    /// Read from `.org/identities.yaml`, or from the legacy `.org/users.yaml`.
    pub users: BTreeMap<String, UserEntry>,
    /// Path of the directory this state was read from (`""` when there is none).
    pub directory_path: &'static str,
}

impl Acl {
    /// Symbolic link policy of the repository, read from the root `.permissions` only.
    pub fn symlink_policy(&self) -> SymlinkPolicy {
        self.perms
            .get("")
            .and_then(|root| root.symlinks)
            .unwrap_or_default()
    }

    /// Whether two ACLs differ in any visibility or authorization rule. CI declaration names are
    /// deliberately excluded so a names-only edit cannot create a facet visibility period.
    pub fn visibility_eq(&self, other: &Self) -> bool {
        let mut left = self.clone();
        let mut right = other.clone();
        for p in left.perms.values_mut() {
            p.folder.secrets_ci.clear();
            for scope in p.files.values_mut() {
                scope.secrets_ci.clear();
            }
        }
        for p in right.perms.values_mut() {
            p.folder.secrets_ci.clear();
            for scope in p.files.values_mut() {
                scope.secrets_ci.clear();
            }
        }
        left == right
    }
}

/// Kind of directory entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IdentityKind {
    /// A person, signed in through the identity provider.
    #[default]
    User,
    /// A service account (`agent-…`): a machine identity, optionally owned by a person. Service
    /// accounts can use the same grants, groups, and built-in `@all` group as people, but never
    /// hold `admin`.
    Service,
}

/// An entry of the directory. The identity key is the (`iss`, `sub`) pair; email is only used
/// for initial linking of a person while `sub` is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserEntry {
    /// Person or service account.
    pub kind: IdentityKind,
    /// Service account: the person accountable for it (a user entry of the directory), if any.
    pub owner: Option<String>,
    /// Legacy `admin: true` flag: still accepted, grants nothing (repository admins come from the
    /// root `.permissions`).
    pub admin: bool,
    /// OIDC issuer. Absent: any issuer accepted by the gateway.
    pub iss: Option<String>,
    /// `sub` claim at the issuer.
    pub sub: Option<String>,
    /// Verified email (lowercased), for pending binding.
    pub email: Option<String>,
}
