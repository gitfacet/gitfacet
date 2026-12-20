# Implementation tasks

## 1. Policy timeline and move closure

- [ ] 1.1 Add real Git fixtures to `policy_store_tests.rs` for path-simplified parents, non-root adoption, invalid historical states, unrelated roots and merges adopting or discarding side policy.
- [ ] 1.2 Read raw first-parent positions and resolved policy changes in `NativePolicyStore`. Prove the retained floor, D12 and cache equivalence across pages and the 5,001st rights change.
- [ ] 1.3 Replace `Chain.linear` and `ViewError::NonLinear` in both ACL view paths and gateway readiness. Replace `merge_after_the_oldest_bound_is_refused` with positive coverage and keep negative evidence tests.
- [ ] 1.4 Enumerate exact full-ID moves per parent across merges. Track observation and main integration ranks, close chained masks to a fixed point and test later closure, return moves, duplicate blobs and recreations.
- [ ] 1.5 Validate chronological coalesced starts, fail on unresolved OIDs, and compare native and compatibility cell visibility within their respective limits.

## 2. Materialization and deterministic replay of history

- [ ] 2.1 Propagate adoption eligibility and maximum boundary per vertex. Prove each checkpoint frontier parent separately, including null results, and fall back cold on uncertainty.
- [ ] 2.2 Make ancestry and tree reads fallible. Implement bounded parent simplification, canonical join, empty-tree and no-op rules with golden object bytes.
- [ ] 2.3 Reduce inverse mapping collisions across saved and new entries, verify both map roots and test crash-safe atomic publication, invalidation and restart.
- [ ] 2.4 Bound graph, memory, ancestry and move work across all phases. Test each threshold, deadline, corrupt graph and Bloom fallback without changing visibility.
- [ ] 2.5 Verify revocation fences on read, write, race, empty facet and identity reassignment. Invalidate pre-change caches and exercise rebuild on upgrade and rollback.
- [ ] 2.6 Generate arbitrary seeded DAGs in `three_way_property.rs` through real ACL compilation. Check intermediate heads, all checkpoint positions on small graphs, sampled schedules on large graphs and an independent exhaustive ancestry oracle.
- [ ] 2.7 Compare cold, incremental and restarted objects, parent order, period bytes, map roots and reachable marker blobs. Exercise two internal targets sharing rewritten ancestry and the no-common-prefix refusal without exposing a branch.

## 3. Gateway contract

- [ ] 3.1 Cover the linear client range above a projected merge in `gateway/tests/push_native_tests.rs`. Test ordinary round trip, hidden advances, `VIEW_DIFFERS`, merge and force refusals, shallow grounding, exact lease races and unknown outcomes.
- [ ] 3.2 Register and bound the read-only replay-check route in core and gateway. Reuse caller authentication, tenant isolation, exact file authorization and freshness without exposing private state.
- [ ] 3.3 Test matching, stale and invented tips, hidden versus missing names, distinct readers, changed write rights, access loss, body limits, no-store headers, log redaction and no writes.

## 4. CLI and recovery

- [ ] 4.1 Add clap dispatch and typed output for `gfct sync`. Pin origin, repository, branch and selected profile. Test helper refresh, agent credentials, profile switches and unsupported servers.
- [ ] 4.2 Implement clean-state guards, exclusive lock, operation refs and journal. Disable implicit Git behavior including managed autostash, hooks, prompts and unrelated ref changes.
- [ ] 4.3 Capture pre-fetch tracking history and classify actual ancestry. Cover manual fetch chains, ordinary divergence, stale local bases, complete replacements, rewinds, missing evidence and uncertain pushes.
- [ ] 4.4 Check all candidate paths, run isolated native replay and verify order, metadata, scope and nonempty results. Test hidden, read-only, added, renamed, mixed, duplicate and conflicting edits.
- [ ] 4.5 Persist and verify deterministic quarantine refs and private manifests. Test idempotent reruns, manual recovery, storage failures and preservation of every original commit.
- [ ] 4.6 Journal guarded checkout and expected-old publication. Inject crashes and races at every phase, verify no edits lost, and assert no automatic push or repeated replay.
- [ ] 4.7 Test all JSON fields, exit codes and actions without a terminal, including transport errors, timeouts, redaction and no retry loops.
- [ ] 4.8 Implement explicit cleanup guards and test refusal, interrupted GC and successful pruning only in disposable exclusive clones. Verify user refs and quarantine survive.

## 5. Release evidence

- [ ] 5.1 Run focused ACL, core, facet-engine, gateway and CLI suites and end-to-end fresh clone, fetch, rewrite, recovery and push scenarios using real Git.
- [ ] 5.2 Run the existing authorization and 500-facet gates plus DAG cold, incremental and revoke cases at K=1/10/100/500. Record CPU, memory, latency, disk and bounded failures. Confirm or tune proposed limits.
- [ ] 5.3 Document supported histories, `gfct sync`, manual inspection, agent exits, purge risks and rollback. Update Cloud P-04 and P-32 only after evidence passes. Preserve P-26 and P-33 scope and P-14 limitations.
- [ ] 5.4 Validate the change strictly, reconcile canonical specifications at archive and record the ADR decision.
