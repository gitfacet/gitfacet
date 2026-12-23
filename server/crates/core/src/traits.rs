//! Module interfaces (plan §2.2). Methods return `impl Future + Send`, with no trait objects:
//! wiring is done via generics.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Result};

use crate::acl_store::{CommitRenames, RightsLogEntry};
use crate::facet_types::{
    EngineError, EngineHealth, FacetBlob, FacetKey, FacetPeriods, FacetTree, FanoutOutcome,
    FanoutRequest, FreshnessDecision, FreshnessRequest, Oid, ProjectOutcome, ProjectRequest,
    RemoteTag, ReplayOutcome, ReplayRequest,
};
use crate::types::{
    AuthenticatedIdentity, BranchSnapshot, ProtectedResourceMetadata, RepoSession, RequestTarget,
    Resolution, TenantContext, TenantError, UpstreamAccess, Verdict,
};

pub trait IdentityProvider: Send + Sync {
    /// Name written to logs (`dev`, `oidc`).
    fn name(&self) -> &'static str;
    /// Single question asked: who made this request?
    fn identify(&self, basic_user: &str, secret: &str) -> impl Future<Output = Verdict> + Send;
    /// Used by `/ready` (public keys loaded, etc.).
    fn is_ready(&self) -> impl Future<Output = bool> + Send;
    /// `public_origin`: public origin of the gateway. `None` → 404 (`dev` case).
    fn discovery(&self, public_origin: &str) -> Option<ProtectedResourceMetadata>;
}

pub trait TenantResolver: Send + Sync {
    /// Name written to logs (`single`, `saas`).
    fn name(&self) -> &'static str;
    /// Called AFTER authentication. Returns the repository and upstream access, or `Unknown`
    /// if the repo does not exist or this identity has no access to it (indistinguishable).
    fn resolve(
        &self,
        target: &RequestTarget<'_>,
        identity: &AuthenticatedIdentity,
    ) -> impl Future<Output = Result<Resolution, TenantError>> + Send;
    /// Upstream refused access (401 or 403) with the supplied credentials: evict cached token.
    fn upstream_denied(&self, tenant: &TenantContext) -> impl Future<Output = ()> + Send;
    /// For `/ready`. `Ok(Some(r))`: fixed repo to probe (single-tenant). `Ok(None)`: no fixed
    /// repo, the tenant source responds (SaaS).
    fn probe(&self) -> impl Future<Output = Result<Option<Resolution>, TenantError>> + Send;

    /// Forward a bounded request to an optional native review service. Single-tenant
    /// gateways without a control plane do not expose this capability.
    fn pull_request(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        _body: &[u8],
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TenantError>> + Send {
        async { Err(TenantError::Unknown) }
    }

    /// Forward a bounded CI secret request to the control plane.
    fn secret_request(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        _body: &[u8],
    ) -> impl Future<Output = Result<(u16, Vec<u8>), TenantError>> + Send {
        async { Err(TenantError::Unknown) }
    }

    /// Record immutable branch pusher provenance before an upstream branch write.
    fn record_branch_pushers(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        _commits: &[String],
        _person: &str,
    ) -> impl Future<Output = Result<Vec<String>, TenantError>> + Send {
        async { Ok(Vec::new()) }
    }

    /// Best-effort removal of provenance inserted for a push that was explicitly refused.
    fn rollback_branch_pushers(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        _commits: &[String],
        _person: &str,
    ) -> impl Future<Output = Result<(), TenantError>> + Send {
        async { Ok(()) }
    }

    /// Notify the control plane after a committed push.
    fn notify_ci_push(
        &self,
        _tenant: &TenantContext,
        _identity: &AuthenticatedIdentity,
        _body: &[u8],
    ) -> impl Future<Output = Result<(), TenantError>> + Send {
        async { Ok(()) }
    }

    /// Evict control-plane membership and upstream-token state for one repository.
    fn purge_repo(
        &self,
        _tenant_id: &str,
        _repo: &str,
    ) -> impl Future<Output = Result<(), String>> + Send {
        async { Ok(()) }
    }

    /// Evict all control-plane state for one workspace.
    fn purge_tenant(&self, _tenant_id: &str) -> impl Future<Output = Result<(), String>> + Send {
        async { Ok(()) }
    }
}

pub trait UpstreamBackend: Send + Sync {
    /// `github`, `local-git`.
    fn kind(&self) -> &'static str;
    fn access(&self, tenant: &TenantContext)
        -> impl Future<Output = Result<UpstreamAccess>> + Send;
}

/// Native materialized-facet storage boundary.
///
/// Methods intentionally return `impl Future + Send` so implementations can remain generic and
/// the core crate does not need an async-trait allocation or runtime dependency.
pub trait FacetStore: Send + Sync {
    fn main_repo_path(
        &self,
        repo: &crate::types::RepoKey,
    ) -> impl Future<Output = Result<PathBuf, EngineError>> + Send;

    fn facets_repo_path(
        &self,
        repo: &crate::types::RepoKey,
    ) -> impl Future<Output = Result<PathBuf, EngineError>> + Send;

    fn acquire_reader_guard(
        &self,
        repo: &crate::types::RepoKey,
    ) -> impl Future<Output = Result<Arc<dyn Send + Sync>, EngineError>> + Send;

    /// Walk a materialized facet commit. The returned paths are all physically reachable from
    /// `facet_commit`, and never come from the upstream repository.
    fn read_tree(
        &self,
        repo: &crate::types::RepoKey,
        facet_commit: Oid,
    ) -> impl Future<Output = Result<FacetTree, EngineError>> + Send;

    /// Return whether the facet commit root tree contains at least one entry.
    /// Implementations should inspect only the root tree and avoid a recursive walk.
    fn has_root_entries(
        &self,
        repo: &crate::types::RepoKey,
        facet_commit: Oid,
    ) -> impl Future<Output = Result<bool, EngineError>> + Send {
        async move {
            self.read_tree(repo, facet_commit)
                .await
                .map(|tree| !tree.entries.is_empty())
        }
    }

    /// Read a blob only after proving that `path` resolves to that blob in `facet_commit`.
    fn read_blob(
        &self,
        repo: &crate::types::RepoKey,
        facet_commit: Oid,
        path: &str,
    ) -> impl Future<Output = Result<Option<FacetBlob>, EngineError>> + Send;

    fn read_f2m(
        &self,
        key: &FacetKey,
        facet_commit: Oid,
    ) -> impl Future<Output = Result<Option<Oid>, EngineError>> + Send;

    /// Report damage met while reading the repository's facets by path: their metadata is checked
    /// again before the next request is served.
    fn recheck_facets(&self, _repo: &crate::types::RepoKey) {}

    /// Registered facet namespaces for one repository. Readers use this list when a policy
    /// change requires fencing every previously materialized identity view.
    fn registered_facets(
        &self,
        _repo: &crate::types::RepoKey,
    ) -> impl Future<Output = Result<Vec<(FacetKey, String)>, EngineError>> + Send {
        async { Ok(Vec::new()) }
    }

    fn main_head(
        &self,
        repo: &crate::types::RepoKey,
        branch: &str,
    ) -> impl Future<Output = Result<Oid, EngineError>> + Send;

    fn facet_ref(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl Future<Output = Result<Option<Oid>, EngineError>> + Send;

    fn project_facet(
        &self,
        request: ProjectRequest,
    ) -> impl Future<Output = Result<ProjectOutcome, EngineError>> + Send;

    fn freshness(
        &self,
        request: FreshnessRequest,
    ) -> impl Future<Output = Result<FreshnessDecision, EngineError>> + Send;

    fn replay_onto_head(
        &self,
        request: ReplayRequest,
    ) -> impl Future<Output = Result<ReplayOutcome, EngineError>> + Send;

    fn publish_push_and_fanout(
        &self,
        request: FanoutRequest,
    ) -> impl Future<Output = Result<FanoutOutcome, EngineError>> + Send;

    fn arm_revocation_fence(
        &self,
        key: &FacetKey,
    ) -> impl Future<Output = Result<(), EngineError>> + Send;

    fn clear_revocation_fence(
        &self,
        key: &FacetKey,
    ) -> impl Future<Output = Result<(), EngineError>> + Send;

    /// Arm a revocation fence scoped to one facet identity and branch head.
    fn arm_branch_revocation_fence(
        &self,
        key: &FacetKey,
        branch: &str,
        revoked_at: Oid,
    ) -> impl Future<Output = Result<(), EngineError>> + Send;

    /// Clear a branch-head revocation fence after the identity is materialized again.
    fn clear_branch_revocation_fence(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl Future<Output = Result<(), EngineError>> + Send;

    /// Remove one branch from a materialized facet namespace.
    fn prune_facet_branch(
        &self,
        key: &FacetKey,
        branch: &str,
    ) -> impl Future<Output = Result<(), EngineError>> + Send;

    fn health(&self) -> impl Future<Output = Result<EngineHealth, EngineError>> + Send;

    /// Evict one repository from disk and every engine cache.
    fn purge_repo(
        &self,
        _tenant_id: &str,
        _repo: &str,
    ) -> impl Future<Output = Result<(), EngineError>> + Send {
        async { Ok(()) }
    }

    /// Evict one workspace from disk and every engine cache.
    fn purge_tenant(
        &self,
        _tenant_id: &str,
    ) -> impl Future<Output = Result<(), EngineError>> + Send {
        async { Ok(()) }
    }
}

/// Rules source (formerly `RulesSource`), taking the repository session as its first parameter.
/// The optional reference-aware methods have default implementations (for mock test sources).
pub trait PolicyStore: Send + Sync {
    /// Evict policy-source state for one repository.
    fn purge_repo(
        &self,
        _tenant_id: &str,
        _repo: &str,
    ) -> impl Future<Output = Result<(), String>> + Send {
        async { Ok(()) }
    }

    /// Evict policy-source state for one workspace.
    fn purge_tenant(&self, _tenant_id: &str) -> impl Future<Output = Result<(), String>> + Send {
        async { Ok(()) }
    }

    fn branches(&self, s: &RepoSession) -> impl Future<Output = Result<BranchSnapshot>> + Send {
        async move {
            let head = self.head(s).await?;
            let mut heads = BTreeMap::new();
            heads.insert(s.tenant.default_branch().to_string(), head);
            Ok(BranchSnapshot { heads })
        }
    }

    fn branches_locked(
        &self,
        s: &RepoSession,
    ) -> impl Future<Output = Result<BranchSnapshot>> + Send {
        self.branches(s)
    }

    fn branches_only(
        &self,
        s: &RepoSession,
    ) -> impl Future<Output = Result<BranchSnapshot>> + Send {
        self.branches(s)
    }

    /// Every upstream tag, read live without fetching objects. Sources without tags list none.
    fn tags(&self, _s: &RepoSession) -> impl Future<Output = Result<Vec<RemoteTag>>> + Send {
        async { Ok(Vec::new()) }
    }

    /// Fetch annotated tag objects into the local reference repository. `listed` holds every
    /// annotated tag object the upstream still lists; the others may be dropped.
    fn fetch_tag_objects(
        &self,
        _s: &RepoSession,
        _wanted: &[Oid],
        _listed: &BTreeSet<Oid>,
    ) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }

    /// Head check for a caller that already owns the repository write lock. Reference-backed
    /// sources avoid taking that same lock again while fetching the checked delta.
    fn head_locked(&self, s: &RepoSession) -> impl Future<Output = Result<String>> + Send {
        self.head(s)
    }

    /// Reads the upstream branch head without acquiring the local fetch lock or fetching objects.
    /// Used by push read-back so a concurrent slow reader fetch cannot exhaust `READ_BACK_BUDGET`.
    fn head_only(&self, s: &RepoSession) -> impl Future<Output = Result<String>> + Send {
        self.head_locked(s)
    }

    /// Tries to fetch `remote_head` into the local reference repository without waiting on a held
    /// fetch lock. Returns `Ok(None)` immediately when the fetch lock is contended.
    fn try_sync_head(
        &self,
        _s: &RepoSession,
        remote_head: &str,
        _cause: &'static str,
    ) -> impl Future<Output = Result<Option<String>>> + Send {
        let head = remote_head.to_string();
        async move { Ok(Some(head)) }
    }

    /// Synchronizes the local reference repository to at least `remote_head`, waiting up to
    /// `rules_fail` on the fetch lock.
    fn sync_head(
        &self,
        _s: &RepoSession,
        remote_head: &str,
        _cause: &'static str,
    ) -> impl Future<Output = Result<String>> + Send {
        let head = remote_head.to_string();
        async move { Ok(head) }
    }

    /// Shared per-repository write lock. Reference-backed sources return the FIFO lock that
    /// serializes pushes and maintenance without blocking concurrent reader fetches. Sources
    /// without a local repository get a private lock.
    fn push_lock(&self, _s: &RepoSession) -> Arc<tokio::sync::Mutex<()>> {
        Arc::new(tokio::sync::Mutex::new(()))
    }

    /// Local reference repository path, when this source has one. Push replay uses it only as an
    /// object alternate and never exposes the path to clients.
    fn reference_path(&self, _s: &RepoSession) -> Option<PathBuf> {
        None
    }

    /// Direct upstream URL used for the one conditional write and read-back checks.
    fn upstream_url(&self, _s: &RepoSession) -> Option<String> {
        None
    }

    /// Original commit SHA (40 hex chars) at the tip of the served branch.
    fn head(&self, s: &RepoSession) -> impl Future<Output = Result<String>> + Send;

    /// Permission files at commit `head`: `(rights-view tree OID, files)`.
    fn rules_files(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> impl Future<Output = Result<(String, Vec<(String, String)>)>> + Send;

    /// First-parent history of the rights view at commit `head`, newest to oldest, at most
    /// `limit` entries. Default: a single state, that of `head`.
    fn rights_log(
        &self,
        s: &RepoSession,
        head: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<RightsLogEntry>>> + Send {
        let _ = (s, limit);
        let head = head.to_string();
        async move {
            Ok(vec![RightsLogEntry {
                filtered: String::new(),
                original: head,
                parents: vec![],
            }])
        }
    }

    /// Permission files for a rights-view commit (already fetched by `rules_files`).
    fn rules_files_of(
        &self,
        s: &RepoSession,
        filtered: &str,
    ) -> impl Future<Output = Result<(String, Vec<(String, String)>)>> + Send {
        let _ = s;
        let filtered = filtered.to_string();
        async move { bail!("permission state {filtered} unreadable: history-less source") }
    }

    /// Commits from a branch tip starting at `from` (inclusive), following first parents, up to
    /// `limit`, each with its parents.
    fn first_parent_history(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<(String, Vec<String>)>>> + Send {
        let _ = (s, limit);
        let from = from.to_string();
        async move { bail!("history of {from} unreadable: history-less source") }
    }

    /// Whether two verified source heads share an upstream ancestor.
    fn has_common_ancestor(
        &self,
        _s: &RepoSession,
        _left: &str,
        _right: &str,
    ) -> impl Future<Output = Result<bool>> + Send {
        async { Ok(true) }
    }

    /// Return whether a source branch contains a path visible under the supplied main policy.
    /// Implementations may use this cheap probe to avoid projecting hidden-only branches.
    fn has_visible_source_path(
        &self,
        _s: &RepoSession,
        _head: &str,
        _periods: &FacetPeriods,
    ) -> impl Future<Output = Result<bool>> + Send {
        async { Ok(true) }
    }

    /// Commits from a branch tip starting at `from`, with their exact renames. Default: none.
    fn exact_renames_at(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<CommitRenames>>> + Send {
        let _ = (s, from, limit);
        async move { Ok(vec![]) }
    }

    /// Exact rename observations for every commit reachable from `from`, including one entry
    /// per ordered parent edge for merge commits. Legacy stores may return their first-parent
    /// observations through the default implementation.
    fn dag_renames_at(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<CommitRenames>>> + Send {
        self.exact_renames_at(s, from, limit)
    }

    /// All files on a branch tip at commit `head` (full paths), visible or hidden.
    fn all_paths_at(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> impl Future<Output = Result<Vec<String>>> + Send {
        let _ = (s, head);
        async move { Ok(vec![]) }
    }

    /// Whether permission or organization files changed between two heads. Sources without a
    /// local history conservatively report a change.
    fn permissions_changed(
        &self,
        s: &RepoSession,
        before: &str,
        after: &str,
    ) -> impl Future<Output = Result<bool>> + Send {
        let _ = (s, before, after);
        async { Ok(true) }
    }
}
