//! DAG projection from `main.git` into a materialized facet namespace.

use crate::{
    commit,
    layout::{FacetRepository, MainRepository},
    mapping, periods_codec, refs, tree, EngineConfig, EngineError,
};
use gitacl_core::{Oid, ProjectOutcome, ProjectRequest, ProjectionMode};
use std::collections::{BTreeSet, HashMap, HashSet};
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
}

/// A bounded, pure-ODB ancestor check. Git subprocesses are deliberately absent from the
/// projection hot path.
pub fn is_ancestor(repo: &gix::Repository, ancestor: Oid, descendant: Oid) -> bool {
    if ancestor == descendant {
        return true;
    }
    let mut stack = vec![descendant];
    let mut seen = HashSet::new();
    while let Some(current) = stack.pop() {
        if !seen.insert(current) {
            continue;
        }
        let Ok(ps) = commit::commit_parents(repo, current) else {
            continue;
        };
        if ps.contains(&ancestor) {
            return true;
        }
        stack.extend(ps);
    }
    false
}

/// Return every commit reachable from `head`, in a deterministic parent-before-child order.
fn history(
    repo: &gix::Repository,
    head: gix::Commit<'_>,
    max: usize,
) -> Result<History, EngineError> {
    if max == 0 {
        return Err(EngineError::BudgetExceeded);
    }
    let head_meta = CommitMeta::read(&head)?;
    let mut pending = head_meta.parents.clone();
    let mut commits = HashMap::from([(oid(head.id)?, head_meta)]);
    while let Some(current) = pending.pop() {
        if commits.contains_key(&current) {
            continue;
        }
        if commits.len() >= max {
            return Err(EngineError::BudgetExceeded);
        }
        let source = repo
            .find_commit(id(current))
            .map_err(|_| EngineError::CorruptMetadata)?;
        let meta = CommitMeta::read(&source)?;
        pending.extend(meta.parents.iter().copied());
        commits.insert(current, meta);
    }
    let mut children: HashMap<Oid, Vec<Oid>> = HashMap::new();
    let mut indegree = HashMap::with_capacity(commits.len());
    for (&child, meta) in &commits {
        indegree.insert(child, meta.parents.len());
        for &parent in &meta.parents {
            children.entry(parent).or_default().push(child);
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
    Ok(History { ordered, commits })
}

fn active_rule_index(history: &History, rules: &[gitacl_core::PeriodRule]) -> HashMap<Oid, usize> {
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
            .map(|parent| active[parent])
            .chain(starts.get(current).copied())
            .max()
            .unwrap_or(0);
        active.insert(*current, selected);
    }
    active
}

fn simplify_parents(repo: &gix::Repository, parents: Vec<Oid>) -> Vec<Oid> {
    let mut unique = Vec::new();
    for parent in parents {
        if !unique.contains(&parent) {
            unique.push(parent);
        }
    }
    let mut keep = vec![true; unique.len()];
    for i in 0..unique.len() {
        for j in 0..unique.len() {
            if i != j && is_ancestor(repo, unique[i], unique[j]) {
                keep[i] = false;
                break;
            }
        }
    }
    unique
        .into_iter()
        .enumerate()
        .filter_map(|(i, parent)| keep[i].then_some(parent))
        .collect()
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

/// Project a complete upstream DAG. Objects are staged before one protected ref transaction.
pub fn project_facet(
    config: &EngineConfig,
    main: &MainRepository,
    facets: &FacetRepository,
    request: ProjectRequest,
) -> Result<ProjectOutcome, EngineError> {
    let started = Instant::now();
    if request.periods.rules.is_empty()
        || request.periods.rules.len() > config.max_periods
        || request.periods.canonical_blob.len() > config.max_rule_bytes
    {
        return Err(EngineError::BudgetExceeded);
    }
    let (canonical, hash) = periods_codec::encode(&request.periods.rules);
    if hash != request.key.filter_hash || canonical != request.periods.canonical_blob {
        return Err(EngineError::InvalidRules);
    }
    let main_repo = main.open()?;
    let facet_repo = facets.open()?;
    let head = main_repo
        .find_commit(id(request.target_head))
        .map_err(|_| EngineError::Unavailable)?;

    let old_facet = refs::ref_oid(
        facets.path(),
        &refs::branch_ref(&request.key.filter_hash, &request.branch),
    )?;
    let old_upstream = refs::ref_oid(
        facets.path(),
        &refs::upstream_ref(&request.key.filter_hash, &request.branch),
    )?;
    // These references belong to the namespace that will be updated by the final CAS.  A
    // checkpoint can belong to another namespace, whose metadata is loaded separately below.
    let old_periods = refs::ref_oid(facets.path(), &refs::periods_ref(&request.key.filter_hash))?;
    let old_f2m = refs::ref_oid(facets.path(), &refs::f2m_ref(&request.key.filter_hash))?;
    let old_m2f = refs::ref_oid(facets.path(), &refs::m2f_ref(&request.key.filter_hash))?;
    let (checkpoint_periods, checkpoint_f2m, checkpoint_m2f) =
        if let Some(cp) = request.checkpoint.as_ref() {
            (
                refs::ref_oid(facets.path(), &refs::periods_ref(&cp.periods_hash))?,
                refs::ref_oid(facets.path(), &refs::f2m_ref(&cp.periods_hash))?,
                refs::ref_oid(facets.path(), &refs::m2f_ref(&cp.periods_hash))?,
            )
        } else {
            (None, None, None)
        };

    let history = history(&main_repo, head, config.max_history_commits)?;
    let mut reused = false;
    let checkpoint = if request.mode == ProjectionMode::Incremental {
        request.checkpoint.as_ref().filter(|cp| {
            history.commits.contains_key(&cp.last_upstream)
                && checkpoint_periods == Some(cp.periods_blob_oid)
                && checkpoint_m2f.is_some()
                && checkpoint_f2m.is_some()
                && mapping::validate(facets.path(), checkpoint_m2f.unwrap()).is_ok()
                && mapping::validate(facets.path(), checkpoint_f2m.unwrap()).is_ok()
        })
    } else {
        None
    };
    let checkpoint = if let Some(cp) = checkpoint {
        let stored = periods_blob(&facet_repo, cp.periods_blob_oid)
            .ok()
            .and_then(|bytes| {
                periods_codec::decode_and_verify(
                    &bytes,
                    cp.periods_hash,
                    config.max_periods,
                    config.max_rule_bytes,
                )
                .ok()
            });
        if stored.is_some_and(|periods| {
            crate::freshness::rules_semantically_equal(
                &main_repo,
                &periods.rules,
                &request.periods.rules,
                cp.last_upstream,
            )
        }) {
            reused = true;
            Some(cp)
        } else {
            None
        }
    } else {
        None
    };

    let active = active_rule_index(&history, &request.periods.rules);
    let History {
        mut ordered,
        commits,
    } = history;
    if let Some(cp) = checkpoint {
        // A merge may introduce a side branch forked before the checkpoint. Build the complete
        // ancestor set once, then project every reachable commit outside it.
        let mut ancestors = HashSet::new();
        let mut pending = vec![cp.last_upstream];
        while let Some(current) = pending.pop() {
            if !ancestors.insert(current) {
                continue;
            }
            pending.extend(commits[&current].parents.iter().copied());
        }
        ordered.retain(|commit| !ancestors.contains(commit));
        for current in &ordered {
            for &parent in &commits[current].parents {
                if parent != cp.last_upstream
                    && ancestors.contains(&parent)
                    && mapping::lookup_m2f(
                        facets.path(),
                        checkpoint_m2f.or(old_m2f).expect("validated mapping"),
                        parent,
                    )?
                    .is_none()
                {
                    let mut rebuild = request.clone();
                    rebuild.checkpoint = None;
                    rebuild.mode = ProjectionMode::Rebuild;
                    return project_facet(config, main, facets, rebuild);
                }
            }
        }
    }
    let mut m2f_map: HashMap<Oid, Option<Oid>> = HashMap::new();
    let mut f2m_updates = Vec::new();
    let mut m2f_updates = Vec::new();
    let mut cache = tree::TreeFilterCache::default();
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

    for main_oid in ordered.iter().copied() {
        if started.elapsed() > config.max_rebuild_wall_time {
            return Err(EngineError::BudgetExceeded);
        }
        let rule_idx = *active.get(&main_oid).unwrap_or(&0);
        let rule = &request.periods.rules[rule_idx];
        let meta = &commits[&main_oid];
        let filtered = cache.filter(
            &main_repo,
            &facet_repo,
            &compiled_rules[rule_idx],
            meta.tree,
            "",
        )?;
        let mut facet_parents = Vec::new();
        let mut seen = HashSet::new();
        for &parent in &meta.parents {
            if let Some(facet_parent) =
                mapping_parent(facets, checkpoint_m2f.or(old_m2f), &m2f_map, parent)?
            {
                if seen.insert(facet_parent) {
                    facet_parents.push(facet_parent);
                }
            }
        }
        facet_parents = simplify_parents(&facet_repo, facet_parents);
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
                Some(commit::rewrite_commit(
                    &main_repo,
                    &facet_repo,
                    main_oid,
                    tree_oid,
                    &facet_parents,
                )?)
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
    let facet_tip = if ordered.is_empty() {
        checkpoint.and_then(|cp| cp.facet_tip)
    } else {
        m2f_map.get(&request.target_head).copied().flatten()
    };
    let mut periods = request.periods.clone();
    let periods_oid = periods_codec::write_periods_blob(facets.path(), &mut periods)?;
    let f2m_root = mapping::stage_mapping_updates(
        facets.path(),
        reused.then_some(checkpoint_f2m.or(old_f2m)).flatten(),
        &f2m_updates,
    )?;
    let m2f_root = mapping::stage_mapping_updates(
        facets.path(),
        reused.then_some(checkpoint_m2f.or(old_m2f)).flatten(),
        &m2f_updates,
    )?;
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
