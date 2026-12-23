//! PolicyStore backed by a local bare main.git repository.
use anyhow::{bail, Result};
use gitacl_core::{
    BranchSnapshot, CommitRenames, FacetPeriods, FacetStore, PeriodRule, PolicyStore, RepoSession,
    RightsLogEntry,
};
use gix::bstr::ByteSlice;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Debug)]
struct SnapshotFlight {
    result: tokio::sync::Mutex<Option<Result<(), String>>>,
    done: Notify,
}

struct SnapshotLeaderGuard {
    flights: Arc<tokio::sync::Mutex<HashMap<String, Arc<SnapshotFlight>>>>,
    key: Option<String>,
    flight: Arc<SnapshotFlight>,
}

impl SnapshotLeaderGuard {
    fn disarm(mut self) {
        self.key = None;
    }
}

impl Drop for SnapshotLeaderGuard {
    fn drop(&mut self) {
        let Some(key) = self.key.take() else { return };
        let flights = self.flights.clone();
        let flight = self.flight.clone();
        tokio::spawn(async move {
            *flight.result.lock().await = Some(Err("snapshot refresh cancelled".to_string()));
            flight.done.notify_waiters();
            flights.lock().await.remove(&key);
        });
    }
}

use crate::layout::MainRepository;
use crate::sync::SyncOptions;

// Only the latest immutable head per repository. Concurrent policy lookups
// share the same bounded rev-list result; never cache errors or symbolic refs.
type RightsLogCache = Arc<Mutex<HashMap<String, (String, usize, Vec<RightsLogEntry>)>>>;

#[derive(Clone, Debug)]
pub struct NativePolicyStore {
    pub root: PathBuf,
    rights_logs: RightsLogCache,
    pub(crate) locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    repos: Arc<Mutex<HashMap<String, Arc<MainRepository>>>>,
    shared_repositories: Option<Arc<Mutex<crate::RepositoryMap>>>,
    facet_engine: Option<crate::FacetEngine>,
    upstream_base: Option<String>,
    sync_options: SyncOptions,
    local_only: bool,
    max_branches: usize,
    snapshot_flights: Arc<tokio::sync::Mutex<HashMap<String, Arc<SnapshotFlight>>>>,
    pending_prunes: Arc<Mutex<HashMap<String, BTreeSet<String>>>>,
}
impl NativePolicyStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            rights_logs: Default::default(),
            locks: Arc::new(Mutex::new(HashMap::new())),
            repos: Arc::new(Mutex::new(HashMap::new())),
            shared_repositories: None,
            facet_engine: None,
            upstream_base: None,
            sync_options: SyncOptions::default(),
            local_only: false,
            max_branches: 1000,
            snapshot_flights: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            pending_prunes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn from_shared(
        root: PathBuf,
        shared_repositories: Arc<Mutex<crate::RepositoryMap>>,
        facet_engine: crate::FacetEngine,
        upstream_base: Option<String>,
        sync_options: SyncOptions,
    ) -> Self {
        Self {
            root,
            rights_logs: Default::default(),
            locks: Arc::new(Mutex::new(HashMap::new())),
            repos: Arc::new(Mutex::new(HashMap::new())),
            shared_repositories: Some(shared_repositories),
            facet_engine: Some(facet_engine),
            upstream_base,
            sync_options,
            local_only: false,
            max_branches: 1000,
            snapshot_flights: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            pending_prunes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_max_branches(mut self, max_branches: usize) -> Self {
        self.max_branches = max_branches.max(1);
        self
    }
    pub fn with_upstream_base(mut self, base: impl Into<String>) -> Self {
        self.upstream_base = Some(base.into());
        self
    }
    pub fn with_sync_options(mut self, options: SyncOptions) -> Self {
        self.sync_options = options;
        self
    }
    pub fn local_only(mut self) -> Self {
        self.local_only = true;
        self
    }
    fn path(&self, s: &RepoSession) -> Result<PathBuf> {
        if !gitacl_core::valid_tenant_id(&s.tenant.id) {
            bail!("invalid tenant identifier");
        }
        if gitacl_core::RepoPath::parse(&s.tenant.repo).is_none() {
            bail!("invalid repository identifier");
        }
        if self.root.file_name().and_then(|v| v.to_str()) == Some("main.git") {
            Ok(self.root.clone())
        } else {
            Ok(self
                .root
                .join(&s.tenant.id)
                .join(&s.tenant.repo)
                .join("main.git"))
        }
    }
    fn main_repository(&self, s: &RepoSession) -> Result<Arc<MainRepository>> {
        let key = s.cache_key().as_str().to_owned();
        if let Some(shared) = &self.shared_repositories {
            let mut repos = shared.lock().expect("repository map poisoned");
            if let Some((main, facet)) = repos.get(&key) {
                if crate::main_repo_intact(main.path()) {
                    let main = main.clone();
                    if crate::facet_repo_intact(facet.path()) {
                        return Ok(main);
                    }
                    drop(repos);
                    let rebuilt_facet = crate::layout::FacetRepository::new(&main)
                        .map_err(|_| anyhow::anyhow!("facet repository unavailable"))?;
                    let mut all = shared.lock().expect("repository map poisoned");
                    all.insert(key, (main.clone(), Arc::new(rebuilt_facet)));
                    return Ok(main);
                }
                repos.remove(&key);
            }
        }
        {
            let mut repos = self.repos.lock().expect("repository map poisoned");
            if let Some(repo) = repos.get(&key) {
                if crate::main_repo_intact(repo.path()) {
                    return Ok(repo.clone());
                }
                repos.remove(&key);
            }
        }
        let repo = Arc::new(
            MainRepository::new(self.root.clone(), &s.tenant.id, &s.tenant.repo)
                .map_err(|_| anyhow::anyhow!("main repository unavailable"))?,
        );
        self.repos
            .lock()
            .expect("repository map poisoned")
            .insert(key.clone(), repo.clone());
        if let Some(shared) = &self.shared_repositories {
            let mut all = shared.lock().expect("repository map poisoned");
            if let Some((main, facet)) = all.get(&key) {
                if crate::main_repo_intact(main.path()) && crate::facet_repo_intact(facet.path()) {
                    return Ok(main.clone());
                }
            }
            let facet = crate::layout::FacetRepository::new(&repo)
                .map_err(|_| anyhow::anyhow!("facet repository unavailable"))?;
            all.insert(key, (repo.clone(), Arc::new(facet)));
        }
        Ok(repo)
    }

    fn cap_heads(
        &self,
        heads: BTreeMap<String, String>,
        _default_branch: &str,
    ) -> Result<BTreeMap<String, String>> {
        if heads.len() > self.max_branches {
            bail!("branches ceiling")
        }
        Ok(heads)
    }
    fn remote(&self, s: &RepoSession) -> String {
        self.upstream_base
            .as_ref()
            .map(|base| format!("{}/{}.git", base.trim_end_matches('/'), s.tenant.repo))
            .unwrap_or_else(|| s.repo_url())
    }
    fn options(&self, s: &RepoSession) -> SyncOptions {
        let mut options = self.sync_options.clone();
        options.max_branches = self.max_branches;
        options.authorization = s.upstream.authorization.clone();
        options
    }
    fn engine_error(error: crate::EngineError) -> anyhow::Error {
        match error {
            crate::EngineError::UpstreamDenied(code) => {
                anyhow::Error::new(gitacl_core::UpstreamDenied(code))
            }
            other => anyhow::anyhow!(other.to_string()),
        }
    }
    async fn remote_heads(&self, s: &RepoSession) -> Result<BTreeMap<String, gitacl_core::Oid>> {
        let remote = self.remote(s);
        crate::sync::ls_remote_heads(&remote, s.tenant.default_branch(), &self.options(s))
            .await
            .map_err(Self::engine_error)
    }
    async fn ensure_synced(&self, s: &RepoSession) -> Result<Arc<MainRepository>> {
        let main = self.main_repository(s)?;
        let branch = s.tenant.default_branch();
        let heads = self.remote_heads(s).await?;
        let local = self.local_heads(s)?;
        if heads.is_empty() {
            if local.contains_key(branch) {
                let _ = self.run(s, &["update-ref", "-d", &format!("refs/heads/{branch}")]);
            }
            self.prune_deleted_facets(s, &[], &heads).await;
            return Ok(main);
        }
        let needs_fetch = local.len() != heads.len()
            || heads
                .iter()
                .any(|(branch, head)| local.get(branch) != Some(&head.to_hex()));
        if needs_fetch {
            let report = crate::sync::sync_main_with_options(
                &main,
                &self.remote(s),
                branch,
                &self.options(s),
            )
            .await
            .map_err(Self::engine_error)?;
            self.prune_deleted_facets(s, &report.removed_branches, &heads)
                .await;
        } else {
            self.prune_deleted_facets(s, &[], &heads).await;
        }
        Ok(main)
    }

    async fn prune_deleted_facets(
        &self,
        s: &RepoSession,
        branches: &[String],
        heads: &BTreeMap<String, gitacl_core::Oid>,
    ) {
        let key = s.cache_key().as_str().to_string();
        let candidates = {
            let mut pending = self.pending_prunes.lock().expect("prune lock poisoned");
            let entry = pending.entry(key.clone()).or_default();
            entry.extend(
                branches
                    .iter()
                    .filter(|branch| !heads.contains_key(*branch))
                    .cloned(),
            );
            entry.retain(|branch| !heads.contains_key(branch));
            entry.iter().cloned().collect::<Vec<_>>()
        };
        if candidates.is_empty() {
            return;
        }
        let Some(shared) = &self.shared_repositories else {
            return;
        };
        let Some(engine) = &self.facet_engine else {
            return;
        };
        let facets = shared
            .lock()
            .expect("repository map poisoned")
            .get(&key)
            .map(|(_, facets)| facets.clone());
        let Some(facets) = facets else {
            return;
        };
        let path = facets.path().to_path_buf();
        let hashes = match tokio::task::spawn_blocking(move || {
            let output = crate::git_command()
                .arg("--git-dir")
                .arg(path)
                .args(["for-each-ref", "--format=%(refname)", "refs/facets-meta"])
                .output()
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err("facet metadata enumeration failed".to_string());
            }
            Ok::<_, String>(
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter_map(|reference| {
                        reference
                            .strip_prefix("refs/facets-meta/")
                            .and_then(|value| value.split('/').next())
                            .and_then(|value| gitacl_core::Sha256::from_hex(value).ok())
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .await
        {
            Ok(Ok(hashes)) => hashes,
            Ok(Err(_error)) => {
                tracing::warn!(
                    error_kind = "facet_branch_prune_failed",
                    "facet branch prune skipped"
                );
                return;
            }
            Err(_error) => {
                tracing::warn!(
                    error_kind = "facet_branch_prune_failed",
                    "facet branch prune skipped"
                );
                return;
            }
        };
        let mut failed = BTreeSet::new();
        for hash in hashes {
            let facet_key = gitacl_core::FacetKey {
                repo: s.cache_key(),
                filter_hash: hash,
            };
            for branch in &candidates {
                if let Err(error) = engine.prune_facet_branch(&facet_key, branch).await {
                    tracing::warn!(
                        error_kind = "facet_branch_prune_failed",
                        "facet branch prune skipped"
                    );
                    let _ = error;
                    failed.insert(branch.clone());
                }
            }
        }
        let mut pending = self.pending_prunes.lock().expect("prune lock poisoned");
        let entry = pending.entry(key.clone()).or_default();
        for branch in &candidates {
            if !failed.contains(branch) {
                entry.remove(branch);
            }
        }
        entry.extend(failed);
        if entry.is_empty() {
            pending.remove(&key);
        }
    }

    async fn shared_ensure_synced(&self, s: &RepoSession) -> Result<Arc<MainRepository>> {
        let key = s.cache_key().as_str().to_string();
        let (flight, leader) = {
            let mut flights = self.snapshot_flights.lock().await;
            if let Some(flight) = flights.get(&key) {
                (flight.clone(), false)
            } else {
                let flight = Arc::new(SnapshotFlight {
                    result: tokio::sync::Mutex::new(None),
                    done: Notify::new(),
                });
                flights.insert(key.clone(), flight.clone());
                (flight, true)
            }
        };
        if leader {
            let guard = SnapshotLeaderGuard {
                flights: self.snapshot_flights.clone(),
                key: Some(key.clone()),
                flight: flight.clone(),
            };
            let result = self.ensure_synced(s).await;
            let status = result.as_ref().map(|_| ()).map_err(|e| e.to_string());
            *flight.result.lock().await = Some(status);
            flight.done.notify_waiters();
            self.snapshot_flights.lock().await.remove(&key);
            guard.disarm();
            result
        } else {
            loop {
                let notified = flight.done.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if let Some(result) = flight.result.lock().await.clone() {
                    result.map_err(anyhow::Error::msg)?;
                    return self.main_repository(s);
                }
                notified.await;
            }
        }
    }
    fn local_heads(&self, s: &RepoSession) -> Result<BTreeMap<String, String>> {
        let out = self.run(
            s,
            &[
                "for-each-ref",
                "--format=%(refname:strip=2) %(objectname)",
                "refs/heads",
            ],
        )?;
        let mut heads = BTreeMap::new();
        for line in String::from_utf8(out)?.lines() {
            let mut fields = line.split_ascii_whitespace();
            if let (Some(branch), Some(head)) = (fields.next(), fields.next()) {
                if gitacl_core::fsutil::valid_head_name(branch) && Self::valid_oid(head) {
                    heads.insert(branch.to_string(), head.to_string());
                }
            }
        }
        Ok(heads)
    }
    fn run(&self, s: &RepoSession, args: &[&str]) -> Result<Vec<u8>> {
        let out = crate::git_command()
            .arg("--git-dir")
            .arg(self.path(s)?)
            .args(args)
            .output()?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            bail!("git operation failed")
        }
    }
    fn open(&self, s: &RepoSession) -> Result<gix::Repository> {
        Ok(gix::open(self.path(s)?)?)
    }
    fn valid_oid(v: &str) -> bool {
        v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())
    }
}
pub(crate) fn commits_share_ancestor(
    repo: &gix::Repository,
    left: gix::ObjectId,
    right: gix::ObjectId,
) -> Result<bool> {
    if left == right {
        return Ok(true);
    }
    const MAX_VISITS: usize = 200_000;
    let mut seen_left = std::collections::HashSet::from([left]);
    let mut seen_right = std::collections::HashSet::from([right]);
    let mut queue_left = std::collections::VecDeque::from([left]);
    let mut queue_right = std::collections::VecDeque::from([right]);
    let mut visits = 0usize;

    while !queue_left.is_empty() || !queue_right.is_empty() {
        if let Some(current) = queue_left.pop_front() {
            visits += 1;
            if visits > MAX_VISITS {
                bail!("common ancestor search exceeded visit limit");
            }
            let commit = repo.find_commit(current)?;
            for parent in commit.parent_ids() {
                let parent_id = parent.detach();
                if seen_right.contains(&parent_id) {
                    return Ok(true);
                }
                if seen_left.insert(parent_id) {
                    queue_left.push_back(parent_id);
                }
            }
        }
        if let Some(current) = queue_right.pop_front() {
            visits += 1;
            if visits > MAX_VISITS {
                bail!("common ancestor search exceeded visit limit");
            }
            let commit = repo.find_commit(current)?;
            for parent in commit.parent_ids() {
                let parent_id = parent.detach();
                if seen_left.contains(&parent_id) {
                    return Ok(true);
                }
                if seen_right.insert(parent_id) {
                    queue_right.push_back(parent_id);
                }
            }
        }
    }
    Ok(false)
}

fn native_period_rule(rule: &PeriodRule) -> acl::NativePeriodRule {
    acl::NativePeriodRule {
        start_main: rule.start_main.map(|v| v.to_hex()),
        include_dirs: rule.include_dirs.clone(),
        include_files: rule.include_files.clone(),
        exclude_paths: rule.exclude_paths.clone(),
        history_no_splice: rule.history_no_splice,
    }
}

fn tree_has_visible_path(
    repo: &gix::Repository,
    id: gix::ObjectId,
    prefix: &mut Vec<u8>,
    rule: &acl::NativePeriodRule,
) -> Result<bool> {
    let tree = repo.find_tree(id)?;
    for entry in tree.decode()?.entries {
        let old = prefix.len();
        prefix.extend_from_slice(entry.filename.as_bytes());
        if entry.mode.is_tree() {
            if let Some(dir) = utf8_historical_path(prefix)? {
                if rule.may_have_visible_descendants(&dir) {
                    prefix.push(b'/');
                    let found = tree_has_visible_path(repo, entry.oid.to_owned(), prefix, rule)?;
                    prefix.truncate(old);
                    if found {
                        return Ok(true);
                    }
                }
            }
            prefix.truncate(old);
        } else {
            let visible =
                utf8_historical_path(prefix)?.is_some_and(|path| rule.matches_path(&path));
            prefix.truncate(old);
            if visible {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn is_policy_path(path: &[u8]) -> bool {
    path == b".permissions" || path.ends_with(b"/.permissions") || path.starts_with(b".org/")
}

/// Convert a historical tree path without manufacturing replacement characters. Ordinary
/// non-UTF-8 paths are ignored by string-based history views, while malformed policy paths fail
/// closed because they cannot be parsed safely as ACL files.
fn utf8_historical_path(path: &[u8]) -> Result<Option<String>> {
    match std::str::from_utf8(path) {
        Ok(path) => Ok(Some(path.to_owned())),
        Err(error) if is_policy_path(path) => Err(anyhow::Error::new(
            gitacl_core::InvalidPolicyFile(format!("non-UTF-8 policy path: {error}")),
        )),
        Err(_) => Ok(None),
    }
}
type TreeEntries = Vec<(String, Vec<u8>, gix::ObjectId)>;

fn walk_tree_paths(
    repo: &gix::Repository,
    id: gix::ObjectId,
    prefix: &mut Vec<u8>,
    out: &mut Vec<(String, gix::ObjectId)>,
) -> Result<()> {
    let tree = repo.find_tree(id)?;
    for entry in tree.decode()?.entries {
        let old = prefix.len();
        prefix.extend_from_slice(entry.filename.as_bytes());
        if entry.mode.is_tree() {
            prefix.push(b'/');
            walk_tree_paths(repo, entry.oid.to_owned(), prefix, out)?;
            prefix.truncate(old);
        } else {
            if let Some(path) = utf8_historical_path(prefix)? {
                out.push((path, entry.oid.to_owned()));
            }
            prefix.truncate(old);
        }
    }
    Ok(())
}
fn walk_policy_tree(
    repo: &gix::Repository,
    id: gix::ObjectId,
    prefix: &mut Vec<u8>,
    out: &mut TreeEntries,
) -> Result<()> {
    let tree = repo.find_tree(id)?;
    for entry in tree.decode()?.entries {
        let old = prefix.len();
        prefix.extend_from_slice(entry.filename.as_bytes());
        if entry.mode.is_tree() {
            prefix.push(b'/');
            walk_policy_tree(repo, entry.oid.to_owned(), prefix, out)?;
            prefix.truncate(old);
        } else {
            if is_policy_path(prefix) {
                let path = std::str::from_utf8(prefix)
                    .map_err(|error| {
                        anyhow::Error::new(gitacl_core::InvalidPolicyFile(format!(
                            "non-UTF-8 policy path: {error}"
                        )))
                    })?
                    .to_owned();
                if !acl::is_policy_file(&path) {
                    prefix.truncate(old);
                    continue;
                }
                if !entry.mode.is_blob() {
                    return Err(anyhow::Error::new(gitacl_core::InvalidPolicyFile(format!(
                        "{path}: symlinks and submodules are not valid policy files"
                    ))));
                }
                let header = repo.find_header(entry.oid.to_owned())?;
                if header.size() > acl::MAX_RIGHTS_FILE_BYTES {
                    return Err(anyhow::Error::new(gitacl_core::InvalidPolicyFile(format!(
                        "{path}: permission file is {} bytes, limit {} bytes",
                        header.size(),
                        acl::MAX_RIGHTS_FILE_BYTES
                    ))));
                }
                let body = repo.find_blob(entry.oid.to_owned())?.data.clone();
                if std::str::from_utf8(&body).is_err() {
                    return Err(anyhow::Error::new(gitacl_core::InvalidPolicyFile(format!(
                        "{path}: unreadable permission file: UTF-8 encoding expected"
                    ))));
                }
                out.push((path, body, entry.oid.to_owned()));
            }
            prefix.truncate(old);
        }
    }
    Ok(())
}
fn commit_id(repo: &gix::Repository, head: &str) -> Result<gix::ObjectId> {
    let id = gix::ObjectId::from_hex(head.as_bytes())?;
    let commit = repo.find_commit(id)?;
    Ok(commit.tree_id()?.detach())
}

fn collect_tree_blobs(
    repo: &gix::Repository,
    tree_id: gix::ObjectId,
    prefix: &mut Vec<u8>,
    out: &mut Vec<(String, String)>,
) -> Result<()> {
    let tree = repo.find_tree(tree_id)?;
    for entry in tree.decode()?.entries {
        let old_len = prefix.len();
        prefix.extend_from_slice(entry.filename.as_bytes());
        if entry.mode.is_tree() {
            prefix.push(b'/');
            collect_tree_blobs(repo, entry.oid.to_owned(), prefix, out)?;
        } else {
            if let Some(path) = utf8_historical_path(prefix)? {
                out.push((path, entry.oid.to_owned().to_hex().to_string()));
            }
        }
        prefix.truncate(old_len);
    }
    Ok(())
}

/// Compare two Git tree entries using Git's on-disk tree order (`base_name_compare`):
/// directories sort as if their name ended with `/`, so `foo.txt` precedes directory `foo/`.
fn cmp_git_tree_entry(
    a_name: &[u8],
    a_is_tree: bool,
    b_name: &[u8],
    b_is_tree: bool,
) -> std::cmp::Ordering {
    let min = a_name.len().min(b_name.len());
    match a_name[..min].cmp(&b_name[..min]) {
        std::cmp::Ordering::Equal => {
            let a_next = if a_name.len() > min {
                a_name[min]
            } else if a_is_tree {
                b'/'
            } else {
                0
            };
            let b_next = if b_name.len() > min {
                b_name[min]
            } else if b_is_tree {
                b'/'
            } else {
                0
            };
            a_next.cmp(&b_next)
        }
        other => other,
    }
}

/// Collect exact deletions and additions for one tree edge without walking unchanged trees.
/// Entries are sorted in Git's tree order (directories sorted with a virtual trailing `/`), so a
/// two-pointer merge visits only changed subtrees. In-place blob modifications are deliberately
/// ignored because they are neither a deletion nor an addition for exact rename detection.
fn diff_trees(
    repo: &gix::Repository,
    parent_tree: gix::ObjectId,
    child_tree: gix::ObjectId,
    prefix: &mut Vec<u8>,
    deleted: &mut Vec<(String, String)>,
    added: &mut Vec<(String, String)>,
) -> Result<()> {
    if parent_tree == child_tree {
        return Ok(());
    }
    let parent_object = repo.find_tree(parent_tree)?;
    let child_object = repo.find_tree(child_tree)?;
    let parent = parent_object.decode()?.entries;
    let child = child_object.decode()?.entries;
    let mut before = 0;
    let mut after = 0;
    while before < parent.len() || after < child.len() {
        match (parent.get(before), child.get(after)) {
            (Some(old), Some(new)) => match cmp_git_tree_entry(
                old.filename.as_bytes(),
                old.mode.is_tree(),
                new.filename.as_bytes(),
                new.mode.is_tree(),
            ) {
                std::cmp::Ordering::Less => {
                    collect_entry(
                        repo,
                        old.filename.as_bytes(),
                        old.oid.to_owned(),
                        old.mode.is_tree(),
                        prefix,
                        deleted,
                    )?;
                    before += 1;
                }
                std::cmp::Ordering::Greater => {
                    collect_entry(
                        repo,
                        new.filename.as_bytes(),
                        new.oid.to_owned(),
                        new.mode.is_tree(),
                        prefix,
                        added,
                    )?;
                    after += 1;
                }
                std::cmp::Ordering::Equal => {
                    let old_is_tree = old.mode.is_tree();
                    let new_is_tree = new.mode.is_tree();
                    let old_is_blob = !old_is_tree;
                    let new_is_blob = !new_is_tree;
                    if old.oid == new.oid && old_is_tree == new_is_tree {
                        // Equal entries, including equal subtrees, need no descent.
                    } else if old_is_tree && new_is_tree {
                        let old_len = prefix.len();
                        prefix.extend_from_slice(old.filename.as_bytes());
                        prefix.push(b'/');
                        diff_trees(
                            repo,
                            old.oid.to_owned(),
                            new.oid.to_owned(),
                            prefix,
                            deleted,
                            added,
                        )?;
                        prefix.truncate(old_len);
                    } else if old_is_blob && new_is_blob {
                        // A modification at the same path is not a move candidate.
                    } else {
                        collect_entry(
                            repo,
                            old.filename.as_bytes(),
                            old.oid.to_owned(),
                            old_is_tree,
                            prefix,
                            deleted,
                        )?;
                        collect_entry(
                            repo,
                            new.filename.as_bytes(),
                            new.oid.to_owned(),
                            new_is_tree,
                            prefix,
                            added,
                        )?;
                    }
                    before += 1;
                    after += 1;
                }
            },
            (Some(old), None) => {
                collect_entry(
                    repo,
                    old.filename.as_bytes(),
                    old.oid.to_owned(),
                    old.mode.is_tree(),
                    prefix,
                    deleted,
                )?;
                before += 1;
            }
            (None, Some(new)) => {
                collect_entry(
                    repo,
                    new.filename.as_bytes(),
                    new.oid.to_owned(),
                    new.mode.is_tree(),
                    prefix,
                    added,
                )?;
                after += 1;
            }
            (None, None) => break,
        }
    }
    Ok(())
}

fn collect_entry(
    repo: &gix::Repository,
    filename: &[u8],
    oid: gix::ObjectId,
    is_tree: bool,
    prefix: &mut Vec<u8>,
    out: &mut Vec<(String, String)>,
) -> Result<()> {
    let old_len = prefix.len();
    prefix.extend_from_slice(filename);
    if is_tree {
        prefix.push(b'/');
        collect_tree_blobs(repo, oid, prefix, out)?;
    } else {
        if let Some(path) = utf8_historical_path(prefix)? {
            out.push((path, oid.to_hex().to_string()));
        }
    }
    prefix.truncate(old_len);
    Ok(())
}

fn rename_pairs_for_edge(
    repo: &gix::Repository,
    parent_tree: Option<gix::ObjectId>,
    commit_tree: gix::ObjectId,
) -> Result<Vec<(String, String)>> {
    let mut deleted = Vec::new();
    let mut added = Vec::new();
    if let Some(parent_tree) = parent_tree {
        diff_trees(
            repo,
            parent_tree,
            commit_tree,
            &mut Vec::new(),
            &mut deleted,
            &mut added,
        )?;
    } else {
        collect_tree_blobs(repo, commit_tree, &mut Vec::new(), &mut added)?;
    }
    Ok(gitacl_core::pair_renames(&deleted, &added))
}

fn in_process_renames(
    repo: &gix::Repository,
    commits: Vec<(String, Vec<String>)>,
) -> Result<Vec<CommitRenames>> {
    let mut result = Vec::with_capacity(commits.len());
    for (commit, parents) in commits {
        let commit_id = gix::ObjectId::from_hex(commit.as_bytes())?;
        let commit_tree = repo.find_commit(commit_id)?.tree_id()?.detach();
        let mut edge_renames = Vec::with_capacity(parents.len().max(1));
        if parents.is_empty() {
            edge_renames.push(rename_pairs_for_edge(repo, None, commit_tree)?);
        } else {
            for parent in &parents {
                let parent_id = gix::ObjectId::from_hex(parent.as_bytes())?;
                let parent_tree = repo.find_commit(parent_id)?.tree_id()?.detach();
                edge_renames.push(rename_pairs_for_edge(repo, Some(parent_tree), commit_tree)?);
            }
        }
        let renames = edge_renames.first().cloned().unwrap_or_default();
        result.push(CommitRenames {
            commit,
            parents,
            renames,
            edge_renames,
        });
    }
    Ok(result)
}
impl PolicyStore for NativePolicyStore {
    async fn tags(&self, s: &RepoSession) -> Result<Vec<gitacl_core::RemoteTag>> {
        if self.local_only {
            return Ok(Vec::new());
        }
        crate::tags::list_remote(&self.remote(s), &self.options(s))
            .await
            .map_err(Self::engine_error)
    }

    async fn fetch_tag_objects(
        &self,
        s: &RepoSession,
        wanted: &[gitacl_core::Oid],
        listed: &BTreeSet<gitacl_core::Oid>,
    ) -> Result<()> {
        let main = self.main_repository(s)?;
        crate::tags::fetch_tag_objects(&main, &self.remote(s), &self.options(s), wanted, listed)
            .await
            .map_err(Self::engine_error)
    }

    fn purge_repo(
        &self,
        tenant_id: &str,
        repository: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send {
        let this = self.clone();
        let key = format!("{tenant_id}\0{repository}");
        async move {
            this.repos
                .lock()
                .map_err(|_| "policy repository cache lock poisoned".to_string())?
                .remove(&key);
            this.locks
                .lock()
                .map_err(|_| "policy lock cache lock poisoned".to_string())?
                .remove(&key);
            this.rights_logs
                .lock()
                .expect("rights log lock")
                .remove(&key);
            this.pending_prunes
                .lock()
                .expect("prune lock poisoned")
                .remove(&key);
            this.snapshot_flights.lock().await.remove(&key);
            Ok(())
        }
    }

    fn purge_tenant(
        &self,
        tenant_id: &str,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send {
        let this = self.clone();
        let prefix = format!("{tenant_id}\0");
        async move {
            this.rights_logs
                .lock()
                .expect("rights log lock")
                .retain(|key, _| !key.starts_with(&prefix));
            this.pending_prunes
                .lock()
                .expect("prune lock poisoned")
                .retain(|key, _| !key.starts_with(&prefix));
            let keys = this
                .repos
                .lock()
                .map_err(|_| "policy repository cache lock poisoned".to_string())?
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>();
            this.repos
                .lock()
                .map_err(|_| "policy repository cache lock poisoned".to_string())?
                .retain(|key, _| !key.starts_with(&prefix));
            this.locks
                .lock()
                .map_err(|_| "policy lock cache lock poisoned".to_string())?
                .retain(|key, _| !key.starts_with(&prefix));
            let mut flights = this.snapshot_flights.lock().await;
            for key in keys {
                flights.remove(&key);
            }
            flights.retain(|key, _| !key.starts_with(&prefix));
            Ok(())
        }
    }

    fn branches(
        &self,
        s: &RepoSession,
    ) -> impl std::future::Future<Output = Result<BranchSnapshot>> + Send {
        let me = self.clone();
        let tenant = s.tenant.clone();
        async move {
            if !me.local_only {
                me.shared_ensure_synced(s).await?;
            }
            let out = me.run(
                s,
                &[
                    "for-each-ref",
                    "--format=%(refname:strip=2) %(objectname)",
                    "refs/heads",
                ],
            )?;
            let mut heads = std::collections::BTreeMap::new();
            for l in String::from_utf8(out)?.lines() {
                let mut p = l.split_ascii_whitespace();
                if let (Some(b), Some(o)) = (p.next(), p.next()) {
                    if gitacl_core::fsutil::valid_head_name(b) && Self::valid_oid(o) {
                        heads.insert(b.to_string(), o.to_string());
                    }
                }
            }
            if !heads.contains_key(tenant.default_branch()) {
                bail!("default branch missing")
            }
            heads = me.cap_heads(heads, tenant.default_branch())?;
            Ok(BranchSnapshot { heads })
        }
    }
    fn branches_locked(
        &self,
        s: &RepoSession,
    ) -> impl std::future::Future<Output = Result<BranchSnapshot>> + Send {
        let me = self.clone();
        let default_branch = s.tenant.default_branch().to_string();
        async move {
            if !me.local_only {
                me.ensure_synced(s).await?;
            }
            let heads = me.local_heads(s)?;
            if !heads.contains_key(&default_branch) {
                bail!("default branch missing")
            }
            let heads = me.cap_heads(heads, &default_branch)?;
            Ok(BranchSnapshot { heads })
        }
    }
    fn branches_only(
        &self,
        s: &RepoSession,
    ) -> impl std::future::Future<Output = Result<BranchSnapshot>> + Send {
        let me = self.clone();
        async move {
            if me.local_only {
                me.branches(s).await
            } else {
                let heads = me.remote_heads(s).await?;
                if !heads.contains_key(s.tenant.default_branch()) {
                    bail!("default branch missing")
                }
                let heads = heads.into_iter().map(|(b, o)| (b, o.to_hex())).collect();
                Ok(BranchSnapshot {
                    heads: me.cap_heads(heads, s.tenant.default_branch())?,
                })
            }
        }
    }
    fn head(&self, s: &RepoSession) -> impl std::future::Future<Output = Result<String>> + Send {
        let me = self.clone();
        let branch = s.tenant.default_branch().to_string();
        async move {
            if !me.local_only {
                me.ensure_synced(s).await?;
            }
            let out = me.run(s, &["rev-parse", &format!("refs/heads/{branch}")])?;
            let h = String::from_utf8(out)?.trim().to_string();
            if !Self::valid_oid(&h) {
                bail!("invalid head")
            }
            Ok(h)
        }
    }
    fn head_locked(
        &self,
        s: &RepoSession,
    ) -> impl std::future::Future<Output = Result<String>> + Send {
        let me = self.clone();
        let branch = s.tenant.default_branch().to_string();
        async move {
            if !me.local_only {
                me.ensure_synced(s).await?;
            }
            let out = me.run(s, &["rev-parse", &format!("refs/heads/{branch}")])?;
            let h = String::from_utf8(out)?.trim().to_string();
            if !Self::valid_oid(&h) {
                bail!("invalid head")
            }
            Ok(h)
        }
    }
    fn head_only(
        &self,
        s: &RepoSession,
    ) -> impl std::future::Future<Output = Result<String>> + Send {
        let me = self.clone();
        async move {
            if me.local_only {
                me.head(s).await
            } else {
                let heads = me.remote_heads(s).await?;
                heads
                    .get(s.tenant.default_branch())
                    .map(|h| h.to_hex())
                    .ok_or_else(|| anyhow::anyhow!("default branch missing"))
            }
        }
    }
    fn rules_files(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> impl std::future::Future<Output = Result<(String, Vec<(String, String)>)>> + Send {
        let me = self.clone();
        let h = head.to_string();
        async move {
            if !Self::valid_oid(&h) {
                bail!("invalid head")
            }
            let repo = me.open(s)?;
            let tree = commit_id(&repo, &h)?;
            let mut entries = Vec::new();
            walk_policy_tree(&repo, tree, &mut Vec::new(), &mut entries)?;
            let mut canonical_entries = Vec::new();
            let mut files = Vec::new();
            for (path, body, oid) in entries {
                canonical_entries.push((path.clone(), oid, body.clone()));
                files.push((path, String::from_utf8(body)?));
            }
            canonical_entries.sort_by(|a, b| a.0.cmp(&b.0));
            let mut canonical = Vec::new();
            for (path, oid, _) in canonical_entries {
                canonical.extend_from_slice(path.as_bytes());
                canonical.push(0);
                canonical.extend_from_slice(oid.as_bytes());
                canonical.push(0);
            }
            let hash = sha2::Digest::finalize(sha2::Sha256::new_with_prefix(canonical));
            files.sort_by(|a, b| a.0.cmp(&b.0));
            Ok((hex::encode(hash), files))
        }
    }
    fn rules_files_of(
        &self,
        s: &RepoSession,
        filtered: &str,
    ) -> impl std::future::Future<Output = Result<(String, Vec<(String, String)>)>> + Send {
        self.rules_files(s, filtered)
    }
    fn rights_log(
        &self,
        s: &RepoSession,
        head: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<RightsLogEntry>>> + Send {
        let me = self.clone();
        let h = head.to_string();
        async move {
            let key = s.cache_key().as_str().to_owned();
            if gitacl_core::is_commit_id(&h) {
                if let Some((cached, _count, entries)) = me
                    .rights_logs
                    .lock()
                    .expect("rights log lock")
                    .get(&key)
                    .cloned()
                    .filter(|(cached, count, _)| cached == &h && *count == limit)
                {
                    let _ = cached;
                    return Ok(entries);
                }
            }
            // Path-limited log yields the policy commits. Read their original parent columns
            // directly from the local object database so one query does not spawn a subprocess
            // per commit. This preserves merge parents, adoption roots, and unrelated parent
            // edges while retaining the resolved main-tree diff.
            let n = limit.to_string();
            let out = me.run(
                s,
                &[
                    "log",
                    "--first-parent",
                    "--format=%H",
                    &format!("--max-count={n}"),
                    &h,
                    "--",
                    ".org",
                    ".permissions",
                    ":(glob)**/.permissions",
                ],
            )?;
            let repo = me.open(s)?;
            let mut result = Vec::new();
            for commit in String::from_utf8(out)?
                .lines()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                let id = gix::ObjectId::from_hex(commit.as_bytes())?;
                let commit_object = repo.find_commit(id)?;
                let parents = commit_object
                    .parent_ids()
                    .map(|parent| parent.to_owned().to_hex().to_string())
                    .collect();
                result.push(RightsLogEntry {
                    filtered: commit.to_string(),
                    original: commit.to_string(),
                    parents,
                });
            }
            if gitacl_core::is_commit_id(&h) {
                me.rights_logs
                    .lock()
                    .expect("rights log lock")
                    .insert(key, (h, limit, result.clone()));
            }
            Ok(result)
        }
    }

    fn first_parent_history(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<(String, Vec<String>)>>> + Send {
        let me = self.clone();
        let h = from.to_string();
        async move {
            let n = limit.to_string();
            let out = me.run(
                s,
                &[
                    "rev-list",
                    "--first-parent",
                    "--parents",
                    &format!("--max-count={n}"),
                    &h,
                ],
            )?;
            Ok(String::from_utf8(out)?
                .lines()
                .map(|l| {
                    let mut p = l.split_whitespace();
                    (
                        p.next().unwrap_or_default().to_string(),
                        p.map(str::to_string).collect(),
                    )
                })
                .collect())
        }
    }
    fn has_common_ancestor(
        &self,
        s: &RepoSession,
        left: &str,
        right: &str,
    ) -> impl std::future::Future<Output = Result<bool>> + Send {
        let path = self.path(s);
        let left = left.to_string();
        let right = right.to_string();
        async move {
            let path = path?;
            tokio::task::spawn_blocking(move || {
                let repo = gix::open(path)?;
                let left_id = gix::ObjectId::from_hex(left.as_bytes())?;
                let right_id = gix::ObjectId::from_hex(right.as_bytes())?;
                commits_share_ancestor(&repo, left_id, right_id)
            })
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
        }
    }
    fn has_visible_source_path(
        &self,
        s: &RepoSession,
        head: &str,
        periods: &FacetPeriods,
    ) -> impl std::future::Future<Output = Result<bool>> + Send {
        let path = self.path(s);
        let head = head.to_string();
        let periods = periods.clone();
        async move {
            let path = path?;
            tokio::task::spawn_blocking(move || {
                let Some(first_rule) = periods.rules.first() else {
                    return Ok(false);
                };
                let repo = gix::open(path)?;
                let target = gitacl_core::Oid::from_hex(&head).map_err(anyhow::Error::msg)?;
                let target_id = gix::ObjectId::from_hex(head.as_bytes())?;
                let rule = periods
                    .rules
                    .iter()
                    .rfind(|rule| {
                        rule.start_main
                            .is_none_or(|start| crate::project::is_ancestor(&repo, start, target))
                    })
                    .unwrap_or(first_rule);
                let commit = repo.find_commit(target_id)?;
                let tree = commit.tree_id()?.detach();
                let native = native_period_rule(rule);
                tree_has_visible_path(&repo, tree, &mut Vec::new(), &native)
            })
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
        }
    }
    fn exact_renames_at(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<CommitRenames>>> + Send {
        let me = self.clone();
        let h = from.to_string();
        async move {
            let n = limit.to_string();
            let out = me.run(
                s,
                &[
                    "rev-list",
                    "--first-parent",
                    "--parents",
                    &format!("--max-count={n}"),
                    &h,
                ],
            )?;
            let commits = String::from_utf8(out)?
                .lines()
                .map(|line| {
                    let mut fields = line.split_whitespace();
                    (
                        fields.next().unwrap_or_default().to_string(),
                        fields.map(str::to_string).collect(),
                    )
                })
                .collect();
            let repo = me.open(s)?;
            in_process_renames(&repo, commits)
        }
    }
    fn dag_renames_at(
        &self,
        s: &RepoSession,
        from: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<CommitRenames>>> + Send {
        let me = self.clone();
        let h = from.to_string();
        async move {
            let n = limit.to_string();
            let out = me.run(
                s,
                &["rev-list", "--parents", &format!("--max-count={n}"), &h],
            )?;
            let mut commits = Vec::new();
            for line in String::from_utf8(out)?.lines() {
                let mut fields = line.split_whitespace();
                let Some(commit) = fields.next() else {
                    continue;
                };
                commits.push((
                    commit.to_string(),
                    fields.map(str::to_string).collect::<Vec<_>>(),
                ));
            }
            let repo = me.open(s)?;
            in_process_renames(&repo, commits)
        }
    }
    fn all_paths_at(
        &self,
        s: &RepoSession,
        head: &str,
    ) -> impl std::future::Future<Output = Result<Vec<String>>> + Send {
        let me = self.clone();
        let h = head.to_string();
        async move {
            let repo = me.open(s)?;
            let tree = commit_id(&repo, &h)?;
            let mut entries = Vec::new();
            walk_tree_paths(&repo, tree, &mut Vec::new(), &mut entries)?;
            Ok(entries.into_iter().map(|(p, _)| p).collect())
        }
    }
    fn permissions_changed(
        &self,
        s: &RepoSession,
        before: &str,
        after: &str,
    ) -> impl std::future::Future<Output = Result<bool>> + Send {
        let me = self.clone();
        let a = before.to_string();
        let b = after.to_string();
        async move {
            let out = me.run(
                s,
                &["diff-tree", "--no-commit-id", "--name-only", "-r", &a, &b],
            )?;
            let paths: Vec<String> = String::from_utf8(out)?
                .lines()
                .map(str::to_string)
                .collect();
            match classify_policy_diff(&paths) {
                PolicyDiff::NoPolicyChanges => return Ok(false),
                PolicyDiff::OrgChanged => return Ok(true),
                PolicyDiff::PermissionsOnly => {}
            }
            let before_acl = me.rules_files(s, &a).await.ok().and_then(|(_, files)| {
                acl::Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).ok()
            });
            let after_acl = me.rules_files(s, &b).await.ok().and_then(|(_, files)| {
                acl::Acl::from_files(files.iter().map(|(p, t)| (p.as_str(), t.as_str()))).ok()
            });
            Ok(
                !matches!((before_acl, after_acl), (Some(left), Some(right)) if left.visibility_eq(&right)),
            )
        }
    }
    fn push_lock(&self, s: &RepoSession) -> Arc<tokio::sync::Mutex<()>> {
        if let Ok(main) = self.main_repository(s) {
            return main.push_lock.clone();
        }
        let key = s.cache_key().as_str().to_owned();
        let mut locks = self.locks.lock().expect("policy lock map poisoned");
        locks
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
    fn reference_path(&self, s: &RepoSession) -> Option<PathBuf> {
        self.path(s).ok()
    }
    fn upstream_url(&self, s: &RepoSession) -> Option<String> {
        Some(self.remote(s))
    }
    fn sync_head(
        &self,
        s: &RepoSession,
        _remote_head: &str,
        _cause: &'static str,
    ) -> impl std::future::Future<Output = Result<String>> + Send {
        let me = self.clone();
        let branch = s.tenant.default_branch().to_string();
        let remote = me.remote(s);
        let options = me.options(s);
        async move {
            let main = me.main_repository(s)?;
            if me.local_only {
                return Ok(crate::sync::main_head(&main, &branch)
                    .map_err(Self::engine_error)?
                    .to_hex());
            }
            let report = crate::sync::sync_main_with_options(&main, &remote, &branch, &options)
                .await
                .map_err(Self::engine_error)?;
            Ok(report.head.to_hex())
        }
    }
    fn try_sync_head(
        &self,
        s: &RepoSession,
        remote_head: &str,
        cause: &'static str,
    ) -> impl std::future::Future<Output = Result<Option<String>>> + Send {
        let me = self.clone();
        let branch = s.tenant.default_branch().to_string();
        let remote = me.remote(s);
        let options = me.options(s);
        let requested = remote_head.to_string();
        let _ = cause;
        async move {
            let main = me.main_repository(s)?;
            if me.local_only {
                return Ok(Some(
                    crate::sync::main_head(&main, &branch)
                        .map_err(Self::engine_error)?
                        .to_hex(),
                ));
            }
            let report = crate::sync::try_sync_main_with_options(&main, &remote, &branch, &options)
                .await
                .map_err(Self::engine_error)?;
            Ok(report.map(|r| {
                if r.head.to_hex() == requested {
                    requested.clone()
                } else {
                    r.head.to_hex()
                }
            }))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PolicyDiff {
    NoPolicyChanges,
    OrgChanged,
    PermissionsOnly,
}

fn classify_policy_diff(paths: &[String]) -> PolicyDiff {
    let mut saw_permissions = false;
    for p in paths {
        if !is_policy_path(p.as_bytes()) {
            continue;
        }
        if p.starts_with(".org/") {
            return PolicyDiff::OrgChanged;
        }
        saw_permissions = true;
    }
    if saw_permissions {
        PolicyDiff::PermissionsOnly
    } else {
        PolicyDiff::NoPolicyChanges
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_policy_diff, native_period_rule, utf8_historical_path, PolicyDiff};
    use gitacl_core::{PeriodRule, Sha256};

    #[test]
    fn nested_regrant_under_excluded_prefix_remains_visible() {
        let rule = native_period_rule(&PeriodRule {
            start_main: None,
            include_dirs: vec![String::new(), "a/secret/open/".to_string()],
            include_files: Vec::new(),
            exclude_paths: vec!["a/secret".to_string()],
            history_no_splice: false,
            rule_id: Sha256([0; 32]),
        });
        assert!(rule.may_have_visible_descendants("a"));
        assert!(rule.may_have_visible_descendants("a/secret"));
        assert!(rule.matches_path("a/secret/open/note.md"));
        assert!(!rule.matches_path("a/secret/private.md"));
    }

    #[test]
    fn mixed_content_and_permissions_commit_stays_permissions_only() {
        let paths = vec![
            "app/README.md".to_string(),
            "app/prod/.permissions".to_string(),
            "app/src/main.rs".to_string(),
        ];
        assert_eq!(classify_policy_diff(&paths), PolicyDiff::PermissionsOnly);
        assert_eq!(
            classify_policy_diff(&["app/README.md".to_string()]),
            PolicyDiff::NoPolicyChanges
        );
        assert_eq!(
            classify_policy_diff(&[
                "app/prod/.permissions".to_string(),
                ".org/identities.yaml".to_string(),
            ]),
            PolicyDiff::OrgChanged
        );
    }

    #[test]
    fn non_utf8_history_paths_are_skipped_except_policy_paths() {
        assert!(utf8_historical_path(b"ordinary-\xff.bin")
            .unwrap()
            .is_none());
        let error = utf8_historical_path(b"dir-\xff/.permissions")
            .expect_err("non-UTF-8 policy paths must fail closed");
        assert!(error
            .downcast_ref::<gitacl_core::InvalidPolicyFile>()
            .is_some());
    }
}
