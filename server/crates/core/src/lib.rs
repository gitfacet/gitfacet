//! git-acl core (`gitacl-core`): module types and interfaces, per-repository rule cache
//! ([`AclStore`]), repository path validation ([`RepoPath`]), isolated `git`
//! invocation ([`gitcmd`]), and secret
//! values ([`secret::Secret`]).
//!
//! Depends on no module, neither `axum` nor `jsonwebtoken` (plan §2.1).

pub mod acl_store;
pub mod facet_types;
pub mod fsutil;
pub mod gitcmd;
pub mod observe;
pub mod replay_check;
pub mod secret;
pub mod traits;
pub mod types;

pub use acl_store::source_error;
pub use acl_store::{
    is_commit_id, pair_renames, AclStore, Bounded, CommitRenames, Limits, RightsLogEntry,
    RulesError, ViewError,
};
pub use facet_types::{
    Checkpoint, EngineError, EngineHealth, FacetBlob, FacetKey, FacetPeriods, FacetTree,
    FacetTreeEntry, FanoutOutcome, FanoutRequest, FanoutTarget, FreshnessDecision,
    FreshnessRequest, MainSync, NeverServeReason, ObjectFormat, Oid, PeriodRule, ProjectOutcome,
    ProjectRequest, ProjectionMode, RemoteTag, ReplayCommitInput, ReplayOutcome, ReplayRequest,
    Sha256,
};
pub use fsutil::{
    current_uid, private_dir, valid_branch, valid_push_branch_name, MAX_BRANCH_NAME_BYTES,
};
pub use replay_check::{
    eligible as replay_check_eligible, validate_paths, ReplayCheckError, ReplayCheckInput,
    MAX_REPLAY_CHECK_BODY, MAX_REPLAY_CHECK_PATHS,
};
pub use secret::{log_id, loggable, mask_credentials, Secret};
pub use traits::{FacetStore, IdentityProvider, PolicyStore, TenantResolver, UpstreamBackend};
pub use types::{
    is_external_subject, is_person_id, parse_git_path, person_id_from_email_local, valid_tenant_id,
    AuthenticatedIdentity, BranchSnapshot, CiTokenScope, InvalidPolicyFile,
    ProtectedResourceMetadata, RepoKey, RepoPath, RepoSession, RequestTarget, Resolution,
    TenantContext, TenantError, UpstreamAccess, UpstreamDenied, Verdict, FALLBACK_PERSON_ID,
};
