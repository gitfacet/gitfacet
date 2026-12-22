//! Domain types shared by the native facet engine and gateway.

use std::fmt;

use crate::types::RepoKey;

/// Git object hash format used by a repository.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

/// A SHA-1 Git object ID.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Oid(pub [u8; 20]);

impl Oid {
    pub const ZERO: Self = Self([0; 20]);

    pub fn from_hex(value: &str) -> Result<Self, String> {
        let bytes = decode_hex(value, 20)?;
        let mut out = [0; 20];
        out.copy_from_slice(&bytes);
        Ok(Self(out))
    }

    pub fn to_hex(&self) -> String {
        // Keep the fixed-width encoder shared with fan-out mapping proofs.
        String::from_utf8(self.hex_digits().to_vec()).expect("hex digits are ASCII")
    }

    pub fn hex_digits(&self) -> [u8; 40] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0; 40];
        for (i, byte) in self.0.iter().enumerate() {
            out[2 * i] = HEX[(byte >> 4) as usize];
            out[2 * i + 1] = HEX[(byte & 0x0f) as usize];
        }
        out
    }

    pub fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }

    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl fmt::Display for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Oid").field(&self.to_hex()).finish()
    }
}

/// One `refs/tags/<name>` ref as listed by the upstream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteTag {
    pub name: String,
    pub oid: Oid,
    /// Object an annotated tag finally points at. `None` for a lightweight tag.
    pub peeled: Option<Oid>,
}

impl RemoteTag {
    pub fn target(&self) -> Oid {
        self.peeled.unwrap_or(self.oid)
    }
}

/// A SHA-256 value used for canonical period and filter identities.
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Sha256(pub [u8; 32]);

impl Sha256 {
    pub fn from_hex(value: &str) -> Result<Self, String> {
        let bytes = decode_hex(value, 32)?;
        let mut out = [0; 32];
        out.copy_from_slice(&bytes);
        Ok(Self(out))
    }

    pub fn to_hex(&self) -> String {
        encode_hex(&self.0)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Sha256").field(&self.to_hex()).finish()
    }
}

fn decode_hex(value: &str, bytes: usize) -> Result<Vec<u8>, String> {
    if value.len() != bytes * 2 {
        return Err(format!("expected {} hexadecimal characters", bytes * 2));
    }
    let mut out = Vec::with_capacity(bytes);
    let chars: Vec<_> = value.as_bytes().chunks(2).collect();
    for pair in chars {
        let high =
            hex_value(pair[0]).ok_or_else(|| format!("invalid hexadecimal byte in {value:?}"))?;
        let low =
            hex_value(pair[1]).ok_or_else(|| format!("invalid hexadecimal byte in {value:?}"))?;
        out.push((high << 4) | low);
    }
    Ok(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct FacetKey {
    pub repo: RepoKey,
    pub filter_hash: Sha256,
}

/// A path physically present in a materialized facet commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetTreeEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    pub sha: Option<Oid>,
}

/// A complete tree walk rooted at one facet commit.
#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct FacetTree {
    pub entries: Vec<FacetTreeEntry>,
}

/// Blob bytes proven to be reachable at a path in a facet commit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetBlob {
    pub sha: Oid,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeriodRule {
    pub rule_id: Sha256,
    pub start_main: Option<Oid>,
    pub include_dirs: Vec<String>,
    pub include_files: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub history_no_splice: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FacetPeriods {
    pub rules: Vec<PeriodRule>,
    pub canonical_blob: Vec<u8>,
    pub canonical_blob_oid: Oid,
    pub filter_hash: Sha256,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub last_upstream: Oid,
    pub facet_tip: Option<Oid>,
    pub periods_blob_oid: Oid,
    pub periods_hash: Sha256,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionMode {
    Incremental,
    Rebuild,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectRequest {
    pub key: FacetKey,
    pub branch: String,
    pub target_head: Oid,
    pub periods: FacetPeriods,
    pub checkpoint: Option<Checkpoint>,
    pub mode: ProjectionMode,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectOutcome {
    pub facet_tip: Option<Oid>,
    pub upstream_tip: Oid,
    pub changed: bool,
    pub rebuilt: bool,
    pub is_empty: bool,
    pub f2m: Vec<(Oid, Oid)>,
    pub m2f: Vec<(Oid, Oid)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MainSync {
    pub branch: String,
    pub head: Oid,
    pub updated: bool,
    pub removed_branches: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FreshnessRequest {
    pub key: FacetKey,
    pub branch: String,
    pub remote_head: Oid,
    pub periods: FacetPeriods,
    pub allow_content_lag: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FreshnessDecision {
    ServeNow {
        facet_tip: Option<Oid>,
        upstream_tip: Oid,
    },
    UpdateFirst {
        previous_tip: Option<Oid>,
        checkpoint: Option<Checkpoint>,
    },
    NeverServe {
        reason: NeverServeReason,
        requires_rebuild: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NeverServeReason {
    Revoked,
    RetainedMove,
    InvalidRules,
    CorruptMetadata,
    MissingNamespace,
    FenceArmed,
    BudgetExceeded,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayCommitInput {
    pub upstream_commit: Oid,
    pub tree: Oid,
    pub parents: Vec<Oid>,
    pub message: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayRequest {
    pub key: FacetKey,
    pub branch: String,
    pub target_head: Oid,
    pub commits: Vec<ReplayCommitInput>,
    pub periods: FacetPeriods,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayOutcome {
    pub upstream_commit: Oid,
    pub expected_facet_tip: Oid,
    pub projected_facet_tip: Option<Oid>,
    pub view_differs: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FanoutTarget {
    /// Complete policy at the new head. Policy changes must bypass path selection.
    pub periods: Option<FacetPeriods>,
    pub key: FacetKey,
    pub branch: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FanoutRequest {
    pub upstream_head: Oid,
    pub targets: Vec<FanoutTarget>,
}

#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct FanoutOutcome {
    pub updated: usize,
    pub failed: Vec<FacetKey>,
}

#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct EngineHealth {
    pub ready: bool,
    pub main_bytes: u64,
    pub facets_bytes: u64,
    pub staging_bytes: u64,
    pub available_bytes: u64,
    pub queue_depth: usize,
    pub active_readers: usize,
    pub fenced_facets: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EngineError {
    Unavailable,
    /// The repository is still being read and must be purged on a retry.
    Busy,
    BudgetExceeded,
    InvalidRules,
    CorruptMetadata,
    ConcurrentConflict,
    Internal,
    UpstreamDenied(u16),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("facet engine unavailable"),
            Self::Busy => f.write_str("facet engine busy"),
            Self::BudgetExceeded => f.write_str("facet engine budget exceeded"),
            Self::InvalidRules => f.write_str("facet rules are invalid"),
            Self::CorruptMetadata => f.write_str("facet metadata is corrupt"),
            Self::ConcurrentConflict => f.write_str("concurrent facet update conflict"),
            Self::Internal => f.write_str("internal facet engine error"),
            Self::UpstreamDenied(code) => write!(f, "upstream denied access ({code})"),
        }
    }
}

impl std::error::Error for EngineError {}
