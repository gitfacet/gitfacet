# Foundation 2 design

## Scope and invariants

Foundation 2 adds caller-scoped branches while keeping the configured default branch, called
`main` below, as the only policy authority. The implementation target is `origin/main` commit
`7ce0851` and the code paths listed in the implementation map. A branch head selects content in
the upstream DAG. It never selects an ACL, identity directory, policy history or history floor.

The design keeps four invariants.

1. Every request resolves the caller once against the fresh verified `main` head. The resulting
   policy snapshot is used for every branch in that request.
2. A hidden-only branch is indistinguishable from an absent branch. A mixed branch is visible only
   to callers who can see at least one path in its projected view.
3. A source vertex projected under the same repository, caller and `main` snapshot has one
   canonical facet object, even when it is reached from `main` and a feature branch.
4. Every write has one exact expected-old lease, one upstream write, and one bounded uncached
   read-back. An uncertain result is never accepted.

ADR-024 records the decision. This document maps it to the code, data model and protocol work.

## Implementation map at `origin/main` `7ce0851`

| Area | Existing code and line range | Foundation 2 work |
| --- | --- | --- |
| Branch limit | `server/crates/gateway/src/config.rs:99-106`, `server/crates/facet-engine/src/policy_store.rs:73,93,200`, `server/crates/facet-engine/src/sync.rs:38,168` | Raise `GITACL_MAX_BRANCHES` defaults to 1000 (`config.rs:100` and `policy_store.rs:73,93` from 100; `sync.rs:38` from 200), propagate `self.max_branches` directly at `policy_store.rs:200` (not capped by `SyncOptions::default()`), keep `sync.rs:168`'s pre-insert `>= max_branches` ceiling guard, and enforce a post-authorization pre-creation ceiling guard under the write lock. |
| Head filtering | `server/crates/gateway/src/proxy.rs:1821-1850` | Replace default-only retention with bounded caller-filtered branch evaluation. |
| Native head storage | `server/crates/facet-engine/src/policy_store.rs:182-239` | Retain validated non-default heads under one policy snapshot and never import side policy. |
| Remote synchronization | `server/crates/facet-engine/src/sync.rs:423-464,482-542` | Fetch `refs/heads/*` with `--no-tags`, verify every returned OID, publish atomically, and prune deleted heads after validation. |
| Push admission | `server/crates/gateway/src/push.rs:700-747,836-873` | Snapshot all heads under the write lock and compare each command with the caller's branch facet tip. |
| Replay and CAS | `server/crates/gateway/src/push.rs:898-1005,1054-1144` | Add create, branch fast-forward, safe rewrite and delete predicates while preserving full upstream hidden content. |
| Facet reads | `server/crates/gateway/src/facet_read.rs:127-265` | Accept a visible branch ref only after the main-policy freshness gate and exact-want check. |
| Projection | `server/crates/facet-engine/src/project.rs:85-119,464-790` | Reuse the Foundation 1 DAG projection and map each branch source vertex through the same canonical writer. |
| Policy store | `server/crates/facet-engine/src/policy_store.rs:716-785` | Key periods, branch watermarks and policy metadata by the verified main snapshot. |
| Ref transaction | `server/crates/facet-engine/src/refs.rs:18-35,82-220` | Publish branch refs and metadata in one old-OID-checked transaction. |
| Freshness | `server/crates/facet-engine/src/freshness.rs:11-225` | Fence every branch when main permissions, identity binding or mapping validity changes. |
| Mappings | `server/crates/facet-engine/src/mapping.rs:33-220` | Maintain shared `f2m` and `m2f` roots for a fixed policy snapshot and branch watermark. |
| ACL resolution | `server/crates/core/src/acl_store.rs:35-46,570-636,991-1136` | Resolve `.org` and `.permissions` at main, then apply the result to branch trees and history bounds. |
| Replay eligibility | `server/crates/core/src/replay_check.rs:13-109` | Check branch-local edits against main-defined rights before replay and refuse side policy authority. |
| CLI recovery | `cli/src/sync.rs:471-575,578-779` | Use the checked-out branch merge ref and origin tracking ref; map an absent, hidden or suspended remote branch to the closed Foundation 1 `access_unavailable` (exit `6`) outcome. |

## Policy authority and visibility

`NativePolicyStore` loads `.org/identities.yaml` v3 or the `.org/users.yaml` v2 fallback,
`.org/groups/*.yaml` and every `**/.permissions` file from the verified `main` head. It calls
`acl.resolve_person(claimed)` before compiling any branch view. `Unlisted` and `NameTaken` map to
`403 ACCESS_DENIED`. A listed caller whose requested view is empty maps to the existing
`git-acl: no access to this repository` response.

The branch tree is projected with that policy snapshot. A side branch may contain policy-shaped
files as ordinary content, but those files cannot grant rights, change a history boundary or
change identity resolution. A push that changes `.org/**` or `**/.permissions` on a non-default
branch is refused before replay with the fixed policy-path refusal.

The advertisement path evaluates every candidate branch against the caller's projected content.
Branches with no visible path are omitted from Git `info/refs`, protocol-v2 `ls-refs`, web branch
selectors and MCP responses. Direct requests for a branch name MUST look up the caller's
pre-resolved visible branch set rather than triggering on-demand projection for an unauthorized or
hidden branch, so hidden-only and suspended branches return both the same opaque response and the
same timing class as an unknown branch name (P-14). A branch with mixed visible and hidden paths is
advertised to the caller who can see its visible paths. The response contains no hidden branch OID
or private path. A create-only name collision can still reveal that a shared ref name is occupied to an authorized
writer, and hitting the repository-wide `GITACL_MAX_BRANCHES` operational ceiling during a valid
branch creation reveals only that the total repository head limit has been reached (never hidden
branch names, OIDs, paths or identities). Both are documented P-14 create-only residual oracles
with fixed redacted responses, evaluated only after caller authorization and source validation.

The freshness gate rechecks main before a pack, web read, MCP read or push. A revoke, identity
removal, directory closure or identity reassignment on main fences every old branch namespace.
The advertisement cache key is `(RepoKey, main_head, visible_branches_digest, filter_sha256)`.
The digest covers every visible branch name and tip, so an update, deletion or suspension of one
feature branch invalidates the caller's advertisement immediately.

## Shared DAG and suspended branches

Foundation 1 supplies the ordered main boundary timeline, all-parent reachability proof,
retained-move closure and canonical commit writer. Foundation 2 supplies each branch's source
head to that same projection function. For a fixed `(repository, principal, main_policy_snapshot,
source_vertex)`, `f2m` and `m2f` resolve to the same facet object regardless of whether the source
vertex is reached through main or a feature branch. Parent order, simplified ancestors, commit
bytes and mapping representative follow Foundation 1 rules.

A branch with no visible common ancestor with the current projected `main` timeline for a caller
becomes `SuspendedNoAnchor` in that caller's view (and globally when no upstream common ancestor
with `main` exists). The engine removes it from advertisement and read routes for affected callers,
keeps its private upstream and facet objects intact, and never invents a merge base. Through the
gateway, a branch that is suspended for the caller cannot be fast-forwarded, force-pushed or
deleted, preserving `controle-push`'s uniform opaque refusal and fresh exact-lease requirement for
suspended, absent and unauthorized branches. Reconciliation is explicit:
- any authorized writer can push salvaged local commits onto a new branch name created from a
  visible `main` tip under standard linear `check_push` rules;
- removing the obsolete ref uses the normal gateway delete path (with its advertised exact lease)
  when the branch remains visible and anchored to a repository `admin` (per-caller suspension after
  a narrow revocation), or direct deletion on the upstream host by an operator when the branch is
  globally suspended (no upstream anchor even for repository admins), after which `MainRepository`
  prunes the ref on the next validated snapshot.

Checkpoint metadata stores the branch upstream watermark, facet tip, policy snapshot, period root,
`f2m` root and `m2f` root. Reuse requires verified ancestry, identical policy semantics and move
masks, complete parent frontiers, valid metadata and the same mapping version. A revoke, retained
move, shifted floor, rewrite, missing object or untrusted restore fences affected checkpoints and
forces a root or earliest-safe rebuild. A failed branch transaction leaves no visible partial ref.

Branch fan-out is bounded by `GITACL_MAX_BRANCHES` and the existing engine history, period,
canonical-blob, ancestry, memory and wall-time limits. Branch-specific queue and object-visit
counters are charged to the same deadline. Exceeding a branch budget hides that branch and emits a
redacted alert. It does not fail `/ready`, hide main or replace a healthy branch cache. A main
policy or main storage failure keeps the existing repository-wide 503 readiness behavior.

## Branch write predicates

Each receive-pack request contains exactly one `refs/heads/<branch>` command. Tags, namespaces,
push options and multiple commands are refused before an upstream call.

### Creation

Creation uses `old = 0000…` and a source that is an existing, currently visible facet tip for the
caller. The source may be main or another visible branch. Orphan roots, hidden bases, stale
ancestors, ambiguous sources and occupied names receive the fixed opaque refusal. After caller
authorization and source validation under the write lock, if the current upstream head snapshot
already contains at least `GITACL_MAX_BRANCHES` total heads, creation MUST be refused with
`Code::Branch` and a fixed redacted message before any upstream write (while fast-forward updates,
safe rewrites and deletions remain operational at the ceiling). The first new
commit has the visible source tip as its exact parent. The range is non-empty, linear and checked
sequentially against the current main policy. The upstream write uses an empty expected-value
lease.

### Fast-forward update

An ordinary update requires `cmd.old` to equal the caller's current facet tip for that branch. The
new range is a non-empty single-parent chain. Each commit passes `check_push` sequentially under
main. Replay begins from the full upstream branch head, so hidden files remain in the replay tree
and only authorized changes are applied. The branch write uses one exact
`--force-with-lease=refs/heads/<branch>:<old>` and one bounded read-back.

### Non-fast-forward update

The default branch never accepts a non-fast-forward update. A non-default rewrite is accepted only
when all predicates hold.

- The expected-old lease equals the current upstream branch tip.
- The old branch range since its merge-base with main contains no hidden path or commit outside
  the caller's readable and writable facet.
- The new base is a visible commit on main or a visible ancestor of main.
- The new range is complete, linear and checked under the current main policy.
- No policy file is changed on the non-default branch.
- Replay preserves hidden files and valid policy state from the full upstream branch base.

Unknown, hidden or mixed-authority evidence fails closed with the opaque `fast-forward` refusal.
`--force-with-lease` is the only force mechanism. A failed lease never retries the write.

### Deletion

Deleting main always fails. Deleting another branch requires a fresh exact lease and either:
- repository-admin authority (`admin` at repo root under fresh `main`), or
- a **non-empty** union of paths touched across all commits in the branch range `anchor..branch_tip`
  (preventing vacuous authorization on empty-diff or no-op branches, including commit+revert
  pairs with empty net diff) AND `write`/`admin` authority under fresh `main` over every path in
  that union.

A branch with zero touched paths relative to its `main` anchor can only be deleted by a repository
`admin`. A narrow-facet caller cannot delete a branch containing changes outside that scope.
Absent, hidden and unauthorized branches share the same opaque refusal. Successful deletion removes
the branch ref and its served facet only after the replacement branch snapshot is durable.

## Reference synchronization and readiness

`MainRepository` requests a bounded head list, rejects an over-limit response without publishing a
partial snapshot, fetches missing objects into one store, verifies every expected OID, sets `HEAD`
to main and prunes refs absent from the validated snapshot. Tags and non-head namespaces remain
absent. A deleted feature branch is removed from future advertisements after the new snapshot is
committed.

Main rule loading keeps the Foundation 1 fail-closed behavior with `GITACL_RULES_FAIL_SECS=30`.
A broken main policy, invalid period, unprovable main boundary or timeout returns generic 503,
keeps `/ready` at 503, logs `ALERT rules unavailable` without paths and never serves old main
rules. A failure limited to a feature branch hides only that branch. Healthy main and other
branches remain ready and available.

## `gfct sync` on tracked non-default branches

`gfct sync` continues to use the guarded Foundation 1 flow. Before fetch it saves local HEAD,
the tracked tip and reflog evidence. It fetches exactly the checked-out branch's configured merge
ref, proves the old remote line, and replays only proven eligible local commits. Rewrites, dirty
work, conflicts, unknown ancestry and missing rights retain the existing quarantine and stable
exit behavior.

When the tracked remote branch is absent from remote advertisement (whether deleted remotely,
hidden by a revocation, or suspended after a `main` rewrite), `gfct sync` cannot distinguish those
states without leaking P-14 metadata. It therefore preserves Foundation 1's closed JSON outcome
contract, returning `status: "access_unavailable"`, `exit: 6`, and `action: "check_access"`,
leaving the local branch, working tree and local evidence intact, and never recreating the remote
ref or pushing.

## Foundation 3 handoff

Foundation 2 exposes authoritative, caller-scoped branch tips and a checked server write boundary.
Foundation 3 may store pull-request records outside Git, compute filtered diffs between two already
authorized branch tips and request a reviewed merge through this same checked write path.
Foundation 3 must use the branch visibility and main-policy checks again at execution time. It may
not create a second ACL authority, read hidden branch names, bypass the exact lease, or ask
FacetEngine to publish a synthetic merge. Review permissions, comments, merge buttons, CI status
and automatic merge commits remain outside Foundation 2.

## Verification plan

The implementation is complete only when the following properties are covered by unit and
integration tests.

- A revoke on main fences every branch before any object is sent.
- A hidden-only or suspended branch has the same opaque response and timing class (no on-demand
  projection work on direct request) as a missing branch across Git, web and MCP.
- A visible branch created from a visible tip has a linear checked range and one conditional write.
- A safe rewrite preserves hidden files and refuses mixed-authority evidence.
- A deleted branch is pruned only after a validated all-head snapshot, and non-admins cannot delete
  empty-diff/zero-change branches.
- A malformed feature branch leaves `/ready`, main and healthy feature branches available.
- Shared source vertices have identical facet OIDs across branches under one main snapshot.
- `gfct sync --json` returns the closed Foundation 1 `access_unavailable` (exit `6`) outcome when a
  tracked branch is absent, hidden or suspended remotely without recreating the ref.
