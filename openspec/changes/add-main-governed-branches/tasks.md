# Implementation tasks

## 1. Main policy authority and visibility

- [ ] 1.1 Replace branch-local ACL resolution with a verified main policy snapshot shared by all
  branch views. Add tests for revocation, identity removal, reassignment and side policy files.
- [ ] 1.2 Reject `.permissions` and `.org/**` edits on non-default branches before `check_push` can
  authorize a later commit. Keep refusal text opaque.
- [ ] 1.3 Define branch visibility from the projected result. Test hidden-only, mixed-path and
  single-audience branches through v0 advertisement, protocol-v2 `ls-refs`, upload-pack, web and
  MCP routes.
- [ ] 1.4 Add uniform absent/hidden/unauthorized branch responses and document the unavoidable
  create-only ref collision oracle.

## 2. FacetEngine branches and recovery

- [ ] 2.1 Fetch all heads with `--no-tags`, raise the default `GITACL_MAX_BRANCHES` anti-DoS ceiling to `1000` (from `100` in `config.rs`/`policy_store.rs` and `200` in `sync.rs`), propagate `max_branches` directly in `policy_store.rs`, reject only strictly above `max_branches` in `sync.rs`, and prune only deleted heads. Keep the default branch required.
- [ ] 2.2 Key branch checkpoints and mappings by repository, facet key and main policy snapshot.
  Reuse immutable projected objects and validate every incoming edge before reuse.
- [ ] 2.3 Apply the same main boundary timeline and canonical DAG writer to main and branch
  projections. Add shared-ancestor OID tests before and after revoke rewrites.
- [ ] 2.4 Add `SuspendedNoAnchor` state and explicit reconciliation (writer push onto a new branch
  from a visible `main` commit, plus normal admin gateway delete when still anchored for an admin
  or upstream ref deletion pruned on sync when globally unanchored). Never synthesize a merge
  base or serve an unanchored branch.
- [ ] 2.5 Isolate non-default projection, mapping, rules and budget failures from `/ready`, main and
  healthy branches. Add branch queue and object-visit metrics within existing budgets.

## 3. Gateway reads and writes

- [ ] 3.1 Advertise only visible branch facet tips and check every upload want against a fresh
  caller-scoped branch snapshot.
- [ ] 3.2 Implement exact branch creation source (including the pre-creation `GITACL_MAX_BRANCHES` ceiling guard under the write lock), linear update, safe rewrite predicate, and deletion authorization under one repository write lock and one CAS write.
- [ ] 3.3 Test lease races, hidden commits, mixed readers, hidden policy paths, orphan roots,
  merges, remote deletion and branch ceiling behavior.
- [ ] 3.4 Preserve hidden upstream files during branch replay and refuse all side-branch policy
  edits.
- [ ] 3.5 Add branch-aware web and MCP tree, blob, directory and branch-list authorization with
  missing/hidden equivalence.

## 4. CLI and operational contract

- [ ] 4.1 Allow `gfct sync` to select the tracked non-default branch without requiring
  `refs/remotes/origin/HEAD` to name that branch.
- [ ] 4.2 Handle main rewrites that move both `origin/main` and `origin/<branch>`, retaining local
  quarantine and refusing uncertain replay.
- [ ] 4.3 Handle a deleted remote branch with a stable JSON result and no automatic recreation.
- [ ] 4.4 Document the Foundation 3 handoff for pull-request records, filtered diffs and checked
  server-side merges.

## 5. Validation and release evidence

- [ ] 5.1 Add gateway, core, FacetEngine, web/MCP and CLI tests for all requirements and scenarios.
- [ ] 5.2 Run the focused Rust and E2E suites, branch fan-out measurements and readiness isolation
  checks at the configured ceiling.
- [ ] 5.3 Run `openspec validate add-main-governed-branches --strict`, the applicable archive dry
  run and `git diff --check`.
