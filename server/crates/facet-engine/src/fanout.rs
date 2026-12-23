//! In-memory reverse path index used by V1 fan-out.

use gitacl_core::{FacetKey, FanoutOutcome, FanoutRequest, FanoutTarget, Oid};
use gix::bstr::ByteSlice;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, RwLock};
use tokio::sync::Semaphore;

type Target = (gitacl_core::RepoKey, gitacl_core::Sha256, String);

#[derive(Clone, Default)]
pub struct FanoutIndex {
    paths: Arc<RwLock<HashMap<String, HashSet<Target>>>>,
}
impl std::fmt::Debug for FanoutIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FanoutIndex").finish()
    }
}
impl FanoutIndex {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(
        &self,
        key: &FacetKey,
        branch: &str,
        prefixes: impl IntoIterator<Item = String>,
    ) {
        let target = (key.repo.clone(), key.filter_hash, branch.to_string());
        let mut paths = self.paths.write().expect("fanout index lock");
        for prefix in prefixes {
            paths.entry(prefix).or_default().insert(target.clone());
        }
    }
    pub fn unregister(&self, key: &FacetKey, branch: &str) {
        let target = (key.repo.clone(), key.filter_hash, branch.to_string());
        let mut paths = self.paths.write().expect("fanout index lock");
        for values in paths.values_mut() {
            values.remove(&target);
        }
    }
    pub fn impacted(&self, changed: &[String]) -> HashSet<Target> {
        let paths = self.paths.read().expect("fanout index lock");
        let mut result = HashSet::new();
        for (prefix, values) in paths.iter() {
            if changed.iter().any(|path| {
                prefix.is_empty()
                    || path == prefix
                    || path.starts_with(&format!("{prefix}/"))
                    || prefix.starts_with(&format!("{path}/"))
            }) {
                result.extend(values.iter().cloned());
            }
        }
        result
    }

    pub fn unregister_repo(&self, repo_key: &str, tenant: bool) {
        let prefix = format!("{repo_key}\0");
        let mut paths = self.paths.write().expect("fanout index lock");
        for values in paths.values_mut() {
            values.retain(|(repo, _, _)| {
                if tenant {
                    !repo.as_str().starts_with(&prefix)
                } else {
                    repo.as_str() != repo_key
                }
            });
        }
        paths.retain(|_, values| !values.is_empty());
    }
}

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}
fn changed(
    repo: &gix::Repository,
    old: Oid,
    new: Oid,
) -> Result<Vec<String>, gitacl_core::EngineError> {
    let old_tree = repo
        .find_commit(id(old))
        .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
        .tree_id()
        .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
        .detach();
    let new_tree = repo
        .find_commit(id(new))
        .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
        .tree_id()
        .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
        .detach();
    let mut out = Vec::new();
    fn walk(
        repo: &gix::Repository,
        a: gix::ObjectId,
        b: gix::ObjectId,
        prefix: &str,
        out: &mut Vec<String>,
    ) -> Result<(), gitacl_core::EngineError> {
        if a == b {
            return Ok(());
        }
        let mut left = std::collections::BTreeMap::new();
        let left_tree = repo
            .find_tree(a)
            .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?;
        for e in left_tree
            .decode()
            .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
            .entries
        {
            let owned: gix::objs::tree::Entry = e.into();
            left.insert(owned.filename.to_vec(), owned);
        }
        let right_tree = repo
            .find_tree(b)
            .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?;
        let right_entries: Vec<gix::objs::tree::Entry> = right_tree
            .decode()
            .map_err(|_| gitacl_core::EngineError::CorruptMetadata)?
            .entries
            .into_iter()
            .map(|e| e.into())
            .collect();
        let mut names: std::collections::BTreeSet<Vec<u8>> = std::collections::BTreeSet::new();
        for e in &right_entries {
            names.insert(e.filename.to_vec());
        }
        names.extend(left.keys().cloned());
        for name in names {
            let path = if prefix.is_empty() {
                String::from_utf8_lossy(&name).into_owned()
            } else {
                format!("{prefix}/{}", String::from_utf8_lossy(&name))
            };
            let x = left.get(&name);
            let y = right_entries
                .iter()
                .find(|e| e.filename.as_bytes() == &name[..]);
            if x.map(|e| (e.mode, e.oid)) == y.map(|e| (e.mode, e.oid)) {
                continue;
            }
            if x.is_some_and(|e| e.mode.is_tree()) && y.is_some_and(|e| e.mode.is_tree()) {
                walk(
                    repo,
                    x.unwrap().oid.to_owned(),
                    y.unwrap().oid.to_owned(),
                    &path,
                    out,
                )?;
            } else {
                out.push(path);
            }
        }
        Ok(())
    }
    walk(repo, old_tree, new_tree, "", &mut out)?;
    Ok(out)
}

pub fn changed_paths(
    repo: &Path,
    old: Oid,
    new: Oid,
) -> Result<Vec<String>, gitacl_core::EngineError> {
    changed(
        &gix::open(repo).map_err(|_| gitacl_core::EngineError::Internal)?,
        old,
        new,
    )
}

pub async fn fanout<F, Fut>(
    index: &FanoutIndex,
    config: &crate::EngineConfig,
    main_repo: &Path,
    old_head: Option<Oid>,
    request: FanoutRequest,
    update: F,
) -> Result<FanoutOutcome, gitacl_core::EngineError>
where
    F: Fn(FanoutTarget) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<(), gitacl_core::EngineError>> + Send,
{
    let old = old_head.or_else(|| {
        gix::open(main_repo).ok().and_then(|repo| {
            repo.find_commit(id(request.upstream_head))
                .ok()?
                .parent_ids()
                .next()
                .and_then(|p| {
                    let p = p.detach();
                    if p.kind() != gix::hash::Kind::Sha1 {
                        return None;
                    }
                    let mut bytes = [0u8; 20];
                    bytes.copy_from_slice(p.as_bytes());
                    Some(Oid(bytes))
                })
        })
    });
    let changed = old
        .map(|old| changed_paths(main_repo, old, request.upstream_head).unwrap_or_default())
        .unwrap_or_default();
    let mut impacted = index.impacted(&changed);
    if let Some(k) = config.proactive_max_k {
        if impacted.len() > k {
            impacted = impacted.into_iter().take(k).collect();
        }
    }
    // Read by every projection to decide whether symbolic links are served.
    let root_rules_changed = changed.iter().any(|path| path == ".permissions");
    let semaphore = Arc::new(Semaphore::new(config.fanout_concurrency.max(1)));
    let mut tasks = Vec::new();
    for target in request.targets {
        let tuple = (
            target.key.repo.clone(),
            target.key.filter_hash,
            target.branch.clone(),
        );
        if target.periods.is_none()
            && !changed.is_empty()
            && !root_rules_changed
            && !impacted.contains(&tuple)
        {
            continue;
        }
        let permit = semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| gitacl_core::EngineError::Internal)?;
        let run = update.clone();
        tasks.push(tokio::spawn(async move {
            let result = run(target.clone()).await;
            drop(permit);
            (target, result)
        }));
    }
    let mut outcome = FanoutOutcome::default();
    for task in tasks {
        let (target, result) = task.await.map_err(|_| gitacl_core::EngineError::Internal)?;
        match result {
            Ok(()) => outcome.updated += 1,
            Err(_) => outcome.failed.push(target.key),
        }
    }
    Ok(outcome)
}
