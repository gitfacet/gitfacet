//! Tip of the served branch and access rules at a given commit.
//!
//! For each request, the gateway reads the tip H (original commit SHA) once and then loads the
//! rules **at commit H** from the configured policy source. A commit's rules never change: the
//! cache is keyed by H, without a TTL, and bounded in size. Invalid rules at H are a refusal
//! (503): never fall back to another commit's rules.
//!
//! History cutoff (design section 7) walks the policy source's rights history up to H and checks
//! reachability at every period boundary. The per-period view is computed from
//! `acl::RightsHistory::view`. The result is cached by `(H, identity)`.
//!
//! All caches are keyed by served repository ([`RepoKey`]) first: two workspaces at the same
//! commit have distinct entries. Maximum sizes remain global. The rules-loading lock is
//! per-repository (table bounded to [`LOADING_LOCKS_KEPT`] entries): a slow repository never
//! blocks others.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use acl::{Acl, Move, NativeView, PeriodError, RightsHistory, RightsState, View};
use anyhow::Result;

use crate::observe::{self, CacheUse, Probe};
use crate::traits::PolicyStore;
use crate::types::{BranchSnapshot, RepoKey, RepoSession};

/// Number of commits whose rules are cached in memory.
const HEADS_KEPT: usize = 512;
/// Number of views `(head, identity)` cached in memory.
const VIEWS_KEPT: usize = 4096;
/// Number of heads whose rights history and ancestry proofs are cached in memory.
const HISTORIES_KEPT: usize = 256;
/// Previously parsed permission states, keyed by rights-view commit.
const STATES_KEPT: usize = 8192;
/// Limit on reading the rights history (number of permission changes). Beyond this, older
/// states are not read and nothing is visible before the oldest read state: narrower view,
/// never wider.
pub const MAX_RIGHTS_LOG: usize = 5000;
/// Commits read per query when walking a branch tip along first parents.
pub const CHAIN_PAGE: usize = 2000;
/// Maximum commits walked to verify ancestry of a new head (excluding segments already
/// verified for an earlier head). Beyond this, an unreached boundary returns 503.
pub const MAX_CHAIN_WALK: usize = 250_000;
/// Commits read per query when searching for exact renames on a branch tip.
pub const RENAMES_PAGE: usize = 500;

/// Why a commit's rules are unavailable. In both cases: 503.
#[derive(Debug, Clone)]
pub enum RulesError {
    /// upstream or git did not respond (not cached: retried on next request).
    Unavailable(String),
    /// Invalid permission files at commit `head` (cached: this commit will never change).
    Invalid { head: String, reason: String },
    /// Upstream refused the supplied credentials (upstream returned 401 or 403; not cached):
    /// gateway responds 502 and notifies the tenant resolver.
    UpstreamDenied(u16),
}

/// Maps a policy-store error: recognizes upstream denial, otherwise "unavailable".
pub fn source_error(e: anyhow::Error) -> RulesError {
    match e
        .chain()
        .find_map(|c| c.downcast_ref::<crate::types::UpstreamDenied>())
    {
        Some(d) => RulesError::UpstreamDenied(d.0),
        None => RulesError::Unavailable(format!("{e:#}")),
    }
}

fn invalid_policy_error(e: &anyhow::Error) -> Option<String> {
    e.chain()
        .find_map(|c| c.downcast_ref::<crate::types::InvalidPolicyFile>())
        .map(|e| e.0.clone())
}

impl std::fmt::Display for RulesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RulesError::Unavailable(e) => write!(f, "rules unreadable: {e}"),
            RulesError::UpstreamDenied(code) => {
                write!(
                    f,
                    "rules unreadable: upstream refused access (upstream returned {code})"
                )
            }
            RulesError::Invalid { head, reason } => {
                write!(f, "invalid permission files at commit {head}: {reason}")
            }
        }
    }
}

/// A commit on a branch tip and its exact renames `(old_path, new_path)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRenames {
    pub commit: String,
    pub parents: Vec<String>,
    pub renames: Vec<(String, String)>,
    /// Exact rename pairs for every ordered parent edge. The first entry is parent zero.
    /// Keeping this separate from `renames` preserves compatibility with older policy stores
    /// while allowing merge-aware move closure.
    pub edge_renames: Vec<Vec<(String, String)>>,
}

/// Pairs deleted and added files in a commit that share the same content hash: identical
/// filename first, then path order. Each path is used at most once.
pub fn pair_renames(
    deleted: &[(String, String)],
    added: &[(String, String)],
) -> Vec<(String, String)> {
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let mut by_hash: std::collections::BTreeMap<&str, (Vec<&str>, Vec<&str>)> = Default::default();
    for (path, hash) in deleted {
        by_hash.entry(hash).or_default().0.push(path);
    }
    for (path, hash) in added {
        by_hash.entry(hash).or_default().1.push(path);
    }
    let mut out = Vec::new();
    for (_, (mut from, mut to)) in by_hash {
        from.sort();
        to.sort();
        let mut used_to = vec![false; to.len()];
        let mut left = Vec::new();
        for f in from {
            match (0..to.len()).find(|&i| !used_to[i] && base(to[i]) == base(f)) {
                Some(i) => {
                    used_to[i] = true;
                    out.push((f.to_string(), to[i].to_string()));
                }
                None => left.push(f),
            }
        }
        let mut rest = (0..to.len()).filter(|&i| !used_to[i]);
        for f in left {
            match rest.next() {
                Some(i) => out.push((f.to_string(), to[i].to_string())),
                None => break,
            }
        }
    }
    out.sort();
    out
}

/// A commit in the rights view and the original commit on a branch tip that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RightsLogEntry {
    /// Commit ID in the rights view (`…@H:[::**/.permissions,::.org/]`).
    pub filtered: String,
    /// Original commit ID on a branch tip.
    pub original: String,
    /// Original parents (empty: first commit on a branch tip).
    pub parents: Vec<String>,
}

/// Why an identity's view cannot be served.
#[derive(Debug, Clone)]
pub enum ViewError {
    /// Tip rules or history unreadable, or rules invalid: 503.
    Rules(RulesError),
    /// Filter cannot be constructed (unrepresentable path, too long): 500 or 503.
    Period(PeriodError),
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViewError::Rules(e) => write!(f, "{e}"),
            ViewError::Period(e) => write!(f, "{e}"),
        }
    }
}

/// Linear suffix of a branch below a head: rights commits reached along first parents without
/// crossing a merge (a merge that is itself a rights commit is included).
#[derive(Debug, Default)]
struct Chain {
    /// Commits proven reachable through any parent edge from the requested head.
    reachable: HashSet<String>,
}

/// Small bounded map: evicts the oldest inserted entry when full.
pub struct Bounded<K, V> {
    max: usize,
    map: HashMap<K, V>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V: Clone> Bounded<K, V> {
    pub fn new(max: usize) -> Self {
        Bounded {
            max,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }
    pub fn get(&self, k: &K) -> Option<V> {
        self.map.get(k).cloned()
    }
    pub fn insert(&mut self, k: K, v: V) {
        if self.map.insert(k.clone(), v).is_none() {
            self.order.push_back(k);
            while self.order.len() > self.max {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                }
            }
        }
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn entries(&self) -> Vec<(K, V)> {
        self.order
            .iter()
            .filter_map(|key| self.map.get(key).cloned().map(|value| (key.clone(), value)))
            .collect()
    }
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let v = self.map.remove(k)?;
        self.order.retain(|o| o != k);
        Some(v)
    }
}

type Rules = Result<Arc<Acl>, RulesError>;

/// View for an identity at a head: filter and boundaries, no access, or refusal.
type ViewResult = Result<Option<View>, ViewError>;
type NativeViewResult = Result<Option<Arc<NativeView>>, ViewError>;

/// Maximum per-repository loading locks retained.
pub const LOADING_LOCKS_KEPT: usize = 1024;

/// Cached permission state (`None`: invalid files).
type StateEntry = Option<Arc<Acl>>;

#[derive(Clone)]
struct CachedHistory {
    history: Arc<RightsHistory>,
}

pub struct AclStore<P> {
    source: P,
    /// Rules by `(repo, commit H)` (valid or invalid; never transient read errors).
    by_head: Mutex<Bounded<(RepoKey, String), Rules>>,
    /// Already-parsed rules by `(repo, rights-view tree)`: commits not touching permissions
    /// avoid re-parsing.
    by_tree: Mutex<Bounded<(RepoKey, String), Rules>>,
    /// Single concurrent rules load per repository (shared local repo).
    loading: Mutex<Bounded<RepoKey, Arc<tokio::sync::Mutex<()>>>>,
    /// View by `(repo, head, identity)`; never transient read errors.
    views: Mutex<Bounded<(RepoKey, String, String), ViewResult>>,
    /// Native path-oriented views by `(repo, head, identity)`.
    native_views: Mutex<Bounded<(RepoKey, String, String), NativeViewResult>>,
    /// History of permission states by `(repo, head)`.
    histories: Mutex<Bounded<(RepoKey, String), CachedHistory>>,
    /// Permission state by `(repo, rights-view commit)` (`None`: invalid).
    states: Mutex<Bounded<(RepoKey, String), StateEntry>>,
    /// Linear first-parent suffix by `(repo, branch tip)`.
    chains: Mutex<Bounded<(RepoKey, String), Arc<Chain>>>,
    /// Read limits (module defaults; lowered by tests).
    pub limits: Limits,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub rights_log: usize,
    pub chain_page: usize,
    pub chain_walk: usize,
    /// Maximum wait for the rules loading lock (SEC-05): past this, 503.
    pub loading_wait: std::time::Duration,
}

/// Default max wait on the loading lock: one git command plus margin.
pub const LOADING_WAIT: std::time::Duration = std::time::Duration::from_secs(150);

impl<P: PolicyStore> AclStore<P> {
    pub fn new(source: P) -> Self {
        Self::with_source(source)
    }

    pub fn with_source(source: P) -> Self {
        AclStore {
            source,
            by_head: Mutex::new(Bounded::new(HEADS_KEPT)),
            by_tree: Mutex::new(Bounded::new(HEADS_KEPT)),
            loading: Mutex::new(Bounded::new(LOADING_LOCKS_KEPT)),
            views: Mutex::new(Bounded::new(VIEWS_KEPT)),
            native_views: Mutex::new(Bounded::new(VIEWS_KEPT)),
            histories: Mutex::new(Bounded::new(HISTORIES_KEPT)),
            states: Mutex::new(Bounded::new(STATES_KEPT)),
            chains: Mutex::new(Bounded::new(HISTORIES_KEPT)),
            limits: Limits {
                rights_log: MAX_RIGHTS_LOG,
                chain_page: CHAIN_PAGE,
                chain_walk: MAX_CHAIN_WALK,
                loading_wait: LOADING_WAIT,
            },
        }
    }

    /// The rules source (`policy-*` module).
    pub fn source(&self) -> &P {
        &self.source
    }

    /// Shared write lock supplied by the policy source.
    pub fn push_lock(&self, s: &RepoSession) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.source.push_lock(s)
    }

    pub fn reference_path(&self, s: &RepoSession) -> Option<std::path::PathBuf> {
        self.source.reference_path(s)
    }

    pub fn upstream_url(&self, s: &RepoSession) -> Option<String> {
        self.source.upstream_url(s)
    }

    /// Evict all ACL, view and loading state belonging to one repository.
    pub fn purge_repo(&self, tenant_id: &str, repository: &str) {
        let wanted = format!("{tenant_id}\0{repository}");
        self.purge_matching(|key| key.as_str() == wanted);
    }

    /// Evict all ACL, view and loading state belonging to one workspace.
    pub fn purge_tenant(&self, tenant_id: &str) {
        let prefix = format!("{tenant_id}\0");
        self.purge_matching(|key| key.as_str().starts_with(&prefix));
    }

    /// Evict this store and its policy source for one repository.
    pub async fn purge_repo_async(&self, tenant_id: &str, repository: &str) -> Result<(), String> {
        self.purge_repo(tenant_id, repository);
        self.source.purge_repo(tenant_id, repository).await
    }

    /// Evict this store and its policy source for one workspace.
    pub async fn purge_tenant_async(&self, tenant_id: &str) -> Result<(), String> {
        self.purge_tenant(tenant_id);
        self.source.purge_tenant(tenant_id).await
    }

    fn purge_matching(&self, matches: impl Fn(&RepoKey) -> bool) {
        fn remove<K: Eq + Hash + Clone, V: Clone>(
            table: &Mutex<Bounded<K, V>>,
            select: impl Fn(&K) -> bool,
        ) {
            let mut table = table.lock().unwrap();
            let keys = table
                .entries()
                .into_iter()
                .map(|(key, _)| key)
                .filter(|key| select(key))
                .collect::<Vec<_>>();
            for key in keys {
                table.remove(&key);
            }
        }
        remove(&self.by_head, |(repo, _)| matches(repo));
        remove(&self.by_tree, |(repo, _)| matches(repo));
        remove(&self.loading, |key| matches(key));
        remove(&self.views, |(repo, _, _)| matches(repo));
        remove(&self.native_views, |(repo, _, _)| matches(repo));
        remove(&self.histories, |(repo, _)| matches(repo));
        remove(&self.states, |(repo, _)| matches(repo));
        remove(&self.chains, |(repo, _)| matches(repo));
    }

    pub async fn branches(&self, s: &RepoSession) -> Result<BranchSnapshot, RulesError> {
        self.source.branches(s).await.map_err(source_error)
    }

    pub async fn branches_locked(&self, s: &RepoSession) -> Result<BranchSnapshot, RulesError> {
        self.source.branches_locked(s).await.map_err(source_error)
    }

    pub async fn branches_only(&self, s: &RepoSession) -> Result<BranchSnapshot, RulesError> {
        self.source.branches_only(s).await.map_err(source_error)
    }

    pub async fn has_common_ancestor(
        &self,
        s: &RepoSession,
        left: &str,
        right: &str,
    ) -> Result<bool, RulesError> {
        self.source
            .has_common_ancestor(s, left, right)
            .await
            .map_err(source_error)
    }

    pub async fn has_visible_source_path(
        &self,
        s: &RepoSession,
        head: &str,
        periods: &crate::FacetPeriods,
    ) -> Result<bool, RulesError> {
        self.source
            .has_visible_source_path(s, head, periods)
            .await
            .map_err(source_error)
    }

    /// Repository loading lock, waited for at most `loading_wait` (never unbounded).
    async fn lock_loading(
        &self,
        key: &RepoKey,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, RulesError> {
        let lock = {
            let mut table = self.loading.lock().unwrap();
            match table.get(key) {
                Some(l) => l,
                None => {
                    let l = Arc::new(tokio::sync::Mutex::new(()));
                    table.insert(key.clone(), l.clone());
                    l
                }
            }
        };
        tokio::time::timeout(self.limits.loading_wait, lock.lock_owned())
            .await
            .map_err(|_| RulesError::Unavailable("rules loading timed out".into()))
    }

    /// Current branch tip from the policy source on every call.
    pub async fn head(&self, s: &RepoSession) -> Result<String, RulesError> {
        self.source.head(s).await.map_err(source_error)
    }

    pub async fn head_locked(&self, s: &RepoSession) -> Result<String, RulesError> {
        self.source.head_locked(s).await.map_err(source_error)
    }

    pub async fn head_only(&self, s: &RepoSession) -> Result<String, RulesError> {
        self.source.head_only(s).await.map_err(source_error)
    }

    pub async fn try_sync_head(
        &self,
        s: &RepoSession,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<Option<String>, RulesError> {
        self.source
            .try_sync_head(s, remote_head, cause)
            .await
            .map_err(source_error)
    }

    pub async fn sync_head(
        &self,
        s: &RepoSession,
        remote_head: &str,
        cause: &'static str,
    ) -> Result<String, RulesError> {
        self.source
            .sync_head(s, remote_head, cause)
            .await
            .map_err(source_error)
    }

    /// Rules at commit `head` if already loaded (valid or invalid), without any read:
    /// `None` when they were never loaded or were evicted. Used by `/ready`, which must not
    /// wait on upload-pack or on the loading lock.
    pub fn cached_rules(&self, repo: &RepoKey, head: &str) -> Option<Rules> {
        self.by_head
            .lock()
            .unwrap()
            .get(&(repo.clone(), head.to_string()))
    }

    /// Rules at commit `head`.
    pub async fn rules_at(&self, s: &RepoSession, head: &str) -> Rules {
        let started = std::time::Instant::now();
        let repo = s.cache_key();
        let hkey = (repo.clone(), head.to_string());
        if let Some(r) = self.by_head.lock().unwrap().get(&hkey) {
            observe::record(Probe::Rules(CacheUse::Hit), started);
            return r;
        }
        let rules = self.load_rules(s, head, repo, hkey).await;
        observe::record(Probe::Rules(CacheUse::Miss), started);
        rules
    }

    /// Cache miss of [`Self::rules_at`]: load under the per-repository lock.
    async fn load_rules(
        &self,
        s: &RepoSession,
        head: &str,
        repo: RepoKey,
        hkey: (RepoKey, String),
    ) -> Rules {
        let _guard = self.lock_loading(&repo).await?;
        if let Some(r) = self.by_head.lock().unwrap().get(&hkey) {
            return r;
        }
        let (tree, files) = match self.source.rules_files(s, head).await {
            Ok(value) => value,
            Err(error) => {
                if let Some(reason) = invalid_policy_error(&error) {
                    let rules = Err(RulesError::Invalid {
                        head: head.to_string(),
                        reason,
                    });
                    self.by_head.lock().unwrap().insert(hkey, rules.clone());
                    tracing::error!(tenant = %s.tenant.id, "ALERT rules unavailable; service refused (503) while head carries invalid rules");
                    return rules;
                }
                return Err(source_error(error));
            }
        };
        let tkey = (repo.clone(), tree.clone());
        let known = self.by_tree.lock().unwrap().get(&tkey);
        let rules = match known {
            Some(r) => match r {
                Ok(acl) => Ok(acl),
                Err(RulesError::Invalid { reason, .. }) => Err(RulesError::Invalid {
                    head: head.to_string(),
                    reason,
                }),
                Err(e) => Err(e),
            },
            None => {
                let parsed = Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
                let r = match parsed {
                    Ok(acl) => {
                        tracing::info!(tenant = %s.tenant.id, files = files.len(), "rules loaded");
                        Ok(Arc::new(acl))
                    }
                    Err(e) => Err(RulesError::Invalid {
                        head: head.to_string(),
                        reason: e.to_string(),
                    }),
                };
                self.by_tree.lock().unwrap().insert(tkey, r.clone());
                r
            }
        };
        if let Err(e) = &rules {
            match e {
                RulesError::Invalid { .. } => {
                    tracing::error!(tenant = %s.tenant.id, "ALERT rules unavailable; service refused (503) while head carries invalid rules");
                }
                RulesError::Unavailable(_) => {
                    tracing::error!(tenant = %s.tenant.id, "ALERT rules unavailable; service refused (503)");
                }
                RulesError::UpstreamDenied(_) => {
                    tracing::error!(tenant = %s.tenant.id, "ALERT upstream configuration; service refused (502)");
                }
            }
        }
        self.by_head.lock().unwrap().insert(hkey, rules.clone());
        rules
    }
}

impl<P: PolicyStore> AclStore<P> {
    /// View of `user` at commit `head`: per-period filter, or `None` if nothing is visible.
    pub async fn view_at(
        &self,
        s: &RepoSession,
        head: &str,
        user: &str,
    ) -> Result<Option<View>, ViewError> {
        let started = std::time::Instant::now();
        let key = (s.cache_key(), head.to_string(), user.to_string());
        if let Some(v) = self.views.lock().unwrap().get(&key) {
            observe::record(Probe::View(CacheUse::Hit), started);
            return v;
        }
        let r = self.compute_view(s, head, user).await;
        observe::record(Probe::View(CacheUse::Miss), started);
        let keep = !matches!(
            r,
            Err(ViewError::Rules(
                RulesError::Unavailable(_) | RulesError::UpstreamDenied(_)
            ))
        );
        if keep {
            self.views.lock().unwrap().insert(key, r.clone());
        }
        r
    }

    async fn compute_view(
        &self,
        s: &RepoSession,
        head: &str,
        user: &str,
    ) -> Result<Option<View>, ViewError> {
        let acl = self.rules_at(s, head).await.map_err(ViewError::Rules)?;
        let history = self
            .history_at(s, head, acl)
            .await
            .map_err(ViewError::Rules)?;
        let view = history.view(user).map_err(ViewError::Period)?;
        if let Some(v) = &view {
            if !v.bounds.is_empty() {
                // Possible boundaries: permission-state commits and move commits.
                let rights: HashSet<String> = history
                    .states
                    .iter()
                    .map(|s| s.commit.clone())
                    .chain(history.moves.iter().map(|m| m.commit.clone()))
                    .collect();
                let chain = self
                    .chain_at(s, head, &rights)
                    .await
                    .map_err(ViewError::Rules)?;
                if !v.bounds.iter().all(|b| chain.reachable.contains(b)) {
                    return Err(ViewError::Rules(RulesError::Unavailable(
                        "history boundary is not reachable from the verified head".into(),
                    )));
                }
            }
        }
        Ok(view)
    }

    async fn compute_native_view(
        &self,
        s: &RepoSession,
        head: &str,
        user: &str,
    ) -> Result<Option<Arc<NativeView>>, ViewError> {
        let acl = self.rules_at(s, head).await.map_err(ViewError::Rules)?;
        let history = self
            .history_at(s, head, acl)
            .await
            .map_err(ViewError::Rules)?;
        let view = history.view_native(user).map_err(ViewError::Period)?;
        if let Some(v) = &view {
            if !v.bounds.is_empty() {
                let rights: HashSet<String> = history
                    .states
                    .iter()
                    .map(|state| state.commit.clone())
                    .chain(history.moves.iter().map(|mv| mv.commit.clone()))
                    .collect();
                let chain = self
                    .chain_at(s, head, &rights)
                    .await
                    .map_err(ViewError::Rules)?;
                if !v.bounds.iter().all(|bound| chain.reachable.contains(bound)) {
                    return Err(ViewError::Rules(RulesError::Unavailable(
                        "history boundary is not reachable from the verified head".into(),
                    )));
                }
            }
        }
        Ok(view.map(Arc::new))
    }

    /// Native path-oriented view for an identity at a commit. Unlike [`Self::view_at`], this
    /// deliberately has no legacy filter URL length limit and caches the native representation.
    pub async fn view_native_at(
        &self,
        s: &RepoSession,
        head: &str,
        user: &str,
    ) -> Result<Option<NativeView>, ViewError> {
        let started = std::time::Instant::now();
        let key = (s.cache_key(), head.to_string(), user.to_string());
        if let Some(value) = self.native_views.lock().unwrap().get(&key) {
            observe::record(Probe::View(CacheUse::Hit), started);
            return value.map(|view| view.map(|view| (*view).clone()));
        }
        let value = self.compute_native_view(s, head, user).await;
        observe::record(Probe::View(CacheUse::Miss), started);
        let keep = !matches!(
            value,
            Err(ViewError::Rules(
                RulesError::Unavailable(_) | RulesError::UpstreamDenied(_)
            ))
        );
        if keep {
            self.native_views.lock().unwrap().insert(key, value.clone());
        }
        value.map(|view| view.map(|view| (*view).clone()))
    }

    /// History of permission states on a branch tip up to `head` (whose state is `acl`).
    async fn history_at(
        &self,
        s: &RepoSession,
        head: &str,
        acl: Arc<Acl>,
    ) -> Result<Arc<RightsHistory>, RulesError> {
        let repo = s.cache_key();
        let hkey = (repo.clone(), head.to_string());
        if let Some(h) = self.histories.lock().unwrap().get(&hkey) {
            return Ok(h.history);
        }
        let _guard = self.lock_loading(&repo).await?;
        if let Some(h) = self.histories.lock().unwrap().get(&hkey) {
            return Ok(h.history);
        }
        let unavailable = source_error;
        let mut log = self
            .source
            .rights_log(s, head, self.limits.rights_log + 1)
            .await
            .map_err(unavailable)?;
        let truncated = log.len() > self.limits.rights_log;
        if truncated {
            log.truncate(self.limits.rights_log);
            tracing::error!(
                limit = self.limits.rights_log,
                "rights history truncated: nothing is visible before the oldest read state"
            );
        }
        let history = if log.is_empty() {
            // No permission files in history: single state, that of the tip.
            RightsHistory::single(head, acl)
        } else {
            let mut states = Vec::with_capacity(log.len());
            for (i, e) in log.iter().enumerate() {
                let state = if i == 0 {
                    // The most recent state of the rights view is the tip's state.
                    Some(acl.clone())
                } else {
                    self.state_of(s, &e.filtered).await.map_err(unavailable)?
                };
                states.push(RightsState {
                    commit: e.original.clone(),
                    acl: state,
                });
            }
            states.reverse();
            let from_root = !truncated && log.last().is_some_and(|e| e.parents.is_empty());
            let moves = match self.moves_at(s, head, &states).await {
                Err(RulesError::Unavailable(message))
                    if message.contains("history-less source") =>
                {
                    // A non-reference policy source cannot expose rename history. It remains
                    // safe for a one-state view because there is no policy boundary to splice.
                    Vec::new()
                }
                result => result?.0,
            };
            RightsHistory {
                states,
                from_root,
                moves,
            }
        };
        let history = Arc::new(history);
        self.histories.lock().unwrap().insert(
            hkey,
            CachedHistory {
                history: history.clone(),
            },
        );
        Ok(history)
    }

    /// Exact renames on a branch tip from the first read state up to `head`, oldest to newest,
    /// each tagged with the index of the effective permission state. The walk includes every
    /// ordered parent edge through merges so side observations can be assigned their outer main
    /// integration cut. Too long: 503, never a wider view.
    async fn moves_at(
        &self,
        s: &RepoSession,
        head: &str,
        states: &[RightsState],
    ) -> Result<(Vec<Move>, usize), RulesError> {
        let Some(_) = states.last() else {
            return Ok((vec![], 0));
        };
        let unavailable = source_error;
        let observations = self
            .source
            .dag_renames_at(s, head, self.limits.chain_walk.saturating_add(1))
            .await
            .map_err(unavailable)?;
        if observations.len() > self.limits.chain_walk {
            return Err(RulesError::Unavailable("move scan exceeded limit".into()));
        }
        if !observations.iter().any(|entry| {
            !entry.renames.is_empty() || entry.edge_renames.iter().any(|e| !e.is_empty())
        }) {
            return Ok((Vec::new(), observations.len()));
        }
        // The policy timeline is always the raw first-parent chain. Keep a rank for every
        // commit, including content-only commits, so a side edge can be assigned to the first
        // main merge that integrates it.
        let main = self
            .source
            .first_parent_history(s, head, self.limits.chain_walk)
            .await
            .map_err(unavailable)?;
        if main.is_empty() || main[0].0 != head {
            return Err(RulesError::Unavailable(format!(
                "inconsistent main history at {head}"
            )));
        }
        let mut rank = HashMap::new();
        for (index, (commit, parents)) in main.iter().enumerate() {
            if index > 0 && main[index - 1].1.first() != Some(commit) {
                return Err(RulesError::Unavailable(
                    "inconsistent first-parent timeline".into(),
                ));
            }
            rank.insert(commit.clone(), main.len() - index - 1);
            if parents.is_empty() {
                break;
            }
        }
        if main.last().is_some_and(|(_, parents)| !parents.is_empty())
            && main.len() >= self.limits.chain_walk
        {
            return Err(RulesError::Unavailable(
                "main history walk exceeded limit".into(),
            ));
        }
        let mut rank_to_commit = vec![String::new(); rank.len()];
        for (commit, value) in &rank {
            if let Some(slot) = rank_to_commit.get_mut(*value) {
                *slot = commit.clone();
            }
        }

        let by_commit: HashMap<String, &CommitRenames> = observations
            .iter()
            .map(|entry| (entry.commit.clone(), entry))
            .collect();
        // Propagate the first main integration boundary from the requested head down every edge.
        // A main commit establishes its own cut for both parent lines. Side commits inherit the
        // outer main merge cut, which keeps their observations separate from policy boundaries.
        let mut cut_cache = HashMap::<String, Option<usize>>::new();
        let mut queue = VecDeque::from([(head.to_string(), rank.get(head).copied())]);
        while let Some((commit, inherited)) = queue.pop_front() {
            let current = rank.get(&commit).copied().or(inherited);
            let replace = match cut_cache.get(&commit).copied().flatten() {
                Some(previous) => current.is_some_and(|candidate| candidate < previous),
                None => true,
            };
            if !replace {
                continue;
            }
            cut_cache.insert(commit.clone(), current);
            if let Some(entry) = by_commit.get(&commit) {
                let edge_cut = rank.get(&commit).copied().or(inherited);
                for parent in &entry.parents {
                    queue.push_back((parent.clone(), edge_cut));
                }
            }
        }

        let mut moves = Vec::new();
        let state_positions = states
            .iter()
            .enumerate()
            .filter_map(|(index, state)| rank.get(&state.commit).map(|rank| (index, *rank)))
            .collect::<Vec<_>>();
        for entry in &observations {
            let has_renames = entry
                .edge_renames
                .first()
                .map_or(!entry.renames.is_empty(), |edge| !edge.is_empty());
            if !has_renames {
                continue;
            }
            let Some(cut_rank) = cut_cache.get(&entry.commit).copied().flatten() else {
                // A move from an unresolved object cannot safely be retained.
                if !entry.edge_renames.is_empty() || !entry.renames.is_empty() {
                    return Err(RulesError::Unavailable(format!(
                        "unresolved move integration for {}",
                        entry.commit
                    )));
                }
                continue;
            };
            let Some(cut_commit) = rank_to_commit.get(cut_rank).filter(|c| !c.is_empty()) else {
                return Err(RulesError::Unavailable(format!(
                    "unresolved move cut for {}",
                    entry.commit
                )));
            };
            // A retained rights history defines the earliest visible period. A move observed
            // before that period cannot widen visibility by falling back to state zero.
            let state_end = state_positions.partition_point(|(_, rank)| *rank <= cut_rank);
            let Some(state_end) = state_end.checked_sub(1) else {
                continue;
            };
            let Some(&(state, _)) = state_positions.get(state_end) else {
                continue;
            };
            // For a merge, the first-parent edge is the main resolution. Side-parent diffs can
            // repeat a rename already performed on main between the fork and the merge.
            let edges = if entry.edge_renames.is_empty() {
                std::slice::from_ref(&entry.renames)
            } else {
                std::slice::from_ref(&entry.edge_renames[0])
            };
            for edge in edges {
                for (from, to) in edge {
                    moves.push(Move {
                        // `Move.commit` is the integration cut. The observation remains
                        // represented by the ordering of the source entry and does not become a
                        // policy boundary of its own.
                        commit: cut_commit.clone(),
                        state,
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
            }
        }
        moves.sort_by(|a, b| {
            let ar = rank.get(&a.commit).copied().unwrap_or(usize::MAX);
            let br = rank.get(&b.commit).copied().unwrap_or(usize::MAX);
            ar.cmp(&br)
                .then_with(|| a.from.cmp(&b.from))
                .then_with(|| a.to.cmp(&b.to))
        });
        moves.dedup_by(|a, b| a.commit == b.commit && a.from == b.from && a.to == b.to);
        Ok((moves, observations.len()))
    }

    /// Permission files at commit `head`: path → text.
    pub async fn rights_files_at(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, RulesError> {
        let _guard = self.lock_loading(&s.cache_key()).await?;
        let (_, files) = self.source.rules_files(s, head).await.map_err(|error| {
            if let Some(reason) = invalid_policy_error(&error) {
                RulesError::Invalid {
                    head: head.to_string(),
                    reason,
                }
            } else {
                source_error(error)
            }
        })?;
        Ok(files.into_iter().collect())
    }

    /// All files on a branch tip at commit `head`.
    pub async fn all_paths_at(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> Result<Vec<String>, RulesError> {
        self.source
            .all_paths_at(s, head)
            .await
            .map_err(source_error)
    }

    /// Whether permission or organization files changed between two heads.
    pub async fn permissions_changed(
        &self,
        s: &RepoSession,
        before: &str,
        after: &str,
    ) -> Result<bool, RulesError> {
        self.source
            .permissions_changed(s, before, after)
            .await
            .map_err(source_error)
    }

    /// Permission state for a rights-view commit (`None`: invalid files).
    async fn state_of(&self, s: &RepoSession, filtered: &str) -> Result<Option<Arc<Acl>>> {
        let repo = s.cache_key();
        let skey = (repo.clone(), filtered.to_string());
        if let Some(st) = self.states.lock().unwrap().get(&skey) {
            return Ok(st);
        }
        let (tree, files) = match self.source.rules_files_of(s, filtered).await {
            Ok(value) => value,
            Err(error) => {
                if invalid_policy_error(&error).is_some() {
                    tracing::warn!(
                        error_kind = "invalid_permission_state",
                        "invalid permission state in history (rule D12)"
                    );
                    self.states.lock().unwrap().insert(skey, None);
                    return Ok(None);
                }
                return Err(error);
            }
        };
        let known = self.by_tree.lock().unwrap().get(&(repo, tree));
        let state = match known {
            Some(Ok(acl)) => Some(acl),
            Some(Err(_)) => None,
            None => match Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))) {
                Ok(acl) => Some(Arc::new(acl)),
                Err(_e) => {
                    tracing::warn!(
                        error_kind = "invalid_permission_state",
                        "invalid permission state in history (rule D12)"
                    );
                    None
                }
            },
        };
        self.states.lock().unwrap().insert(skey, state.clone());
        Ok(state)
    }

    /// Prove that every requested boundary is reachable from `head` through any ordered parent
    /// edge. The walk is bounded and validates page continuity. A merge is ordinary ancestry and
    /// does not make an otherwise valid view unavailable.
    async fn chain_at(
        &self,
        s: &RepoSession,
        head: &str,
        rights: &HashSet<String>,
    ) -> Result<Arc<Chain>, RulesError> {
        let repo = s.cache_key();
        if let Some(cached) = self
            .chains
            .lock()
            .unwrap()
            .get(&(repo.clone(), head.to_string()))
        {
            return Ok(cached);
        }
        if rights.is_empty() {
            let chain = Arc::new(Chain {
                reachable: HashSet::new(),
            });
            self.chains
                .lock()
                .unwrap()
                .insert((repo, head.to_string()), chain.clone());
            return Ok(chain);
        }
        let unavailable = source_error;
        let mut queue = VecDeque::from([head.to_string()]);
        let mut seen = HashSet::new();
        let mut reachable = HashSet::new();
        let mut walked = 0usize;
        while let Some(start) = queue.pop_front() {
            if !seen.insert(start.clone()) {
                continue;
            }
            if start != head {
                let cached = self
                    .chains
                    .lock()
                    .unwrap()
                    .get(&(repo.clone(), start.clone()));
                if let Some(cached) = cached {
                    reachable.extend(cached.reachable.iter().cloned());
                    if reachable.len() == rights.len() {
                        let chain = Arc::new(Chain { reachable });
                        self.chains
                            .lock()
                            .unwrap()
                            .insert((repo.clone(), head.to_string()), chain.clone());
                        return Ok(chain);
                    }
                    continue;
                }
            }
            if walked >= self.limits.chain_walk {
                return Err(RulesError::Unavailable(format!(
                    "history walk exceeded limit {}",
                    self.limits.chain_walk
                )));
            }
            let page = self
                .source
                .first_parent_history(s, &start, self.limits.chain_page)
                .await
                .map_err(unavailable)?;
            if page.first().map(|(commit, _)| commit.as_str()) != Some(start.as_str()) {
                return Err(RulesError::Unavailable(format!(
                    "inconsistent branch history at {start}"
                )));
            }
            for (index, (commit, parents)) in page.iter().enumerate() {
                if index > 0 && page[index - 1].1.first() != Some(commit) {
                    return Err(RulesError::Unavailable(format!(
                        "inconsistent branch history after {}",
                        page[index - 1].0
                    )));
                }
                if commit != head {
                    let cached = self
                        .chains
                        .lock()
                        .unwrap()
                        .get(&(repo.clone(), commit.clone()));
                    if let Some(cached) = cached {
                        reachable.extend(cached.reachable.iter().cloned());
                        if reachable.len() == rights.len() {
                            let chain = Arc::new(Chain { reachable });
                            self.chains
                                .lock()
                                .unwrap()
                                .insert((repo.clone(), head.to_string()), chain.clone());
                            return Ok(chain);
                        }
                    }
                }
                walked += 1;
                if walked > self.limits.chain_walk {
                    return Err(RulesError::Unavailable(format!(
                        "history walk exceeded limit {}",
                        self.limits.chain_walk
                    )));
                }
                if rights.contains(commit) {
                    reachable.insert(commit.clone());
                }
                // The first parent is covered by the current page and its continuation. Queue
                // side parents separately so a linear timeline is fetched once per page.
                for parent in parents.iter().skip(1) {
                    if !seen.contains(parent) {
                        queue.push_back(parent.clone());
                    }
                }
                if reachable.len() == rights.len() {
                    let chain = Arc::new(Chain { reachable });
                    self.chains
                        .lock()
                        .unwrap()
                        .insert((repo, head.to_string()), chain.clone());
                    return Ok(chain);
                }
            }
            if page.len() == self.limits.chain_page {
                if let Some(last) = page.last().and_then(|(_, parents)| parents.first()) {
                    if !seen.contains(last) {
                        queue.push_front(last.clone());
                    }
                }
            } else if page.last().is_some_and(|(_, parents)| !parents.is_empty()) {
                // A short page with a parent means the source silently truncated the walk.
                return Err(RulesError::Unavailable("incomplete ancestry page".into()));
            }
        }
        if reachable.len() != rights.len() {
            return Err(RulesError::Unavailable(
                "history boundary is not reachable from head".into(),
            ));
        }
        let chain = Arc::new(Chain { reachable });
        self.chains
            .lock()
            .unwrap()
            .insert((repo, head.to_string()), chain.clone());
        Ok(chain)
    }
}

/// Full commit ID (40 lowercase hexadecimal characters).
pub fn is_commit_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{TenantContext, UpstreamAccess};
    use anyhow::{bail, Context};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const H1: &str = "1111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222";
    const H3: &str = "3333333333333333333333333333333333333333";
    const H4: &str = "4444444444444444444444444444444444444444";

    const USERS: &str = "version: 2\nusers:\n  etienne:\n    email: etienne@acme.test\n  alice:\n    email: alice@acme.test\n  bob:\n    email: bob@acme.test\n  claire:\n    email: claire@acme.test\n";
    const RH: &str = "version: 1\nmembers:\n  - claire\n";
    const ROOT_OPEN: &str = "version: 2\ngrants:\n  \"@rh\": read\n";
    const RH_OPEN: &str = "version: 2\ngrants:\n  \"@rh\": write\n";
    const RH_CLOSED: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n";
    const INVALID: &str = "version: 2\ngrants:\n  \"@rh\": write\ndeny:\n  bob: read\n";

    type Files = Vec<(String, String)>;

    fn session(id: &str) -> RepoSession {
        RepoSession {
            tenant: TenantContext {
                id: id.into(),
                repo: "private/depot".into(),
                branch: "main".into(),
            },
            upstream: UpstreamAccess::default(),
            upstream_base: "http://upstream.invalid".into(),
        }
    }

    fn sess() -> RepoSession {
        session("default")
    }

    /// Fake source: a map of commit → permission files, and a movable head.
    struct Fake {
        head: Mutex<String>,
        commits: HashMap<&'static str, (&'static str, Files)>,
        reads: AtomicUsize,
        fail: Mutex<bool>,
    }

    fn files(rh: &str) -> Vec<(String, String)> {
        vec![
            (".org/users.yaml".into(), USERS.into()),
            (".org/groups/rh.yaml".into(), RH.into()),
            (".permissions".into(), ROOT_OPEN.into()),
            ("rh/.permissions".into(), rh.into()),
        ]
    }

    fn fake() -> Fake {
        let mut commits = HashMap::new();
        commits.insert(H1, ("t-open", files(RH_OPEN)));
        // H2: same rights tree as H1 (commit that does not touch permissions).
        commits.insert(H2, ("t-open", files(RH_OPEN)));
        // H3: an invalid permission file, with rh/ closed in the same commit.
        let mut bad = files(RH_CLOSED);
        bad.push(("dev/.permissions".into(), INVALID.into()));
        commits.insert(H3, ("t-bad", bad));
        commits.insert(H4, ("t-closed", files(RH_CLOSED)));
        Fake {
            head: Mutex::new(H1.into()),
            commits,
            reads: AtomicUsize::new(0),
            fail: Mutex::new(false),
        }
    }

    impl PolicyStore for Fake {
        async fn head(&self, _s: &RepoSession) -> Result<String> {
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(
            &self,
            _s: &RepoSession,
            head: &str,
        ) -> Result<(String, Vec<(String, String)>)> {
            if *self.fail.lock().unwrap() {
                bail!("upstream unreachable");
            }
            self.reads.fetch_add(1, Ordering::SeqCst);
            let (tree, files) = self.commits.get(head).context("unknown commit")?;
            Ok((tree.to_string(), files.clone()))
        }
    }

    fn sees_rh(acl: &Acl) -> bool {
        acl.dir_role("claire", "rh").is_some()
    }

    #[tokio::test]
    async fn rules_are_read_once_per_commit() {
        let store = AclStore::with_source(fake());
        let a = store.rules_at(&sess(), H1).await.unwrap();
        let b = store.rules_at(&sess(), H1).await.unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(store.source().reads.load(Ordering::SeqCst), 1);
        // Same rights tree at H2: one upstream read, but the same rules instance.
        let c = store.rules_at(&sess(), H2).await.unwrap();
        assert!(Arc::ptr_eq(&a, &c));
        assert_eq!(store.source().reads.load(Ordering::SeqCst), 2);
        // No TTL: H1 stays cached even after other commits.
        store.rules_at(&sess(), H4).await.unwrap();
        store.rules_at(&sess(), H1).await.unwrap();
        assert_eq!(store.source().reads.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn cached_rules_never_read() {
        let store = AclStore::with_source(fake());
        let repo = sess().cache_key();
        assert!(store.cached_rules(&repo, H1).is_none());
        store.rules_at(&sess(), H1).await.unwrap();
        assert!(store.rules_at(&sess(), H3).await.is_err());
        let reads = store.source().reads.load(Ordering::SeqCst);
        assert!(matches!(store.cached_rules(&repo, H1), Some(Ok(_))));
        assert!(matches!(
            store.cached_rules(&repo, H3),
            Some(Err(RulesError::Invalid { .. }))
        ));
        assert!(store.cached_rules(&repo, H4).is_none());
        assert!(store
            .cached_rules(&session("other").cache_key(), H1)
            .is_none());
        assert_eq!(store.source().reads.load(Ordering::SeqCst), reads);
    }

    #[tokio::test]
    async fn rules_follow_the_commit_not_the_clock() {
        let store = AclStore::with_source(fake());
        assert!(sees_rh(&store.rules_at(&sess(), H1).await.unwrap()));
        // The restriction in commit H4 applies on the very first call for H4.
        assert!(!sees_rh(&store.rules_at(&sess(), H4).await.unwrap()));
        // And H1 keeps its own rules.
        assert!(sees_rh(&store.rules_at(&sess(), H1).await.unwrap()));
    }

    #[tokio::test]
    async fn invalid_rules_refuse_without_fallback() {
        let store = AclStore::with_source(fake());
        store.rules_at(&sess(), H1).await.unwrap();
        *store.source().head.lock().unwrap() = H3.into();
        let head = store.head(&sess()).await.unwrap();
        match store.rules_at(&sess(), &head).await {
            Err(RulesError::Invalid { head, reason }) => {
                assert_eq!(head, H3);
                assert!(reason.contains("dev/.permissions"), "{reason}");
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
        // Cached: no new read, still refused.
        let reads = store.source().reads.load(Ordering::SeqCst);
        assert!(matches!(
            store.rules_at(&sess(), H3).await,
            Err(RulesError::Invalid { .. })
        ));
        assert_eq!(store.source().reads.load(Ordering::SeqCst), reads);
        // Repairing commit: service recovers automatically with the restriction.
        *store.source().head.lock().unwrap() = H4.into();
        let head = store.head(&sess()).await.unwrap();
        assert!(!sees_rh(&store.rules_at(&sess(), &head).await.unwrap()));
    }

    /// Slow source: a second request never waits indefinitely for the loading lock (SEC-05).
    struct Slow;
    impl PolicyStore for Slow {
        async fn head(&self, _s: &RepoSession) -> Result<String> {
            Ok(H1.into())
        }
        async fn rules_files(
            &self,
            _s: &RepoSession,
            _head: &str,
        ) -> Result<(String, Vec<(String, String)>)> {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            bail!("too slow")
        }
    }

    #[tokio::test]
    async fn slow_source_gives_bounded_503() {
        let mut store = AclStore::with_source(Slow);
        store.limits.loading_wait = std::time::Duration::from_millis(200);
        let store = Arc::new(store);
        let s1 = store.clone();
        let first = tokio::spawn(async move { s1.rules_at(&sess(), H1).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let t = std::time::Instant::now();
        let second = store.rules_at(&sess(), H2).await;
        assert!(matches!(second, Err(RulesError::Unavailable(_))));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        first.abort();
    }

    #[tokio::test]
    async fn read_errors_are_not_remembered() {
        let store = AclStore::with_source(fake());
        *store.source().fail.lock().unwrap() = true;
        assert!(matches!(
            store.rules_at(&sess(), H1).await,
            Err(RulesError::Unavailable(_))
        ));
        *store.source().fail.lock().unwrap() = false;
        assert!(store.rules_at(&sess(), H1).await.is_ok());
    }

    #[test]
    fn bounded_evicts_oldest() {
        let mut b = Bounded::new(2);
        b.insert("a", 1);
        b.insert("b", 2);
        b.insert("a", 3);
        assert_eq!(b.get(&"a"), Some(3));
        b.insert("c", 4);
        assert_eq!(b.len(), 2);
        assert_eq!(b.get(&"a"), None);
        assert_eq!(b.get(&"c"), Some(4));
    }

    // ---- Rights history, history cutoff, and ancestry.

    /// Fake source with history: `main` is a commit → parents map; each commit carries a
    /// permission state; the rights view keeps only commits that change it.
    struct Hist {
        parents: HashMap<String, Vec<String>>,
        rights: HashMap<String, Files>,
        renames: Mutex<HashMap<String, Vec<CommitRenames>>>,
        head: Mutex<String>,
        fail_log: Mutex<bool>,
        fail_walk: Mutex<bool>,
        logs: AtomicUsize,
        walked: AtomicUsize,
    }

    fn cid(n: u32) -> String {
        format!("{n:040x}")
    }
    /// Rights-view commit ID for an original commit.
    fn fid(c: &str) -> String {
        format!("f{}", &c[1..])
    }

    const DIR_CLOSED: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n";
    const DIR_CLAIRE: &str =
        "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  claire: read\n";
    const DIR_BOB: &str = "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  bob: read\n";

    fn rights(direction: &str) -> Files {
        vec![
            (".org/users.yaml".into(), USERS.into()),
            (
                ".org/groups/rh.yaml".into(),
                "version: 1\nmembers:\n  - alice\n  - bob\n  - claire\n".into(),
            ),
            (".permissions".into(), ROOT_OPEN.into()),
            ("rh/direction/.permissions".into(), direction.into()),
        ]
    }

    impl Hist {
        /// Linear branch: commits 1..=n, permission state given by `state(i)`.
        fn linear(n: u32, state: impl Fn(u32) -> &'static str) -> Hist {
            let mut parents = HashMap::new();
            let mut rights = HashMap::new();
            for i in 1..=n {
                parents.insert(cid(i), if i == 1 { vec![] } else { vec![cid(i - 1)] });
                rights.insert(cid(i), super::tests::rights(state(i)));
            }
            Hist {
                parents,
                rights,
                renames: Mutex::new(HashMap::new()),
                head: Mutex::new(cid(n)),
                fail_log: Mutex::new(false),
                fail_walk: Mutex::new(false),
                logs: AtomicUsize::new(0),
                walked: AtomicUsize::new(0),
            }
        }
        fn first_parent(&self, from: &str) -> Vec<(String, Vec<String>)> {
            let mut out = vec![];
            let mut cur = Some(from.to_string());
            while let Some(c) = cur {
                let p = self.parents[&c].clone();
                cur = p.first().cloned();
                out.push((c, p));
            }
            out
        }
    }

    impl PolicyStore for Hist {
        async fn head(&self, _s: &RepoSession) -> Result<String> {
            Ok(self.head.lock().unwrap().clone())
        }
        async fn rules_files(&self, _s: &RepoSession, head: &str) -> Result<(String, Files)> {
            let f = self.rights.get(head).context("unknown commit")?;
            Ok((format!("tree-{}", f[3].1.len()), f.clone()))
        }
        async fn rights_log(
            &self,
            _s: &RepoSession,
            head: &str,
            limit: usize,
        ) -> Result<Vec<RightsLogEntry>> {
            if *self.fail_log.lock().unwrap() {
                bail!("upstream: oid not found after fetch");
            }
            self.logs.fetch_add(1, Ordering::SeqCst);
            // Commits whose state differs from their first parent (or root commit).
            let mut log = vec![];
            for (c, p) in self.first_parent(head) {
                let changed = p.first().is_none_or(|q| self.rights[q] != self.rights[&c]);
                if changed {
                    log.push(RightsLogEntry {
                        filtered: fid(&c),
                        original: c,
                        parents: p,
                    });
                }
            }
            log.truncate(limit);
            Ok(log)
        }
        async fn rules_files_of(
            &self,
            _s: &RepoSession,
            filtered: &str,
        ) -> Result<(String, Files)> {
            let c = format!("0{}", &filtered[1..]);
            self.rules_files(_s, &c).await
        }
        async fn first_parent_history(
            &self,
            _s: &RepoSession,
            from: &str,
            limit: usize,
        ) -> Result<Vec<(String, Vec<String>)>> {
            if *self.fail_walk.lock().unwrap() {
                bail!("upstream unreachable");
            }
            let mut h = self.first_parent(from);
            h.truncate(limit);
            self.walked.fetch_add(h.len(), Ordering::SeqCst);
            Ok(h)
        }
        async fn dag_renames_at(
            &self,
            _s: &RepoSession,
            from: &str,
            limit: usize,
        ) -> Result<Vec<CommitRenames>> {
            let mut list = self
                .renames
                .lock()
                .unwrap()
                .get(from)
                .cloned()
                .unwrap_or_default();
            list.truncate(limit);
            Ok(list)
        }
    }

    fn rev(inner: &str) -> String {
        format!(":~(history=\"no-splice\")[:rev({inner})]")
    }

    #[tokio::test]
    async fn grant_cuts_history_and_others_keep_their_filter() {
        // Grant to claire at commit 3 of 5.
        let store =
            AclStore::with_source(Hist::linear(
                5,
                |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        let v = store
            .view_at(&sess(), &cid(5), "claire")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(v.bounds, vec![cid(3)]);
        assert_eq!(
            v.filter,
            rev(&format!("<{}:exclude[::rh/direction],_:nop", cid(3)))
        );
        // bob: no change, simple filter, without walking the branch.
        let b = store
            .view_at(&sess(), &cid(5), "bob")
            .await
            .unwrap()
            .unwrap();
        assert!(b.bounds.is_empty());
        assert_eq!(b.filter, ":/:exclude[::rh/direction]");
    }

    #[tokio::test]
    async fn views_are_stable_when_someone_else_changes() {
        // bob receives rh/direction/ at commit 2; claire at commit 4.
        let src = Hist::linear(5, |i| {
            match i {
            1 => DIR_CLOSED,
            2 | 3 => DIR_BOB,
            _ => "version: 2\ninherit: false\ngrants:\n  etienne: admin\n  bob: read\n  claire: read\n",
        }
        });
        let store = AclStore::with_source(src);
        let at3 = store
            .view_at(&sess(), &cid(3), "bob")
            .await
            .unwrap()
            .unwrap();
        let at5 = store
            .view_at(&sess(), &cid(5), "bob")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(at3, at5);
        assert_eq!(at5.bounds, vec![cid(2)]);
        // alice does not read rh/direction/: same simple filter before and after.
        let a3 = store
            .view_at(&sess(), &cid(3), "alice")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a3.filter, ":/:exclude[::rh/direction]");
        assert_eq!(
            Some(a3),
            store.view_at(&sess(), &cid(5), "alice").await.unwrap()
        );
    }

    #[tokio::test]
    async fn result_is_kept_per_head_and_identity() {
        let store =
            AclStore::with_source(Hist::linear(
                4,
                |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        store.view_at(&sess(), &cid(4), "claire").await.unwrap();
        let (logs, walked) = (
            store.source().logs.load(Ordering::SeqCst),
            store.source().walked.load(Ordering::SeqCst),
        );
        assert_eq!(logs, 1);
        store.view_at(&sess(), &cid(4), "claire").await.unwrap();
        store.view_at(&sess(), &cid(4), "bob").await.unwrap();
        assert_eq!(store.source().logs.load(Ordering::SeqCst), 1);
        assert_eq!(store.source().walked.load(Ordering::SeqCst), walked);
    }

    #[tokio::test]
    async fn ancestry_is_checked_incrementally() {
        // main: 1..=40, grant to claire at commit 2, then 38 commits with no rights change.
        let mut src = Hist::linear(40, |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE });
        src.head = Mutex::new(cid(30));
        let mut store = AclStore::with_source(src);
        store.limits.chain_page = 4;
        store
            .view_at(&sess(), &cid(30), "claire")
            .await
            .unwrap()
            .unwrap();
        // Walk from 30 down to 2 (pages of 4, 1-commit overlap per page).
        let first = store.source().walked.load(Ordering::SeqCst);
        assert!((29..=40).contains(&first), "{first}");
        // New head 40: only the 10 new commits are walked, 30 is already verified.
        store
            .view_at(&sess(), &cid(40), "claire")
            .await
            .unwrap()
            .unwrap();
        let second = store.source().walked.load(Ordering::SeqCst) - first;
        assert!(second <= 12, "{second}");
    }

    /// Adds a merged branch: commit `m` becomes a merge of `m-1` and a branch commit `b`
    /// (forked from `from`).
    fn merge_at(src: &mut Hist, m: u32, from: u32) {
        let b = cid(1000 + m);
        src.parents.insert(b.clone(), vec![cid(from)]);
        src.rights.insert(b.clone(), src.rights[&cid(from)].clone());
        src.parents.insert(cid(m), vec![cid(m - 1), b]);
    }

    #[tokio::test]
    async fn merge_after_the_oldest_bound_is_accepted() {
        // Grant at commit 3, merge at commit 5 of a branch forked from commit 2. The merge is
        // valid because the grant boundary remains reachable through parent zero.
        let mut src = Hist::linear(6, |i| if i < 3 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 5, 2);
        let store = AclStore::with_source(src);
        let view = store
            .view_at(&sess(), &cid(6), "claire")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(view.bounds, vec![cid(3)]);
    }

    #[tokio::test]
    async fn merge_before_or_at_the_oldest_bound_is_accepted() {
        // Merge at commit 3, grant at commit 4: merge is before the boundary.
        let mut src = Hist::linear(6, |i| if i < 4 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 3, 1);
        let store = AclStore::with_source(src);
        assert_eq!(
            store
                .view_at(&sess(), &cid(6), "claire")
                .await
                .unwrap()
                .unwrap()
                .bounds,
            vec![cid(4)]
        );
        // Merge that is itself the grant commit: all its ancestors precede the boundary.
        let mut src = Hist::linear(6, |i| if i < 4 { DIR_CLOSED } else { DIR_CLAIRE });
        merge_at(&mut src, 4, 1);
        let store = AclStore::with_source(src);
        assert!(store.view_at(&sess(), &cid(6), "claire").await.is_ok());
    }

    #[tokio::test]
    async fn bound_out_of_reach_is_refused() {
        // Walk capped at 3 commits: boundary (commit 2) is not reached from 8.
        let mut store =
            AclStore::with_source(Hist::linear(
                8,
                |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        store.limits.chain_walk = 3;
        assert!(matches!(
            store.view_at(&sess(), &cid(8), "claire").await,
            Err(ViewError::Rules(RulesError::Unavailable(_)))
        ));
    }

    #[tokio::test]
    async fn truncated_rights_history_gives_a_narrower_view() {
        // Four rights changes, log limited to the two most recent.
        let mut store = AclStore::with_source(Hist::linear(4, |i| match i {
            1 | 3 => DIR_CLOSED,
            _ => DIR_CLAIRE,
        }));
        store.limits.rights_log = 2;
        // alice: nothing before the oldest read state (commit 3).
        let a = store
            .view_at(&sess(), &cid(4), "alice")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.bounds, vec![cid(3)]);
        assert_eq!(
            a.filter,
            rev(&format!("<{}:empty,_:exclude[::rh/direction]", cid(3)))
        );
        // claire: grant at commit 4, after the oldest read state.
        let c = store
            .view_at(&sess(), &cid(4), "claire")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(c.bounds, vec![cid(3), cid(4)]);
    }

    #[tokio::test]
    async fn moves_before_the_oldest_retained_state_are_discarded() {
        let src = Hist::linear(4, |i| match i {
            1 | 3 => DIR_CLOSED,
            2 | 4 => DIR_CLAIRE,
            _ => DIR_CLOSED,
        });
        src.renames.lock().unwrap().insert(
            cid(4),
            vec![
                CommitRenames {
                    commit: cid(4),
                    parents: vec![cid(3)],
                    renames: Vec::new(),
                    edge_renames: vec![Vec::new()],
                },
                CommitRenames {
                    commit: cid(3),
                    parents: vec![cid(2)],
                    renames: Vec::new(),
                    edge_renames: vec![Vec::new()],
                },
                CommitRenames {
                    commit: cid(2),
                    parents: vec![cid(1)],
                    renames: vec![("visible".into(), "closed/hidden".into())],
                    edge_renames: vec![vec![("visible".into(), "closed/hidden".into())]],
                },
                CommitRenames {
                    commit: cid(1),
                    parents: Vec::new(),
                    renames: Vec::new(),
                    edge_renames: vec![Vec::new()],
                },
            ],
        );
        let mut store = AclStore::with_source(src);
        store.limits.rights_log = 2;
        let view = store
            .view_at(&sess(), &cid(4), "claire")
            .await
            .unwrap()
            .unwrap();
        assert!(!view.bounds.contains(&cid(2)));
    }

    #[tokio::test]
    async fn merge_side_parent_rename_does_not_create_a_second_move_boundary() {
        let mut src = Hist::linear(4, |_| DIR_CLAIRE);
        src.parents.insert(cid(4), vec![cid(3), cid(2)]);
        for files in src.rights.values_mut() {
            files.push((
                "closed/.permissions".into(),
                "version: 2\ninherit: false\n".into(),
            ));
        }
        src.renames.lock().unwrap().insert(
            cid(4),
            vec![
                CommitRenames {
                    commit: cid(3),
                    parents: vec![cid(2)],
                    renames: vec![("visible".into(), "closed/hidden".into())],
                    edge_renames: vec![vec![("visible".into(), "closed/hidden".into())]],
                },
                CommitRenames {
                    commit: cid(4),
                    parents: vec![cid(3), cid(2)],
                    renames: Vec::new(),
                    edge_renames: vec![
                        Vec::new(),
                        vec![("visible".into(), "closed/hidden".into())],
                    ],
                },
            ],
        );
        let store = AclStore::with_source(src);
        let view = store
            .view_at(&sess(), &cid(4), "claire")
            .await
            .unwrap()
            .unwrap();
        assert!(view.bounds.contains(&cid(3)));
        assert!(!view.bounds.contains(&cid(4)));
    }

    #[tokio::test]
    async fn upstream_failures_refuse_and_are_not_remembered() {
        let store =
            AclStore::with_source(Hist::linear(
                3,
                |i| if i < 2 { DIR_CLOSED } else { DIR_CLAIRE },
            ));
        // Policy-source query failure, for example when a commit is not available yet.
        *store.source().fail_log.lock().unwrap() = true;
        for u in ["claire", "bob"] {
            assert!(matches!(
                store.view_at(&sess(), &cid(3), u).await,
                Err(ViewError::Rules(RulesError::Unavailable(_)))
            ));
        }
        *store.source().fail_log.lock().unwrap() = false;
        // Walk of branch fails: only the identity with a boundary is refused.
        *store.source().fail_walk.lock().unwrap() = true;
        assert!(store
            .view_at(&sess(), &cid(3), "bob")
            .await
            .unwrap()
            .is_some());
        assert!(matches!(
            store.view_at(&sess(), &cid(3), "claire").await,
            Err(ViewError::Rules(RulesError::Unavailable(_)))
        ));
        *store.source().fail_walk.lock().unwrap() = false;
        assert_eq!(
            store
                .view_at(&sess(), &cid(3), "claire")
                .await
                .unwrap()
                .unwrap()
                .bounds,
            vec![cid(2)]
        );
    }

    #[test]
    fn renames_pair_same_content_same_name_first() {
        let s = |p: &str, h: &str| (p.to_string(), h.to_string());
        // Same content: identical filename first, then path order.
        let deleted = vec![s("a/x.md", "h1"), s("a/y.md", "h1"), s("a/z.md", "h2")];
        let added = vec![s("b/y.md", "h1"), s("b/w.md", "h1"), s("b/z.md", "h3")];
        assert_eq!(
            pair_renames(&deleted, &added),
            vec![
                ("a/x.md".to_string(), "b/w.md".to_string()),
                ("a/y.md".to_string(), "b/y.md".to_string()),
            ]
        );
        // More deletions than additions: unmatched deletions are left unpaired.
        assert_eq!(
            pair_renames(&[s("a", "h"), s("b", "h")], &[s("c", "h")]),
            vec![("a".to_string(), "c".to_string())]
        );
        assert!(pair_renames(&[s("a", "h")], &[s("b", "other")]).is_empty());
    }

    /// Source whose files depend on the session's workspace.
    struct PerTenant {
        reads: AtomicUsize,
    }
    impl PolicyStore for PerTenant {
        async fn head(&self, _s: &RepoSession) -> Result<String> {
            Ok(H1.into())
        }
        async fn rules_files(&self, s: &RepoSession, _head: &str) -> Result<(String, Files)> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            // Same tree for both workspaces: only the repo key separates them.
            let rh = if s.tenant.id == "a" {
                RH_OPEN
            } else {
                RH_CLOSED
            };
            Ok(("same-tree".into(), files(rh)))
        }
    }

    #[tokio::test]
    async fn two_tenants_at_the_same_commit_have_distinct_entries() {
        let store = AclStore::new(PerTenant {
            reads: AtomicUsize::new(0),
        });
        let (a, b) = (session("a"), session("b"));
        let ra = store.rules_at(&a, H1).await.unwrap();
        let rb = store.rules_at(&b, H1).await.unwrap();
        assert!(sees_rh(&ra));
        assert!(!sees_rh(&rb));
        assert!(!Arc::ptr_eq(&ra, &rb));
        assert_eq!(store.source().reads.load(Ordering::SeqCst), 2);
        // Each workspace reads back its own cached entry.
        assert!(Arc::ptr_eq(&ra, &store.rules_at(&a, H1).await.unwrap()));
        assert!(Arc::ptr_eq(&rb, &store.rules_at(&b, H1).await.unwrap()));
        assert_eq!(store.source().reads.load(Ordering::SeqCst), 2);
        // Distinct views as well.
        assert!(store.view_at(&a, H1, "claire").await.unwrap().is_some());
        let vb = store.view_at(&b, H1, "claire").await.unwrap().unwrap();
        assert!(vb.filter.contains("exclude"), "{}", vb.filter);
    }

    /// A slow repository does not block reading rules for another repository.
    struct SlowFor(&'static str);
    impl PolicyStore for SlowFor {
        async fn head(&self, _s: &RepoSession) -> Result<String> {
            Ok(H1.into())
        }
        async fn rules_files(&self, s: &RepoSession, _head: &str) -> Result<(String, Files)> {
            if s.tenant.id == self.0 {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }
            Ok(("t".into(), files(RH_OPEN)))
        }
    }

    #[tokio::test]
    async fn slow_repository_does_not_block_others() {
        let store = Arc::new(AclStore::new(SlowFor("slow")));
        let s1 = store.clone();
        let first = tokio::spawn(async move { s1.rules_at(&session("slow"), H1).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let t = std::time::Instant::now();
        assert!(store.rules_at(&session("fast"), H1).await.is_ok());
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        first.abort();
    }

    #[tokio::test]
    async fn move_scan_truncation_is_refused_even_when_main_is_shorter() {
        // Short 2-commit main history, but 4 reachable commits including a side branch.
        // With chain_walk = 3, requesting chain_walk + 1 exposes the 4th commit and fails closed.
        let src = Hist::linear(2, |_| DIR_CLAIRE);
        src.renames.lock().unwrap().insert(
            cid(2),
            vec![
                CommitRenames {
                    commit: cid(2),
                    parents: vec![cid(1), cid(10)],
                    renames: vec![],
                    edge_renames: vec![vec![], vec![]],
                },
                CommitRenames {
                    commit: cid(10),
                    parents: vec![cid(11)],
                    renames: vec![],
                    edge_renames: vec![vec![]],
                },
                CommitRenames {
                    commit: cid(11),
                    parents: vec![cid(1)],
                    renames: vec![],
                    edge_renames: vec![vec![]],
                },
                CommitRenames {
                    commit: cid(1),
                    parents: vec![],
                    renames: vec![],
                    edge_renames: vec![],
                },
            ],
        );
        let mut store = AclStore::with_source(src);
        store.limits.chain_walk = 3;
        assert!(matches!(
            store.view_at(&sess(), &cid(2), "claire").await,
            Err(ViewError::Rules(RulesError::Unavailable(msg)))
                if msg.contains("move scan exceeded limit")
        ));
    }
}
