//! Fail-closed freshness decisions and revocation fences.

use crate::{layout::FacetRepository, periods_codec, refs, EngineConfig, EngineError};
use gitacl_core::{
    Checkpoint, FacetKey, FreshnessDecision, FreshnessRequest, NeverServeReason, Oid, PeriodRule,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, RwLock};

#[derive(Clone, Default)]
pub struct FreshnessGate {
    fences: Arc<RwLock<HashSet<FacetKey>>>,
    branch_fences: Arc<RwLock<HashMap<(FacetKey, String), Oid>>>,
}

/// Pure fail-closed classification shared by the I/O-backed freshness check and Kani.
/// Placeholder object IDs are replaced with the checked values by `FreshnessGate::check`.
pub(crate) fn decide_freshness(
    fenced: bool,
    periods_match: bool,
    metadata_valid: bool,
    rules_compatible: bool,
    retained_move: bool,
    head_matches: bool,
    lag_allowed: bool,
) -> FreshnessDecision {
    if fenced {
        return FreshnessDecision::NeverServe {
            reason: NeverServeReason::FenceArmed,
            requires_rebuild: false,
        };
    }
    if !periods_match {
        return FreshnessDecision::NeverServe {
            reason: NeverServeReason::InvalidRules,
            requires_rebuild: true,
        };
    }
    if !metadata_valid {
        return FreshnessDecision::NeverServe {
            reason: NeverServeReason::CorruptMetadata,
            requires_rebuild: true,
        };
    }
    if !rules_compatible {
        return FreshnessDecision::NeverServe {
            reason: if retained_move {
                NeverServeReason::RetainedMove
            } else {
                NeverServeReason::Revoked
            },
            requires_rebuild: true,
        };
    }
    if head_matches || lag_allowed {
        FreshnessDecision::ServeNow {
            facet_tip: None,
            upstream_tip: Oid::ZERO,
        }
    } else {
        FreshnessDecision::UpdateFirst {
            previous_tip: None,
            checkpoint: None,
        }
    }
}

impl std::fmt::Debug for FreshnessGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FreshnessGate")
            .field("fenced_facets", &self.fenced_facets())
            .field(
                "branch_fences",
                &self.branch_fences.read().expect("fence lock").len(),
            )
            .finish()
    }
}

impl FreshnessGate {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn arm_fence(&self, key: &FacetKey) {
        self.fences.write().expect("fence lock").insert(key.clone());
    }
    pub fn clear_fence(&self, key: &FacetKey) {
        self.fences.write().expect("fence lock").remove(key);
    }
    pub fn arm_branch_fence(&self, key: &FacetKey, branch: &str, revoked_at: Oid) {
        self.branch_fences
            .write()
            .expect("fence lock")
            .insert((key.clone(), branch.to_string()), revoked_at);
    }
    pub(crate) fn clear_branch_fence_at(&self, key: &FacetKey, branch: &str, head: Oid) {
        let mut fences = self.branch_fences.write().expect("fence lock");
        let target = (key.clone(), branch.to_owned());
        if fences.get(&target) == Some(&head) {
            fences.remove(&target);
        }
    }
    pub fn clear_branch_fence(&self, key: &FacetKey, branch: &str) {
        self.branch_fences
            .write()
            .expect("fence lock")
            .remove(&(key.clone(), branch.to_string()));
    }
    pub fn is_fenced(&self, key: &FacetKey) -> bool {
        self.fences.read().expect("fence lock").contains(key)
    }
    pub fn fenced_facets(&self) -> usize {
        self.fences.read().expect("fence lock").len()
            + self.branch_fences.read().expect("fence lock").len()
    }

    pub fn purge(&self, repo_key: &str, tenant: bool) {
        let prefix = format!("{repo_key}\0");
        self.fences.write().expect("fence lock").retain(|key| {
            if tenant {
                !key.repo.as_str().starts_with(&prefix)
            } else {
                key.repo.as_str() != repo_key
            }
        });
        self.branch_fences
            .write()
            .expect("fence lock")
            .retain(|(key, _), _| {
                if tenant {
                    !key.repo.as_str().starts_with(&prefix)
                } else {
                    key.repo.as_str() != repo_key
                }
            });
    }

    pub fn check(
        &self,
        main_repo: &Path,
        facets: &FacetRepository,
        request: &FreshnessRequest,
        config: &EngineConfig,
    ) -> Result<FreshnessDecision, EngineError> {
        let facets_repo = facets.path();
        if self.is_fenced(&request.key) {
            return Ok(decide_freshness(true, true, true, true, false, true, false));
        }
        let revoked_at = self
            .branch_fences
            .read()
            .expect("fence lock")
            .get(&(request.key.clone(), request.branch.clone()))
            .copied();
        if let Some(revoked_at) = revoked_at {
            let current = refs::ref_oid(main_repo, &format!("refs/heads/{}", request.branch))?;
            if current == Some(revoked_at) || Some(request.remote_head) != current {
                return Ok(decide_freshness(true, true, true, true, false, true, false));
            }
            // The upstream branch moved to the requested new head. The old fence no longer
            // applies and can be removed before normal freshness checks continue.
            self.clear_branch_fence_at(&request.key, &request.branch, revoked_at);
        }
        if request.periods.filter_hash != request.key.filter_hash {
            return Ok(decide_freshness(
                false, false, true, true, false, true, false,
            ));
        }
        let main = gix::open(main_repo).map_err(|_| EngineError::Internal)?;
        let periods_id = refs::ref_oid(facets_repo, &refs::periods_ref(&request.key.filter_hash))?;
        let Some(periods_id) = periods_id else {
            return Ok(FreshnessDecision::UpdateFirst {
                previous_tip: None,
                checkpoint: None,
            });
        };
        let stored = match cat_blob(facets_repo, periods_id).and_then(|bytes| {
            periods_codec::decode_and_verify(
                &bytes,
                request.key.filter_hash,
                config.max_periods,
                config.max_rule_bytes,
            )
        }) {
            Ok(periods) => periods,
            Err(_) => {
                return Ok(decide_freshness(
                    false, true, false, true, false, true, false,
                ));
            }
        };
        let (expected, expected_hash) = periods_codec::encode(&request.periods.rules);
        if expected != request.periods.canonical_blob || expected_hash != request.key.filter_hash {
            return Ok(decide_freshness(
                false, false, true, true, false, true, false,
            ));
        }
        let f2m = refs::ref_oid(facets_repo, &refs::f2m_ref(&request.key.filter_hash))?;
        let m2f = refs::ref_oid(facets_repo, &refs::m2f_ref(&request.key.filter_hash))?;
        if let (Some(f2m), Some(m2f)) = (f2m, m2f) {
            let mappings = &facets.valid_mappings;
            if mappings
                .check(&facets.open()?, request.key.filter_hash, f2m, m2f)
                .is_err()
            {
                return Ok(decide_freshness(
                    false, true, false, true, false, true, false,
                ));
            }
        } else {
            return Ok(decide_freshness(
                false, true, false, true, false, true, false,
            ));
        }
        let upstream = refs::ref_oid(
            facets_repo,
            &refs::upstream_ref(&request.key.filter_hash, &request.branch),
        )?;
        let facet = refs::ref_oid(
            facets_repo,
            &refs::branch_ref(&request.key.filter_hash, &request.branch),
        )?;
        let Some(upstream_tip) = upstream else {
            return Ok(FreshnessDecision::UpdateFirst {
                previous_tip: facet,
                checkpoint: None,
            });
        };
        if !is_commit(&main, upstream_tip) {
            return Ok(decide_freshness(
                false, true, false, true, false, true, false,
            ));
        }
        // Semantic equality is checked for every decision that could otherwise expose or retain
        // stored content. A changed pre-boundary revoke or retained move always fails closed.
        if !rules_semantically_equal(&main, &stored.rules, &request.periods.rules, upstream_tip) {
            let narrowed = request
                .periods
                .rules
                .iter()
                .any(|rule| rule.history_no_splice || !rule.exclude_paths.is_empty());
            return Ok(decide_freshness(
                false, true, true, false, narrowed, true, false,
            ));
        }
        let checkpoint = Some(Checkpoint {
            last_upstream: upstream_tip,
            facet_tip: facet,
            periods_blob_oid: periods_id,
            periods_hash: stored.filter_hash,
        });
        let decision = decide_freshness(
            false,
            true,
            true,
            true,
            false,
            upstream_tip == request.remote_head,
            request.allow_content_lag,
        );
        match decision {
            FreshnessDecision::ServeNow { .. } => Ok(FreshnessDecision::ServeNow {
                facet_tip: facet,
                upstream_tip,
            }),
            FreshnessDecision::UpdateFirst { .. } => Ok(FreshnessDecision::UpdateFirst {
                previous_tip: facet,
                checkpoint,
            }),
            FreshnessDecision::NeverServe {
                reason,
                requires_rebuild,
            } => Ok(FreshnessDecision::NeverServe {
                reason,
                requires_rebuild,
            }),
        }
    }
}

fn cat_blob(repo: &Path, oid: Oid) -> Result<Vec<u8>, EngineError> {
    let repository = gix::open(repo).map_err(|_| EngineError::Internal)?;
    let blob = repository
        .find_blob(gix::ObjectId::from_bytes_or_panic(oid.as_bytes()))
        .map_err(|_| EngineError::CorruptMetadata)?;
    Ok(blob.data.to_vec())
}

fn is_commit(repo: &gix::Repository, oid: Oid) -> bool {
    repo.find_commit(gix::ObjectId::from_bytes_or_panic(oid.as_bytes()))
        .is_ok()
}

/// Compare effective rules through a checkpoint. Every period that starts at the root or at an
/// ancestor of `boundary` contributes to the comparison.
pub fn rules_semantically_equal(
    main_repo: &gix::Repository,
    old: &[PeriodRule],
    new: &[PeriodRule],
    boundary: Oid,
) -> bool {
    // Equal prefixes need no ancestry checks. In particular a grant at
    // boundary + 1 cannot already apply at boundary (a Git DAG has no cycles).
    let common = old
        .iter()
        .zip(new)
        .take_while(|(a, b)| {
            a.start_main == b.start_main
                && a.include_dirs == b.include_dirs
                && a.include_files == b.include_files
                && a.exclude_paths == b.exclude_paths
                && a.history_no_splice == b.history_no_splice
        })
        .count();
    let (old, new) = (&old[common..], &new[common..]);
    if old.is_empty() && new.is_empty() {
        return true;
    }
    if old.is_empty()
        && new.iter().all(|rule| {
            rule.start_main.is_some_and(|start| {
                start != boundary && crate::project::is_ancestor(main_repo, boundary, start)
            })
        })
    {
        return true;
    }
    fn effective<'a>(
        repo: &gix::Repository,
        rules: &'a [PeriodRule],
        boundary: Oid,
    ) -> Vec<&'a PeriodRule> {
        rules
            .iter()
            .filter(|rule| {
                rule.start_main
                    .is_none_or(|start| crate::project::is_ancestor(repo, start, boundary))
            })
            .collect()
    }
    let old = effective(main_repo, old, boundary);
    let new = effective(main_repo, new, boundary);
    old.iter()
        .map(|rule| {
            (
                rule.start_main,
                &rule.include_dirs,
                &rule.include_files,
                &rule.exclude_paths,
                rule.history_no_splice,
            )
        })
        .eq(new.iter().map(|rule| {
            (
                rule.start_main,
                &rule.include_dirs,
                &rule.include_files,
                &rule.exclude_paths,
                rule.history_no_splice,
            )
        }))
}

pub fn fresh_gate_for(repo: &FacetRepository) -> FreshnessGate {
    let _ = repo.path();
    FreshnessGate::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(decision: FreshnessDecision) -> NeverServeReason {
        match decision {
            FreshnessDecision::NeverServe { reason, .. } => reason,
            other => panic!("expected a fail-closed decision, got {other:?}"),
        }
    }

    #[test]
    fn incompatible_rules_distinguish_revocation_from_retained_move() {
        assert_eq!(
            reason(decide_freshness(
                false, true, true, false, false, true, false
            )),
            NeverServeReason::Revoked
        );
        assert_eq!(
            reason(decide_freshness(
                false, true, true, false, true, true, false
            )),
            NeverServeReason::RetainedMove
        );
    }

    #[test]
    fn serving_is_monotone_in_all_required_facts() {
        for fenced in [false, true] {
            for periods_match in [false, true] {
                for metadata_valid in [false, true] {
                    for rules_compatible in [false, true] {
                        for head_matches in [false, true] {
                            for lag_allowed in [false, true] {
                                let decision = decide_freshness(
                                    fenced,
                                    periods_match,
                                    metadata_valid,
                                    rules_compatible,
                                    false,
                                    head_matches,
                                    lag_allowed,
                                );
                                let can_serve = !fenced
                                    && periods_match
                                    && metadata_valid
                                    && rules_compatible
                                    && (head_matches || lag_allowed);
                                assert_eq!(
                                    matches!(decision, FreshnessDecision::ServeNow { .. }),
                                    can_serve,
                                    "facts did not classify monotonically"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    #[kani::unwind(6)]
    fn kani_freshness_never_serves_when_fenced_or_mismatched() {
        let fenced = kani::any::<bool>();
        let periods_match = kani::any::<bool>();
        let metadata_valid = kani::any::<bool>();
        let rules_compatible = kani::any::<bool>();
        let retained_move = kani::any::<bool>();
        let head_matches = kani::any::<bool>();
        let lag_allowed = kani::any::<bool>();
        let decision = decide_freshness(
            fenced,
            periods_match,
            metadata_valid,
            rules_compatible,
            retained_move,
            head_matches,
            lag_allowed,
        );
        let can_serve = !fenced
            && periods_match
            && metadata_valid
            && rules_compatible
            && (head_matches || lag_allowed);
        kani::cover!(can_serve);
        assert_eq!(
            matches!(decision, FreshnessDecision::ServeNow { .. }),
            can_serve
        );
    }
}
