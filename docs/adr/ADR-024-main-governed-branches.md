# ADR-024 — Main-governed multi-branch support

## Status

**Proposed, December 20, 2026.** This is Foundation 2 for P-13 and P-33. It is built on
Foundation 1 in [ADR-023](ADR-023-dag-merges-and-rewrite-recovery.md), whose implementation is
at `origin/main` commit `7ce0851`. It does not introduce pull requests, CI/CD, host merge
buttons or tag serving.

## Context

ADR-016 carried `.org/` and `.permissions` on every branch. That implementation was reverted in
PR #224 because a branch could retain an old directory after a revoke on `main`, advertise a
confidential name, and authorize writes against a policy that no longer represented the
repository. The current code still reflects the one-branch interval. `GatewayConfig` parses
`GITACL_MAX_BRANCHES` with a default of 100 (`server/crates/gateway/src/config.rs:99-106`), but
`NativePolicyStore::cap_heads` drops every non-default ref (`server/crates/facet-engine/src/policy_store.rs:182-191`),
`sync_main_locked` fetches only `refs/heads/<default>` and prunes the rest
(`server/crates/facet-engine/src/sync.rs:423-464,516-542`), and the gateway retains only the
default head in `resolve_branches_check` (`server/crates/gateway/src/proxy.rs:1821-1850`).

The gateway already has useful safety primitives. It takes the repository write lock before
reading the branch snapshot (`server/crates/gateway/src/push.rs:700-747`), checks `cmd.old`
against the caller facet tip (`server/crates/gateway/src/push.rs:836-873`), invokes
`check_push` for every parsed commit (`server/crates/gateway/src/push.rs:1054-1071`), replays
against an upstream base and writes with `--force-with-lease`
(`server/crates/gateway/src/push.rs:1074-1144`), and performs bounded read-back. The current
rewrite path nevertheless uses branch-local rules and allows a full-view branch admin to
rewrite a non-default branch (`server/crates/gateway/src/push.rs:898-1005`). Web and MCP facet
reads currently require the default branch (`server/crates/gateway/src/facet_read.rs:134-165`).

Foundation 1 establishes deterministic DAG projection and recovery. Its design requires one
main policy timeline, shared projected objects for shared source vertices, a revocation fence,
and withholding an ungrounded history when no common prefix remains
(`openspec/changes/add-dag-merges-and-rewrite-recovery/design.md`, Sections A, A5 and A6).
Foundation 2 must make those guarantees true for every served branch while keeping `main` as the
only policy authority.

## Decision

### 1. One policy authority

For a repository, the current verified head of the configured default branch, called `main` in
this record, is the sole source of effective permissions, directory membership, policy-file
visibility and history boundaries for every branch. The engine loads `.permissions` and `.org/**`
from `main` at the fresh policy snapshot. A side branch is ordinary content and cannot change
rights, identity resolution, history starts or retained moves.

A non-default push that changes `.permissions` or `.org/**` is refused before replay with the
same opaque policy-write refusal used for an unauthorized path. Such files may exist in an
upstream branch created outside GitFacet. They are never authority and are never served as policy
metadata. A revoke, directory removal or identity reassignment on `main` arms the existing
freshness fence for every branch facet before the next advertisement, read, fetch or push.

A branch view is keyed by `(repository, branch, main_policy_snapshot, principal)`. The policy
snapshot contains the verified `main` head, periods and move masks. The branch head only selects
the content DAG projected under that snapshot.

### 2. Branch visibility and protocol confidentiality

The server obtains all heads with a bounded `BranchSnapshot`, then evaluates each branch with the
caller resolved against the same `main` ACL. A branch is advertised only when its projected view
contains at least one visible path. `info/refs`, protocol-v2 `ls-refs`, `upload-pack`, and receive
advertisements include only those visible branch names and their caller-specific facet tips.
Tags and all non-head refs remain excluded.

A branch whose entire tree and history are hidden for the caller is indistinguishable from a
non-existent branch. It is absent from advertisement, web branch selectors and MCP responses, and
a direct branch read returns the same opaque not-found or no-access result as an unknown branch.
A branch with mixed visible and hidden paths is visible because its name is metadata associated
with content the caller can read. The facet contains only the visible paths. A branch with
single-audience paths is visible to that audience and absent to other audiences. Branch creation
and updates use the same test at the resulting tip, so a branch never becomes advertised solely
because a hidden path changed.

This removes the hidden-only branch-name leak. A caller who can write in a visible path can still
learn that a colliding name is occupied because Git's shared ref namespace has an unavoidable
create-only CAS result. The response is a fixed `Code::Branch` or `Code::Unauthorized` line and
never gives an OID, path, owner or timing promise. This residual oracle is documented as the
remaining P-14 limit.

Every web or MCP route that returns a tree, blob, directory, diff or branch list resolves the
caller against the current `main` snapshot before reading the requested branch. A hidden path and
an absent path have the same response. No route accepts a client-supplied policy head or branch
ACL.

### 3. Shared main timeline and rewritten ancestors

For each branch, `FacetEngine` projects source commits using the same ordered `main` boundary
timeline, policy periods, retained-move closure and canonical commit writer. A source vertex
shared by `main` and a visible branch therefore receives one facet OID for the fixed
`(repository, main_policy_snapshot, principal, source_vertex)` tuple. This remains true after a
revocation rewrite because both projections reuse the same main snapshot and mapping roots.

If a branch has no visible common ancestor with the current projected `main` timeline, the engine
marks it `SuspendedNoAnchor`. It removes the branch from advertisements and read routes, keeps
its private upstream and facet objects for recovery, and never synthesizes a merge base. The
branch becomes eligible only after an authorized re-anchor or reconciliation creates a linear
range from a visible commit on `main` or another visible branch and every new commit passes
`check_push` under the current main policy.

### 4. Branch write contract

Each receive-pack request contains exactly one `refs/heads/<branch>` command. Tags, namespaces,
options and multi-ref pushes are refused. The command is checked under the per-repository write
lock against a fresh snapshot and a fresh `main` policy.

* Creation with `old = 0000…` requires a source tip that is an existing, currently visible facet
  tip for the caller. The source may be `main` or another visible branch. Orphan roots, hidden
  bases, stale ancestors, ambiguous source tips and a name collision all receive an opaque
  refusal. The first new commit has the visible source tip as its exact parent. Every new commit
  is linear and runs through `check_push` under the main policy. The upstream write uses an empty
  expected-value lease.
* A fast-forward update requires `old` to equal the caller's current facet tip for that branch.
  The new range is a non-empty single-parent chain. Each commit is checked sequentially under the
  current main policy, policy-file edits are refused, and replay starts from the branch's
  upstream head. Hidden files remain in the replay tree because replay begins from the full
  upstream branch base and applies only authorized changes.
* A non-fast-forward update on a non-default branch is accepted only when all of the following
  hold. The expected-old lease equals the current upstream branch tip. The old branch range since
  its merge-base with `main` contains no hidden path or commit outside the caller's readable and
  writable facet. The new base is a visible commit on `main` or a visible ancestor of it. The new
  range is linear, complete and every commit passes `check_push` under the current main policy.
  The resulting replay preserves the branch's hidden files and valid policy state. Any unknown,
  hidden or mixed-authority evidence fails closed with the opaque `fast-forward` refusal. The
  default branch never accepts non-fast-forward updates.
* Deletion of `main` is always refused. Deleting another branch requires a fresh exact lease and
  either repository-admin authority or write/admin authority over every path changed by the
  branch relative to its main anchor. A narrow-facet caller cannot delete a branch containing
  changes outside that scope. Absent, hidden and unauthorized branches share the same opaque
  refusal.

The gateway performs one upstream CAS write and one bounded uncached read-back. It never retries a
write or accepts a client merge. `--force-with-lease` is the only force mechanism and is used only
for the safe non-fast-forward predicate above.

### 5. Materialization and operational bounds

`MainRepository` keeps one shared object store. It fetches up to `GITACL_MAX_BRANCHES` heads,
which remains 100 by default from `GatewayConfig`. Fetches are `--no-tags`, bounded, and prune
only deleted branch refs. A branch checkpoint stores its upstream watermark, facet tip, periods,
`f2m` and `m2f` roots under the same `(repository, facet_key, main_policy_snapshot)` identity.
Branches reuse immutable projected objects and mapping entries. They never import unverified
metadata from another policy snapshot.

A non-default branch error, invalid policy file, missing mapping or exceeded branch-specific
budget hides only that branch and records a redacted alert. It does not fail `/ready`, hide
healthy branches or replace the default branch cache. A default-branch policy or storage failure
keeps the existing repository-wide readiness failure.

The branch fan-out is bounded by the existing history, periods, memory and wall-time budgets in
`EngineConfig` and `AclStore::Limits`. The implementation adds explicit branch queue and object
visit accounting. It publishes one complete facet transaction with old-OID checks, and a failed
branch build leaves no partially visible refs.

### 6. Foundation 3 handoff

Foundation 2 provides authoritative branch refs, caller-scoped visibility, main-governed policy,
linear checked branch writes, safe branch deletion and bounded rewrite recovery. Foundation 3 may
store pull-request records outside Git, compute filtered diffs between two already authorized
branch tips, and ask the gateway to merge a reviewed range through the same server-side checked
write path. Foundation 2 does not define review permissions, comments, merge buttons, CI status,
or automatic merge commits.

## Consequences

- A revoke or identity removal on `main` applies to every branch before the next operation.
- Branch-local policy drift is eliminated. A side branch can carry policy files as ordinary data,
  but those files cannot grant access or change history boundaries.
- Mixed-path branches expose their names to readers of their visible paths. Hidden-only branches
  remain undiscoverable. The shared namespace still has the documented create-only collision
  oracle.
- Feature branches survive a main rewrite when shared ancestors remain provable. Branches without
  a visible common anchor are suspended rather than served with an invented history.
- The service fetches more refs and maintains more checkpoints. `GITACL_MAX_BRANCHES=100` is the
  hard bound, and a failed feature branch is isolated from readiness and `main`.
- Pull requests and CI/CD can build on stable branch tips and server-side checks without
  introducing a second permission authority.

## Rejected alternatives

- **Branch-carried permissions.** Rejected because stale `.org/` and `.permissions` bypass a main
  revoke and reproduce the failure that led to PR #224.
- **Advertise every branch and filter after fetch.** Rejected because branch names are metadata
  and hidden-only names violate P-13.
- **Authorize a branch from its own policy files.** Rejected because it creates rule drift and
  allows side-branch escalation.
- **Allow arbitrary force-pushes.** Rejected because a facet cannot prove that hidden commits are
  safe to erase. The explicit predicate is required.
- **Use a synthetic merge base after revocation.** Rejected because it could resurrect revoked
  history or leak an unanchored branch.
- **Make branch failures repository-wide.** Rejected because one malformed feature branch must
  not take down `main` or `/ready`.

## References

- [P-04, P-13, P-14, P-23, P-24, P-26, P-30, P-32, P-33 and P-38](../../blueprint/hard-problems.md)
- [Cloud guarantees](../../blueprint/gitfacet-cloud.md)
- [ADR-016 — superseded multi-branch support](ADR-016-multi-branch.md)
- [ADR-021 — materialized FacetEngine](ADR-021-materialized-facets-engine.md)
- [ADR-023 — DAG merges and rewrite recovery](ADR-023-dag-merges-and-rewrite-recovery.md)
- [Foundation 2 OpenSpec change](../../openspec/changes/add-main-governed-branches/proposal.md)
- [`GatewayConfig`](../../server/crates/gateway/src/config.rs:99-106)
- [`proxy.rs`](../../server/crates/gateway/src/proxy.rs:1821-2102,2163-2290)
- [`push.rs`](../../server/crates/gateway/src/push.rs:700-1144,1552-1770)
- [`facet_read.rs`](../../server/crates/gateway/src/facet_read.rs:127-265)
- [`sync.rs`](../../server/crates/facet-engine/src/sync.rs:140-176,423-542)
- [`policy_store.rs`](../../server/crates/facet-engine/src/policy_store.rs:182-239,716-785)
- [`project.rs`](../../server/crates/facet-engine/src/project.rs:85-119,464-790)
- [`refs.rs`](../../server/crates/facet-engine/src/refs.rs:18-35,82-220)
- [`freshness.rs`](../../server/crates/facet-engine/src/freshness.rs:11-225)
- [`mapping.rs`](../../server/crates/facet-engine/src/mapping.rs:33-220)
- [`acl_store.rs`](../../server/crates/core/src/acl_store.rs:35-46,570-636,991-1136)
- [`replay_check.rs`](../../server/crates/core/src/replay_check.rs:13-109)
- [`cli/sync.rs`](../../cli/src/sync.rs:471-575,578-779)
