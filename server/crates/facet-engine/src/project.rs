//! DAG projection from `main.git` into a materialized facet namespace.

use crate::{
    bloom, commit,
    layout::{FacetRepository, MainRepository},
    links, mapping, periods_codec, refs, tree, EngineConfig, EngineError,
};
use gitacl_core::{Checkpoint, Oid, ProjectOutcome, ProjectRequest, ProjectionMode, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

const EMPTY_TREE: Oid = Oid([
    0x4b, 0x82, 0x5d, 0xc6, 0x42, 0xcb, 0x6e, 0xb9, 0xa0, 0x60, 0xe5, 0x4b, 0xf8, 0xd6, 0x92, 0x88,
    0xfb, 0xee, 0x49, 0x04,
]);

fn id(oid: Oid) -> gix::ObjectId {
    gix::ObjectId::from_bytes_or_panic(oid.as_bytes())
}
fn oid(id: gix::ObjectId) -> Result<Oid, EngineError> {
    if id.kind() != gix::hash::Kind::Sha1 {
        return Err(EngineError::CorruptMetadata);
    }
    let mut bytes = [0; 20];
    bytes.copy_from_slice(id.as_bytes());
    Ok(Oid(bytes))
}

struct CommitMeta {
    tree: Oid,
    parents: Vec<Oid>,
}

impl CommitMeta {
    fn read(source: &gix::Commit<'_>) -> Result<Self, EngineError> {
        let mut tokens = source.iter();
        let tree = oid(tokens.tree_id().map_err(|_| EngineError::CorruptMetadata)?)?;
        let parents = tokens
            .parent_ids()
            .map(oid)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self { tree, parents })
    }
}

struct History {
    ordered: Vec<Oid>,
    commits: HashMap<Oid, CommitMeta>,
    filters: OnceLock<bloom::Filters>,
}

/// Coalesce simultaneous cold walks of the same upstream head. Weak ownership
/// releases the DAG and filters as soon as the last projection drops them.
#[derive(Default)]
pub(crate) struct ColdWalk(Mutex<Option<(Oid, Weak<History>)>>);

impl ColdWalk {
    fn get(
        &self,
        repo: &gix::Repository,
        head: Oid,
        facets: &FacetRepository,
        max: usize,
    ) -> Result<Arc<History>, EngineError> {
        let mut slot = self.0.lock().map_err(|_| EngineError::Internal)?;
        if let Some(history) = slot
            .as_ref()
            .filter(|(tip, _)| *tip == head)
            .and_then(|(_, weak)| weak.upgrade())
        {
            if history.ordered.len() > max {
                return Err(EngineError::BudgetExceeded);
            }
            return Ok(history);
        }
        let history = Arc::new(
            history(repo, head, max, None, facets, false)?.ok_or(EngineError::CorruptMetadata)?,
        );
        *slot = Some((head, Arc::downgrade(&history)));
        Ok(history)
    }
}

/// Search breadth first so a side branch cannot exhaust the old history
/// before we discover a nearby checkpoint on the other parent.
pub fn is_ancestor(repo: &gix::Repository, ancestor: Oid, descendant: Oid) -> bool {
    try_is_ancestor(repo, ancestor, descendant, 250_000).unwrap_or(false)
}

/// Fallible, bounded ancestry proof used by projection. A missing or malformed parent is an
/// unavailable proof, never evidence that two vertices are unrelated.
pub fn try_is_ancestor(
    repo: &gix::Repository,
    ancestor: Oid,
    descendant: Oid,
    max_visits: usize,
) -> Result<bool, EngineError> {
    if ancestor == descendant {
        return Ok(true);
    }
    let mut queue = std::collections::VecDeque::from([descendant]);
    let mut seen = HashSet::new();
    let mut visits = 0usize;
    while let Some(current) = queue.pop_front() {
        if !seen.insert(current) {
            continue;
        }
        visits = visits.checked_add(1).ok_or(EngineError::BudgetExceeded)?;
        if visits > max_visits {
            return Err(EngineError::BudgetExceeded);
        }
        let ps = commit::commit_parents(repo, current)?;
        if ps.contains(&ancestor) {
            return Ok(true);
        }
        queue.extend(ps);
    }
    Ok(false)
}

/// Cached facet DAG parent lists and topological generation depths (`0` for roots,
/// `1 + max(parent depth)` otherwise). Because every strict ancestor has strictly smaller depth,
/// reachability queries stop at `depth(ancestor)` instead of walking the full history per merge.
#[derive(Default)]
struct FacetGraph {
    parents: HashMap<Oid, Vec<Oid>>,
    depth: HashMap<Oid, usize>,
}

impl FacetGraph {
    /// Record an emitted facet commit in O(1) without reading pre-checkpoint history from disk.
    /// During a cold rebuild (topological order from roots), every parent already has a cached
    /// depth so depths populate eagerly for free; during an incremental projection, depths are
    /// resolved lazily only if a merge commit actually needs parent simplification.
    fn record_commit(&mut self, commit_oid: Oid, parents: &[Oid]) {
        self.parents.insert(commit_oid, parents.to_vec());
        let mut max_parent = None;
        for &p in parents {
            let Some(&d) = self.depth.get(&p) else {
                return;
            };
            max_parent = Some(max_parent.map_or(d, |cur: usize| cur.max(d)));
        }
        let depth = max_parent.map_or(0, |d| d.saturating_add(1));
        self.depth.insert(commit_oid, depth);
    }

    fn ensure_depth(
        &mut self,
        repo: &gix::Repository,
        root: Oid,
        remaining_visits: &mut usize,
    ) -> Result<usize, EngineError> {
        if let Some(&d) = self.depth.get(&root) {
            return Ok(d);
        }
        let mut stack = vec![(root, false)];
        while let Some((node, ready)) = stack.pop() {
            if self.depth.contains_key(&node) {
                continue;
            }
            if ready {
                let ps = self
                    .parents
                    .get(&node)
                    .ok_or(EngineError::CorruptMetadata)?;
                let mut max_parent = None;
                for p in ps {
                    let d = *self.depth.get(p).ok_or(EngineError::CorruptMetadata)?;
                    max_parent = Some(max_parent.map_or(d, |cur: usize| cur.max(d)));
                }
                self.depth
                    .insert(node, max_parent.map_or(0, |d| d.saturating_add(1)));
                continue;
            }
            *remaining_visits = remaining_visits
                .checked_sub(1)
                .ok_or(EngineError::BudgetExceeded)?;
            let ps = match self.parents.get(&node) {
                Some(existing) => existing.clone(),
                None => {
                    let loaded = commit::commit_parents(repo, node)?;
                    self.parents.insert(node, loaded.clone());
                    loaded
                }
            };
            stack.push((node, true));
            for p in ps {
                if !self.depth.contains_key(&p) {
                    stack.push((p, false));
                }
            }
        }
        self.depth
            .get(&root)
            .copied()
            .ok_or(EngineError::CorruptMetadata)
    }

    fn is_ancestor(
        &mut self,
        repo: &gix::Repository,
        ancestor: Oid,
        descendant: Oid,
        remaining_visits: &mut usize,
    ) -> Result<bool, EngineError> {
        if ancestor == descendant {
            return Ok(true);
        }
        let target_depth = self.ensure_depth(repo, ancestor, remaining_visits)?;
        let start_depth = self.ensure_depth(repo, descendant, remaining_visits)?;
        if start_depth <= target_depth {
            return Ok(false);
        }
        let mut queue = std::collections::VecDeque::from([descendant]);
        let mut seen = HashSet::new();
        while let Some(current) = queue.pop_front() {
            if !seen.insert(current) {
                continue;
            }
            *remaining_visits = remaining_visits
                .checked_sub(1)
                .ok_or(EngineError::BudgetExceeded)?;
            let ps = match self.parents.get(&current) {
                Some(existing) => existing.clone(),
                None => {
                    let loaded = commit::commit_parents(repo, current)?;
                    self.parents.insert(current, loaded.clone());
                    loaded
                }
            };
            for p in ps {
                if p == ancestor {
                    return Ok(true);
                }
                let p_depth = self.ensure_depth(repo, p, remaining_visits)?;
                if p_depth > target_depth {
                    queue.push_back(p);
                }
            }
        }
        Ok(false)
    }
}

/// A stored mapping may include other branches. Only a single-period
/// projection can inherit those tips without resolving older rule boundaries.
fn history(
    repo: &gix::Repository,
    head: Oid,
    max: usize,
    checkpoint: Option<&Validated>,
    facets: &FacetRepository,
    multiple_periods: bool,
) -> Result<Option<History>, EngineError> {
    let mut pending = vec![head];
    let mut commits = HashMap::new();
    while let Some(current) = pending.pop() {
        if commits.contains_key(&current) {
            continue;
        }
        if let Some(cp) = checkpoint {
            if current == cp.value.last_upstream {
                continue;
            }
            if current != head && mapping::lookup_m2f(facets.path(), cp.m2f, current)?.is_some() {
                if multiple_periods {
                    return Ok(None);
                }
                continue;
            }
        }
        if commits.len() >= max {
            return Err(EngineError::BudgetExceeded);
        }
        let source = repo
            .find_commit(id(current))
            .map_err(|_| EngineError::CorruptMetadata)?;
        let meta = CommitMeta::read(&source)?;
        // A fork before the first mapped commit has no resumable boundary.
        if checkpoint.is_some() && meta.parents.is_empty() {
            return Ok(None);
        }
        pending.extend(meta.parents.iter().copied());
        commits.insert(current, meta);
    }
    let mut children: HashMap<Oid, Vec<Oid>> = HashMap::new();
    let mut indegree = HashMap::with_capacity(commits.len());
    for (&child, meta) in &commits {
        let degree = indegree.entry(child).or_insert(0usize);
        for &parent in &meta.parents {
            if commits.contains_key(&parent) {
                *degree += 1;
                children.entry(parent).or_default().push(child);
            }
        }
    }
    let mut ready = BTreeSet::new();
    for (commit, degree) in &indegree {
        if *degree == 0 {
            ready.insert(*commit);
        }
    }
    let mut ordered = Vec::with_capacity(commits.len());
    while let Some(current) = ready.pop_first() {
        ordered.push(current);
        if let Some(next) = children.get(&current) {
            for child in next {
                let degree = indegree.get_mut(child).expect("reachable child");
                *degree -= 1;
                if *degree == 0 {
                    ready.insert(*child);
                }
            }
        }
    }
    if ordered.len() != commits.len() {
        return Err(EngineError::CorruptMetadata);
    }
    Ok(Some(History {
        ordered,
        commits,
        filters: OnceLock::new(),
    }))
}

fn active_rule_index(
    history: &History,
    rules: &[gitacl_core::PeriodRule],
    boundary: usize,
) -> HashMap<Oid, usize> {
    let mut starts = HashMap::<Oid, usize>::new();
    for (index, rule) in rules.iter().enumerate() {
        if let Some(start) = rule.start_main {
            starts.insert(start, index);
        }
    }
    // Only the highest reachable rule index affects selection. A merge inherits
    // the maximum of its parents' indices and any rule starting at the merge.
    let mut active = HashMap::with_capacity(history.ordered.len());
    for current in &history.ordered {
        let selected = history.commits[current]
            .parents
            .iter()
            .map(|parent| active.get(parent).copied().unwrap_or(boundary))
            .chain(starts.get(current).copied())
            .max()
            .unwrap_or(0);
        active.insert(*current, selected);
    }
    active
}

fn simplify_parents(
    repo: &gix::Repository,
    graph: &mut FacetGraph,
    parents: Vec<Oid>,
    remaining_visits: &mut usize,
) -> Result<Vec<Oid>, EngineError> {
    let mut unique = Vec::new();
    for parent in parents {
        if !unique.contains(&parent) {
            unique.push(parent);
        }
    }
    if unique.len() <= 1 {
        return Ok(unique);
    }
    let mut keep = vec![true; unique.len()];
    for i in 0..unique.len() {
        for j in 0..unique.len() {
            if i != j && graph.is_ancestor(repo, unique[i], unique[j], remaining_visits)? {
                keep[i] = false;
                break;
            }
        }
    }
    Ok(unique
        .into_iter()
        .enumerate()
        .filter_map(|(i, parent)| keep[i].then_some(parent))
        .collect())
}

/// Event classes used by fan-out and rebuild policy decisions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventClass {
    Content,
    Grant,
    Revoke,
    RetainedMove,
    OrgMemberChange,
    OidcReassign,
}

/// Classify a rights/content event with the most restrictive signal winning.
pub fn classify_event(
    grant: bool,
    revoke: bool,
    retained_move: bool,
    org_member_change: bool,
    oidc_reassign: bool,
) -> EventClass {
    if oidc_reassign {
        EventClass::OidcReassign
    } else if org_member_change {
        EventClass::OrgMemberChange
    } else if retained_move {
        EventClass::RetainedMove
    } else if revoke {
        EventClass::Revoke
    } else if grant {
        EventClass::Grant
    } else {
        EventClass::Content
    }
}

fn periods_blob(facets: &gix::Repository, oid: Oid) -> Result<Vec<u8>, EngineError> {
    let blob = facets
        .find_blob(id(oid))
        .map_err(|_| EngineError::CorruptMetadata)?;
    Ok(blob.data.to_vec())
}

fn ensure_empty_tree(facets: &gix::Repository) -> Result<(), EngineError> {
    facets
        .write_object(gix::objs::Tree {
            entries: Vec::new(),
        })
        .map_err(|_| EngineError::Internal)?;
    Ok(())
}

fn mapping_parent(
    facets: &FacetRepository,
    old_m2f: Option<Oid>,
    map: &HashMap<Oid, Option<Oid>>,
    parent: Oid,
) -> Result<Option<Oid>, EngineError> {
    if let Some(value) = map.get(&parent) {
        return Ok(*value);
    }
    old_m2f
        .map(|root| mapping::lookup_m2f(facets.path(), root, parent))
        .unwrap_or(Ok(None))
}

struct Validated {
    value: Checkpoint,
    f2m: Oid,
    m2f: Oid,
    active: usize,
}

/// Projector-only access. A reader must still pass FreshnessGate, including
/// while the old namespace is fenced and lending its immutable mapping trees.
fn find_reusable_checkpoint(
    config: &EngineConfig,
    main: &gix::Repository,
    facets: &FacetRepository,
    repo: &gix::Repository,
    request: &ProjectRequest,
) -> Option<Validated> {
    let rules = &request.periods.rules;
    let candidate = |hash: Sha256| -> Option<Validated> {
        let periods_blob_oid = refs::read_ref(repo, &refs::periods_ref(&hash)).ok()??;
        let last_upstream =
            refs::read_ref(repo, &refs::upstream_ref(&hash, &request.branch)).ok()??;
        let facet_tip = refs::read_ref(repo, &refs::branch_ref(&hash, &request.branch)).ok()?;
        let value = Checkpoint {
            periods_hash: hash,
            periods_blob_oid,
            last_upstream,
            facet_tip,
        };
        if request
            .checkpoint
            .as_ref()
            .is_some_and(|given| given != &value)
        {
            return None;
        }
        let stored = periods_codec::decode_and_verify(
            &periods_blob(repo, periods_blob_oid).ok()?,
            hash,
            config.max_periods,
            config.max_rule_bytes,
        )
        .ok()?;
        main.find_commit(id(last_upstream)).ok()?;
        if !is_ancestor(main, last_upstream, request.target_head)
            || !crate::freshness::rules_semantically_equal(
                main,
                &stored.rules,
                rules,
                last_upstream,
            )
        {
            return None;
        }
        let f2m = refs::read_ref(repo, &refs::f2m_ref(&hash)).ok()??;
        let m2f = refs::read_ref(repo, &refs::m2f_ref(&hash)).ok()??;
        facets.valid_mappings.check(repo, hash, f2m, m2f).ok()?;
        if mapping::lookup_m2f(facets.path(), m2f, last_upstream).ok()? != facet_tip {
            return None;
        }
        if let Some(tip) = facet_tip {
            repo.find_commit(id(tip)).ok()?;
            mapping::lookup_f2m(facets.path(), f2m, tip).ok()??;
        }
        // An exact prefix has the same index numbering. On restart derive
        // the index from ancestry, never from the position of a rule alone.
        let cached = facets
            .active_rules
            .lock()
            .ok()?
            .get(&(hash, last_upstream))
            .copied();
        let prefix = rules.starts_with(&stored.rules);
        let active = cached.filter(|_| prefix).unwrap_or_else(|| {
            // An appended rule has already been proven inactive at this head.
            let effective = if prefix { &stored.rules } else { rules };
            effective
                .iter()
                .rposition(|r| {
                    r.start_main
                        .is_none_or(|start| is_ancestor(main, start, last_upstream))
                })
                .unwrap_or(0)
        });
        Some(Validated {
            value,
            f2m,
            m2f,
            active,
        })
    };
    if let Some(cp) = &request.checkpoint {
        return candidate(cp.periods_hash);
    }
    candidate(request.key.filter_hash).or_else(|| {
        (1..rules.len())
            .rev()
            .find_map(|k| candidate(periods_codec::encode(&rules[..k]).1))
    })
}

/// Project a complete upstream DAG. Objects are staged before one protected ref transaction.
pub fn project_facet(
    config: &EngineConfig,
    main: &MainRepository,
    facets: &FacetRepository,
    mut request: ProjectRequest,
) -> Result<ProjectOutcome, EngineError> {
    let started = Instant::now();
    if request.periods.rules.is_empty()
        || request.periods.rules.len() > config.max_periods
        || request.periods.canonical_blob.len() > config.max_rule_bytes
    {
        return Err(EngineError::BudgetExceeded);
    }
    let (canonical, hash) = periods_codec::encode(&request.periods.rules);
    if hash != request.key.filter_hash
        || hash != request.periods.filter_hash
        || canonical != request.periods.canonical_blob
    {
        return Err(EngineError::InvalidRules);
    }
    // Use canonical rule IDs for tree memoization even when a caller
    // provided placeholder IDs or non-normalized lists.
    request.periods = periods_codec::decode_and_verify(
        &canonical,
        hash,
        config.max_periods,
        config.max_rule_bytes,
    )
    .map_err(|_| EngineError::InvalidRules)?;
    let main_repo = main.open()?;
    let facet_repo = facets.open()?;
    let generation = facets.valid_mappings.generation()?;
    main_repo
        .find_commit(id(request.target_head))
        .map_err(|_| EngineError::Unavailable)?;
    let hash = &request.key.filter_hash;
    let old_facet = refs::read_ref(&facet_repo, &refs::branch_ref(hash, &request.branch))?;
    let old_upstream = refs::read_ref(&facet_repo, &refs::upstream_ref(hash, &request.branch))?;
    let old_periods = refs::read_ref(&facet_repo, &refs::periods_ref(hash))?;
    let old_f2m = refs::read_ref(&facet_repo, &refs::f2m_ref(hash))?;
    let old_m2f = refs::read_ref(&facet_repo, &refs::m2f_ref(hash))?;
    let mut checkpoint = if request.mode == ProjectionMode::Incremental {
        find_reusable_checkpoint(config, &main_repo, facets, &facet_repo, &request)
    } else {
        None
    };
    let checkpoint_ms = started.elapsed().as_millis();
    let delta = if let Some(cp) = checkpoint.as_ref() {
        history(
            &main_repo,
            request.target_head,
            config.max_history_commits,
            Some(cp),
            facets,
            request.periods.rules.len() > 1,
        )?
    } else {
        None
    };
    let history = match delta {
        Some(history) => Arc::new(history),
        None => {
            checkpoint = None;
            facets.cold_walk.get(
                &main_repo,
                request.target_head,
                facets,
                config.max_history_commits,
            )?
        }
    };
    let reused = checkpoint.is_some();
    let checkpoint = checkpoint.as_ref();
    let boundary = checkpoint.map_or(0, |cp| cp.active);
    let active = active_rule_index(&history, &request.periods.rules, boundary);
    let History {
        ordered,
        commits,
        filters,
    } = history.as_ref();
    let walk_ms = started.elapsed().as_millis() - checkpoint_ms;
    let checkpoint_m2f = checkpoint.map(|cp| cp.m2f);
    let mut m2f_map: HashMap<Oid, Option<Oid>> = HashMap::new();
    let mut f2m_updates = Vec::new();
    let mut m2f_updates = Vec::new();
    let mut cache = tree::TreeFilterCache::default();
    let mut links = links::LinkMask::default();
    let mut facet_trees: HashMap<Oid, Oid> = HashMap::new();
    let compiled_rules: Vec<_> = request
        .periods
        .rules
        .iter()
        .map(tree::CompiledRule::new)
        .collect();
    // Ensure the well-known empty tree is a real object in facets.git before any empty-tree
    // commit is emitted. Facets may borrow main.git, but this id must never dangle.
    ensure_empty_tree(&facet_repo)?;

    let paths: Vec<_> = request
        .periods
        .rules
        .iter()
        .map(bloom::Paths::new)
        .collect();
    let filters = if !reused && paths.iter().any(Option::is_some) {
        Some(filters.get_or_init(|| bloom::Filters::load(main.path())))
    } else {
        None
    };
    let mut skipped = 0usize;
    let mut simplify_visits = config.max_simplify_edge_visits.max(1);
    let mut facet_graph = FacetGraph::default();
    for main_oid in ordered.iter().copied() {
        if started.elapsed() > config.max_rebuild_wall_time {
            return Err(EngineError::BudgetExceeded);
        }
        let rule_idx = *active.get(&main_oid).unwrap_or(&0);
        let rule = &request.periods.rules[rule_idx];
        let meta = &commits[&main_oid];
        if let [parent] = meta.parents.as_slice() {
            if active.get(parent) == Some(&rule_idx)
                && filters
                    .zip(paths[rule_idx].as_ref())
                    .is_some_and(|(graph, p)| graph.excludes(main_oid, p))
            {
                // A definite miss has the same effective tree and sole parent.
                // Keep m2f for future forks, but emit neither a commit nor f2m.
                skipped += 1;
                let inherited = mapping_parent(facets, checkpoint_m2f, &m2f_map, *parent)?;
                m2f_map.insert(main_oid, inherited);
                if let Some(tip) = inherited {
                    m2f_updates.push((main_oid, tip));
                }
                continue;
            }
        }
        let filtered = cache.filter(
            &main_repo,
            &facet_repo,
            &compiled_rules[rule_idx],
            meta.tree,
            "",
        )?;
        let filtered = match filtered {
            Some(tree) if cache.links_seen => {
                links.mask(&facet_repo, &compiled_rules[rule_idx], meta.tree, tree)?
            }
            filtered => filtered,
        };
        let mut facet_parents = Vec::new();
        let mut seen = HashSet::new();
        for &parent in &meta.parents {
            if let Some(facet_parent) = mapping_parent(facets, checkpoint_m2f, &m2f_map, parent)? {
                if seen.insert(facet_parent) {
                    facet_parents.push(facet_parent);
                }
            }
        }
        facet_parents = simplify_parents(
            &facet_repo,
            &mut facet_graph,
            facet_parents,
            &mut simplify_visits,
        )?;
        let visible_rule = !rule.include_dirs.is_empty() || !rule.include_files.is_empty();
        let target_tree =
            filtered.or_else(|| (visible_rule && !facet_parents.is_empty()).then_some(EMPTY_TREE));
        let effective = if let Some(tree_oid) = target_tree {
            let redundant = facet_parents.len() == 1 && {
                let parent = facet_parents[0];
                facet_trees
                    .get(&parent)
                    .copied()
                    .or_else(|| commit::commit_tree(&facet_repo, parent).ok())
                    == Some(tree_oid)
            };
            if redundant {
                facet_parents.first().copied()
            } else if tree_oid == EMPTY_TREE && facet_parents.is_empty() {
                None
            } else {
                let emitted = commit::rewrite_commit(
                    &main_repo,
                    &facet_repo,
                    main_oid,
                    tree_oid,
                    &facet_parents,
                )?;
                facet_graph.record_commit(emitted, &facet_parents);
                Some(emitted)
            }
        } else {
            None
        };
        if let (Some(facet_oid), Some(tree_oid)) = (effective, target_tree) {
            facet_trees.insert(facet_oid, tree_oid);
        }
        let mapping_tip = effective;
        m2f_map.insert(main_oid, mapping_tip);
        if let Some(facet_oid) = effective {
            // f2m only contains commits whose object was emitted by this projection. Hidden or
            // redundant upstream commits keep an m2f tip for future fork resolution instead.
            if !facet_parents.contains(&facet_oid) {
                f2m_updates.push((facet_oid, main_oid));
            }
        }
        if let Some(facet_oid) = mapping_tip {
            m2f_updates.push((main_oid, facet_oid));
        }
    }
    let filter_ms = started.elapsed().as_millis() - checkpoint_ms - walk_ms;
    let facet_tip = if ordered.is_empty() {
        checkpoint.and_then(|cp| cp.value.facet_tip)
    } else {
        m2f_map.get(&request.target_head).copied().flatten()
    };
    let mut periods = request.periods.clone();
    let periods_oid = periods_codec::write_periods_blob(facets.path(), &mut periods)?;
    // Both mappings are shared by every branch of the namespace. Without a checkpoint for this
    // branch (its first projection, or a rewritten branch), keep what the others already mapped:
    // the namespace is named after its exact rules, so those entries still hold.
    let shared = match (checkpoint, old_f2m, old_m2f) {
        (Some(cp), ..) => Some((cp.f2m, cp.m2f)),
        (None, Some(f2m), Some(m2f)) if request.mode == ProjectionMode::Incremental => {
            let mut valid = HashSet::new();
            (mapping::validate_with_repo(&facet_repo, f2m, &mut valid).is_ok()
                && mapping::validate_with_repo(&facet_repo, m2f, &mut valid).is_ok())
            .then_some((f2m, m2f))
        }
        _ => None,
    };
    let f2m_root =
        mapping::stage_mapping_updates(facets.path(), shared.map(|(f2m, _)| f2m), &f2m_updates)?;
    let m2f_root =
        mapping::stage_mapping_updates(facets.path(), shared.map(|(_, m2f)| m2f), &m2f_updates)?;
    refs::commit_facet_transaction(
        main.path(),
        facets.path(),
        &request.key.filter_hash,
        &request.branch,
        facet_tip,
        request.target_head,
        periods_oid,
        f2m_root,
        m2f_root,
        old_facet,
        old_upstream,
        old_periods,
        old_f2m,
        old_m2f,
    )?;
    // Built from nothing or from checked roots, so there is nothing left to check.
    facets
        .valid_mappings
        .insert(generation, *hash, f2m_root, m2f_root);
    if let Ok(mut indices) = facets.active_rules.lock() {
        if indices.len() >= 4096 {
            indices.clear();
        }
        indices.insert(
            (*hash, request.target_head),
            active
                .get(&request.target_head)
                .copied()
                .unwrap_or(boundary),
        );
    }
    tracing::info!(
        rebuilt = !reused,
        commits = ordered.len(),
        skipped,
        checkpoint_ms,
        walk_ms,
        filter_ms,
        elapsed_ms = started.elapsed().as_millis(),
        "facet projection"
    );
    Ok(ProjectOutcome {
        facet_tip,
        upstream_tip: request.target_head,
        changed: old_facet != facet_tip || old_upstream != Some(request.target_head),
        rebuilt: !reused,
        is_empty: facet_tip.is_none(),
        f2m: f2m_updates,
        m2f: m2f_updates,
    })
}
