# Design

## Context and scope

This is a proposed change to the Git path. Throughout, `main` means the configured default
branch. H is the freshly verified upstream head, V the caller's published facet tip. A source
OID belongs to the private repository. A facet OID identifies a Git object a caller may see.
A commit common to several histories is projected once for a fixed repository, caller view
and main policy snapshot. No branch name, wall clock or host service enters the commit bytes.

### Implementation map

Line numbers refer to [e6e6c99](https://github.com/gitfacet/gitfacet/tree/e6e6c999dfb2f1a4d7bc7895b12188873765ef81).
Server paths below are relative to `server/crates/`, with `engine` standing for `facet-engine/src/`; `cli/` paths are relative to the repository root.

| Current implementation | Consequence for this change |
| --- | --- |
| `core/src/acl_store.rs:154–183,573–639,929–1008` | Both `compute_view` and `compute_native_view` check `bounds` against `Chain.linear`. `chain_at` stops at a merge. Replace the proof in both paths and remove `ViewError::NonLinear` and its gateway arms (`gateway/src/proxy.rs:1939–1990`). |
| `core/src/acl_store.rs:669–841,889–927`, `engine/policy_store.rs:589–847` | `history_at` derives `from_root` from log parents. `rights_log` uses a path-limited first-parent walk and synthesizes prior policy parents on cache extension. `moves_at` stops before processing a merge. Neither shortcut establishes raw ancestry. |
| `acl/src/periods.rs:34–69,138–205`, `acl/src/facet_periods.rs:286–351,354–529` | `RightsHistory` holds `states`, `from_root` and `moves`. `readable`, `cell_start` and `native_view_unbounded` already compile continuing access, D12, retained moves and ordered `NativeView.periods`. Keep the cell model. |
| `engine/project.rs:85–237,289–408,452–485` | `history` already topologically sorts the DAG. `active_rule_index` propagates a maximum with one fallback index. Multi-period forks can force a cold walk. `is_ancestor` currently continues on unreadable parents. Security proofs need a fallible, bounded traversal. |
| `engine/project.rs:508–631`, `engine/commit.rs:19–58`, `engine/mapping.rs:33–76,211–283` | The engine already filters trees, simplifies parents and stages two maps. `rewrite_commit` constructs a gix commit with empty extra headers. Sequential mapping inserts can overwrite the same key. |
| `engine/periods_codec.rs:43–120,179–211`, `engine/freshness.rs:87–226,244–310` | The v1 codec preserves chronological order. `from_native_rule` can turn a failed start resolution into `None`. `rules_semantically_equal` compares prefixes/effective rules. Validate starts and the complete reuse frontier before trusting either. |
| `engine/sync.rs:405–469,516–543`, `engine/bloom.rs:20–157` | `sync_main_locked` fetches only the default ref and prunes others. Its parent closure already includes merged sides. Optional changed-path data is bounded and may be absent. |
| `gateway/src/push.rs:474–501,869–912,1007–1051,1117–1141,1494–1540,2390–2406,3702–3750` | `is_main_only_update`, `cmd.old`, ancestry and new-parent counts guard `Work::replay_on`. Its index starts at full H. `refusal_status` maps `FastForward` to `fetch first`. Dormant non-default paths confer no exception. |
| `engine/replay.rs:46–154,243–339`, `gateway/src/push.rs:96,2265–2295` | The engine staging API splices sequentially with the last rule and one parent. It is distinct from gateway replay. A different pusher view can trigger `VIEW_DIFFERS` after read-back. Neither path reconstructs client merges. |
| `cli/src/main.rs:26–82`, `cli/src/validate.rs:23–89` | Today clap dispatches `auth` and `validate`. The latter runs `acl::validate_tree` locally and returns typed output. It cannot authorize a replay from a partial tree. |
| `cli/src/login.rs:1071–1139`, `cli/src/credential.rs:47–106`, `cli/src/store.rs:246–305` | Sign-in already scopes `pull.rebase=true` and `rebase.autoStash=true` by origin. Reuse the locked profile store, exact-origin helper and `GF_PROFILE` selection. |

## Goals and non-goals

Support bounded full-source merge histories, preserve stable OIDs under pure extension, and
make a replaced facet recoverable without a person interpreting Git output. Preserve the
current identity, visibility, admission, anti-splicing and one-write contracts. The
[Cloud matrix](../../../blueprint/gitfacet-cloud.md) remains a statement of shipped behavior.
Opening a host for import, exposing additional refs, enabling merge writes, automating pushes
and erasing remote devices are separate decisions.

## A. Projection

### A1. Prove the main timeline

Read the actual ordered parent headers of H and its ancestors. Walk parent zero through
merges. At each main commit compare the resolved policy tree to its **first** parent
(empty baseline at a root), including root and nested `.permissions` and `.org/`. A merge M
taking its second parent's policy unchanged still creates a state at M if different from
parent zero. A discarded edit creates none. Side policy files are ordinary filtered content
under the selected main rule, including the root-read restriction on `.org/`. A local
grant, revoke, invalid policy or directory binding there has no authority.

Validate H and resolve the stable principal there before compiling any view. Keep the latest
5,000 policy changes, requesting one extra to detect truncation. Let A be the first valid
main state in the retained window. Without a valid head refuse. A prior invalid state grants
nothing without a preceding valid state. Between valid states D12 takes their intersection
per cell. A log with no provable adoption must never imply unrestricted history. Verify
`from_root` against the raw commit at A and the untruncated window. A path-limited
`rev-list --parents` may hide parents even for a non-root adoption commit. A minimal
regression fixture is one ordinary root followed by a commit adding `.permissions`.
`git rev-list --first-parent --parents HEAD -- .permissions` reports the latter alone,
while `git rev-list --parents -1 HEAD` includes its real parent.

Write `x ≤ y` when x equals y or is reachable from y through any parent. Enforce `A ≤ c`
as a separate eligibility bit **even if A is the true main root**. This excludes unrelated
roots later joined by a merge. An ineligible vertex maps to null regardless of its tree.
The adoption commit may expose the authorized snapshot, never earlier commits. A new cap
floor is equivalent to a new adoption for projection. Invalid edges, gaps, ambiguous starts,
missing objects and exhausted scans fail closed. No truncated walk is evidence of a root.

### A2. Compute restrictions before assigning periods

For every directory or file cell in the union of retained main states, find its maximal
unbroken readable suffix through H. An unreadable cell at H has no start and is absent
everywhere. Otherwise its start is the first state after its last denial, or A if always
readable. Preserve the existing most-specific file and directory semantics. A grant after
a revoke starts a fresh interval. Re-evaluate the **whole** timeline at H before reusing
anything. A maximum over historical grants alone would be unsafe.

**Exact moves.** Continue `moves_at` past merges. Compare each resolved tree with each
ordered parent separately, including parent zero at M, never a combined merge diff. Use
full blob IDs, raw NUL-delimited paths, and `pair_renames` (`core/src/acl_store.rs:102–141`)
on deleted and added files per edge. Within an equal-content group pair equal basenames
first, then sorted remaining paths, once each. Deduplicate identical observations. Reject
unrepresentable input instead of lossy matching. Edits combined with renames, separated
delete/add and copy/delete retain their existing P-03 limits.

Use two positions for a move observed on edge `p → c` with eligible endpoints.

- Its **observation** is c. Its effective permission state is the latest main state ≤ c.
- Its **cut** I(c) is the earliest main first-parent commit containing c in its ancestry.
  For a main commit this is c. For newly integrated side work it is the outer main merge M.
  Compute the minimum reachable main position by seeding main vertices with their rank
  and propagating minima to parents in reverse topological order. No side commit becomes
  a policy boundary. Keep observation and integration positions separately until compiling
  `Move { commit: I(c), state: index_at_I, from, to }`. The current `state` field alone
  cannot encode both.

For `P → Q` retain the cut if P was readable by permissions in a retained state before
the cut and Q is invisible at c. Start with cell visibility at c. An already retained
`Q → R` at D also hides Q at c when `D ≰ c`. Compute the least fixed point of these
monotone exclusions, including chains first integrated together. Index observations by
destination and enqueue each newly hidden source once per cut. Process main cuts newest
first, resolving same-cut dependencies to closure. Never let a side-only proposal grant
access. For each retained pair exclude P wherever `I(c) ≰ vertex`, including an old fork
merged later. A new P at or after the cut follows ordinary permissions. This conservative
path rule can hide unrelated uses before integration, including a side recreation before M.
A main recreation after M survives. No move before A contributes. Never drop a restriction
to make the work fit. Recompute the same set after a destination closes or is re-granted.

For example, a side moves `a → b` and then `b → closed/c`. Even if M resolves away b,
both old names must be masked before M. A plain `git rm a` with no matching addition creates
no cut. A merge resolving a move versus parent zero still counts if the other parent already
has the resolved tree.

### A3. Label the complete DAG

Coalesce grants and retained cuts at the same main OID. Order distinct starts `G1…GB` by
increasing first-parent rank. Compile cumulative rules `R0…RB` with the existing ACL
compiler, applying each cut's post-state at the cut itself. R0 has no start, and is empty
before a non-root adoption. Validate every non-initial start as a real main boundary.
A failed OID conversion must be an error. Verify consecutive pages and cached state ranks.
Replace both linear-suffix checks with this ordered-boundary validation.

```text
for c in parents_before_children:
    eligible[c] = (c == A) or any(eligible[p] for p in parents(c))
    label[c] = max({0, start_index.get(c, 0)} ∪ {label[p] for p in parents(c)})
    F[c] = project(tree(c), R[label[c]], [F[p] for p in parents(c)]) if eligible[c] else null
```

All parents must be known, including any outside the incremental walk. Index zero is the
default for a genuine root or absent start, never a substitute for missing parent evidence.

```text
main    A---G1---G2-----------M---R---G3
         \       /           /
side      s1---s2-----------s3
```

Here G2 also takes s2 as a parent. At H=M, G1 grants x and G2 grants y. The side has
neither grant in its ancestry. Even after merging s2, s3 still has label zero. M inherits
both. If s3 instead merged G1, that join and its descendants would inherit x only until
they also contained G2. At H=R a revoke of x removes it from all vertices. At H=G3 a new
grant of x exposes only the G3 snapshot onward. Indices may be renumbered between snapshots.

**Proof.** Each boundary is on one chain. For any vertex, the set of starts reachable
through its parents is a union of prefixes, hence a prefix with the largest parent index.
Adding a start at the vertex yields precisely the recurrence above by induction. A fork
before G with no intervening ancestry from G cannot reach G, regardless of timestamp, nesting,
or when the fork is merged. G and its main descendants can. The suffix test eliminates
revoked cells even on descendants of earlier grants. Every emitted tree is filtered under
its own label, and every parent is an already filtered result or omitted. Thus induction on
the projected edges excludes forbidden path versions and ancestry through **every** parent.
This is a path and reachability guarantee. The same bytes may legitimately occur in a later
authorized snapshot or another visible file. Historical free text is outside this proof.

### A4. One canonical object function

1. Filter the source commit's actual tree, including conflict resolutions, using the existing
   `(rule_id, tree_oid, path_prefix)` cache. Never reconstruct a merge by unioning parents.
2. Resolve projected parents in the original commit header order. Remove proven nulls, keep
   the first occurrence of each OID, then simultaneously drop each strict ancestor of another
   survivor using the **facet** graph. Keep the relative order even if parent zero disappears.
   Do not sort parents by OID, compare source ancestry or deduplicate by tree. An unreadable
   edge is an error. Apply the same rule to octopus and nested merges.
3. No eligible content and no surviving parents gives null. A nonempty root emits a root.
   With history and an active view, a last deletion uses the real Git empty tree. With one
   survivor and the same tree inherit its OID, including empty-on-empty and redundant merges.
   With one different tree emit a child. With two or more survivors always emit the join,
   including an empty result or all equal trees. Independent visible lineages are themselves
   visible history. No access at H yields no served ref.
4. Use `commit::rewrite_commit` for every emitted object. Serialize tree, ordered parent
   headers, source author and committer including timestamps and offsets, optional encoding,
   blank line and message bytes. Drop all extra headers including `gpgsig`, `gpgsig-sha256`
   and `mergetag`. Never inject IDs, trailers or local time. Hidden-only collapsed commits
   contribute no message. An emitted join or a mixed commit retains its message (P-02).
5. Record every non-null effective result in `m2f`, including inherited tips. Only emitters
   contribute to `f2m`. Two distinct source commits may emit identical bytes. Select the
   lexicographically smallest raw source OID among emitters, including the prior checkpoint
   value. This commutative minimum replaces last-writer-wins and proves no unique inverse.
   Sort mapping entries canonically. Publish both roots, periods, upstream watermark and
   facet tip or deletion in one old-OID-checked transaction. Never expose private metadata.

For fixed policy and source bytes, identical projected parents imply identical simplification,
tree and commit bytes. Roots establish the base case. Induction therefore gives the same
objects under any valid schedule, and the map reduction gives identical metadata roots.
Under a pure grant the rule on all old vertices is extensionally unchanged. A dropped old
parent remains reachable through a retained descendant. The old tip is thus an ancestor of
the new tip or equal to it, even when the grant is a merge or exposes no file.

### A5. Reuse, publication and limits

Keep `GF-FACET-PERIODS\0v1\0`, sorted path lists, chronological rules, rule IDs and
canonical blob hash. Prove H's raw timeline, adoption, move closure and caller binding
independently of the hash. Start a new projection implementation version on deployment
by fencing and invalidating old materializations and caches before admission. Rebuild under
one version per repository, including after rollback. Never let a restored pre-change
watermark authorize an old graph. Keep golden linear fixtures to detect unintended drift.

A checkpoint L needs verified objects, atomic metadata and ancestry `L ≤ H`. Compare the
effective policy, floor and masks for the complete reused closure. A proven unchanged prefix
plus grants strictly after L is reusable. For **each** incoming edge to the delta, recover
the parent's exact label, eligibility and effective OID under the target snapshot from
verified data or recompute them. A cached index needs identical numbering. One `cp.active`
only suffices if all cuts share that label. Absent `m2f` cannot distinguish null from lost
metadata. Walk back to proven parents or restart cold, as today's multi-period fallback can
already do. Never import another branch's unverified map entries. Revoke, retained move,
shifted floor, rewritten source or untrusted metadata invalidates affected history before
reuse. A stale namespace may lend proven immutable objects only behind the fence.

Preserve Freshness Gate checks at advertisement, upload and writes, including identity
reassignment, latest H, exact authorized wants, hardened namespace, pre-unlock fencing
and no stale fallback. Check H again before publication if the lock was released. Discard
raced work. Empty updates retain a watermark and remove the served tip. Failure during
projection leaves staged objects unreachable and the old revoked view fenced.

| Work | Bound and failure |
| --- | --- |
| Policy | `core/src/acl_store.rs:36–46,273–283` sets `MAX_RIGHTS_LOG=5,000` states, `CHAIN_PAGE=2,000`, `RENAMES_PAGE=500` and `MAX_CHAIN_WALK=250,000`. Only a proven rights-log overflow narrows the floor. A short inconsistent page or an incomplete move scan fails. |
| Projection | `engine/lib.rs:58–83` and `project.rs:411–440,520–524` set `EngineConfig` defaults of 250,000 history commits per walk, 5,000 periods **including R0**, 65,536 bytes for the **whole** canonical blob and 300 seconds rebuild time. These are independent. 5,000 retained states need not fit. The legacy 32 KiB URL limit is separate. |
| DAG | For V vertices, E parent edges and B starts, the existing ordered ready set costs `O(E + V log V)` time. Labeling and integration ranks take `O(V + E + B)` expected time, `O(V + B)` extra space over the graph. No per-vertex boundary bitmap is needed. |
| Additional work | For fan-in d, ancestor simplification needs at most `d(d−1)` bounded reachability queries, each worst-case linear in the visited graph. Tree entries, policy cells × states, diff bytes, pairing and move dependencies cost extra. With N observations there can be quadratic dependency checks. Charge all phases, including cache validation and fallback, to one deadline. |

Proposed additional configurable limits per projection are 1,000,000 input parent edges,
64 parents per commit, 10,000,000 combined ancestry-edge visits and move dependency checks,
and 512 MiB of working memory. Check before allocation or queue growth, including raw diff
buffers and graph loading. Bound aggregate concurrency by the process memory budget.
Measure and tune before release. The existing 100-commit and 50 MiB ancestry settings
are separate from full DAG traversal. Exhaustion returns a bounded unavailable result,
never fewer parents, guessed nulls, dropped exclusions or partial publication.

Only a verified negative changed-path filter for a sole parent with identical eligibility
and rule may inherit the result. Never skip merge trees, boundaries or move detection.
Unsupported paths, missing layers and corrupt data fall back to object reads. Measure cold,
delta and forced rebuilds, peak RSS, edge visits, queue depth and latency at K=1/10/100/500.

### A6. Write boundary

An imported full upstream DAG already has authoritative parent trees. A future server
merge must validate its parents, resolved policy changes and full result before conditional
publication. Projection supplies no new way to create it. Current branch protections stay.

Only the **new** client range `V..cmd.new` must be a nonempty single-parent chain grounded
at the fresh V. V itself may be a merge. Reject stale or non-fast-forward updates (including
forced rewrites), client merges, multiple commands, deletes, creates, tags and options
under existing priorities. Git cannot distinguish a force flag on an actual fast-forward.
Retain ACL, same-reader, empty-commit, collision, pack and shallow checks, replay on full H,
one exact lease, bounded read-back and the ordinary `pusher_facet_tip == cmd.new` invariant.
A confirmed write changing the pusher's view keeps its fixed warning. Never retry a write
with unknown outcome. Login's scoped rebase default helps avoid `git pull --no-rebase`
merges. Recovery never relies on that default.

Any future exception requires a new decision and **all** of the following proofs before
write. Require exactly two complete, unambiguous full parents with the first anchored at H,
a unique verified common base, one unchanged principal, ACL and period from base through
both sides and result, no hidden deltas, masks, dropped commits, shallow gaps or intervening
rewrites, and no policy edits. Validate both ranges and the resolution under ordinary push
rules. Reconstruct the full merge without altering hidden entries, then project in isolation
and prove the exact ordered parent list, bytes and `cmd.new` before the same leased write.
An `f2m` representative or equal visible trees alone prove none of this.

## B. Rewrite recovery

### B1. Observable transitions and disclosure

| Source event | Expected view |
| --- | --- |
| Ordinary edit or `git rm` with no retained move, hidden-only advance, pure grant within limits | Fast-forward or unchanged. A normal deletion preserves readable ancestors. |
| Revocation or closure, retained move out, advancing retention floor | Recompute affected history. If the old tip stops being reachable, existing clones see a forced update, possibly with no common ancestor. |
| Re-grant after revocation, compound events, source replacement | Compare actual tips. A clone from the lost interval can still need realignment. No inference about the cause is authorized. |
| No current view, failed authentication or unavailable projection | Stop. Absence of an authorized tip is never an instruction to delete local work. |

V is the only generation signal. Keep `ng <ref> fetch first` and the existing fixed
`fast-forward` refusal for a stale command, regardless of cause (`acl/src/push_policy.rs:60–82`).
Document `gfct sync` as the recovery command. Git may also reject locally before sending a
pack. Never branch on translated messages, sideband availability or a reported reason.
Do not expose a policy counter, source SHA, filter hash, actor, path, movement type or epoch.
A hidden-only change that leaves the caller's tip and rights unchanged yields no new signal.

### B2. Eligibility for local replay

A file still visible may have become read-only. Add one read-only operation
`POST <repo>.git/gitfacet/replay-check` to `core/src/types.rs:39` and
`gateway/src/proxy.rs:213–241,880–936`. Use POST to keep names out of URLs. Accept only
same-origin authenticated JSON without redirects. Apply normal identity-before-tenant
ordering, repository admission, rate limits, fresh H, caller resolution and revocation fence.
Use a 64 KiB body limit and at most 256 distinct canonical repository-relative UTF-8 paths
per request. Reject traversal, duplicates, malformed OIDs and unknown fields. No content,
old tip, commit messages, diffs or credentials in the body.

```json
{"version":1,"tip":"0123456789abcdef0123456789abcdef01234567","paths":["docs/notes.md"]}
```

- Compare only to the current authorized V. For a different supplied tip return fixed 409
  without looking up the submitted OID. No access follows normal uniform denials. Invalid
  syntax/size gives 400/413, throttling 429, and unavailable state the ordinary 5xx.
- For a match, return one boolean. An empty set checks only freshness. Version 1
  carries names, so classify each name **only in the caller's materialized facet**.
  Existing ordinary files require current exact file write rights. Reject visible
  directories, file prefixes, policy files, the root `.org` namespace and workflows,
  including case variants.
- Treat an absent name as a possible creation. Stop at the first missing component.
  Require write on the deepest visible ancestor directory (root only for a nonempty
  facet). Use that directory's readers for the creation and exact file readers for
  existing files. Resolve only the visible scope chains and require equal reader sets
  across the commit. Never look up a missing suffix, even for file overrides, reader
  comparisons or collision checks. A hidden file or closed folder and a nonexistent
  sibling under the same visible ancestor produce the same result, which may be true.
- Apply `Cache-Control: no-store, private`. Do not log bodies, paths or OIDs. Use the same
  response shape and work bounds for hidden and absent names. No new timing guarantee.
  Check each commit's paths as one set. Quarantine an oversized set rather than sampling.
  If an older v1 gateway declines a creation with `{"eligible":false}`, quarantine
  without inferring a revocation or a specific permission failure.
- This is a conservative preflight. It neither writes refs nor grants permission to push.
  Repeat it before local installation. A change after that point is handled by the next
  fresh receive-pack. Never suppress the full push checks. An unsupported server or failed
  check cannot be treated as permission.

### B3. State machine for `gfct sync [--non-interactive] [--json] [--purge-local]`

**Guard.** Operate only on a trusted full, non-bare clone with attached HEAD tracking the
configured GitFacet default ref at origin. Pin the normalized repository URL, ref, origin,
profile and stable identity for the operation. Reject changed bindings, unsupported Git
features, shallow/partial or replaced ancestry, in-progress Git operations and concurrent
writers. Use an exclusive common-Git-directory sync lock. Disable prompts, editors, external
hooks, custom merge drivers, automatic maintenance, rerere, automatic ref updates and
autostash for child commands. Bound network, Git subprocess and lock waits. Refuse unsafe
configurations. Detect staged, unstaged, unmerged, untracked and submodule changes and
ignored-file checkout collisions. Stop before fetching on dirt and advise commit or manual
stash including untracked files. Never reset a dirty tree.

**Snapshot.** Let L be the original local head and T the current
`refs/remotes/origin/<branch>`. Before fetch, persist L, T, the selected binding, prior
successful anchor and relevant tracking reflog evidence in an owner-only journal under
the common Git directory. Pin the objects in private operation refs before they can be
pruned. Write atomically with a version, phase and expected old values. Fetch just the
tracked ref once, allowing its tracking ref to move non-fast-forward, without tags, pruning
or submodule recursion. Record N, the new tracking OID. A failed fetch, missing tip or
changed profile leaves the local branch and files alone. On restart consult the journal
before taking another snapshot. A completed quarantine for the same binding and L
remains paused against its recorded N until the user reconciles the series. Do not fetch
a different tip into that recovery attempt.

**Recover old_remote O.** Normally O=T. A prior manual fetch may already have replaced T,
even if the new fetch says up to date. Walk the captured tracking reflog backwards through
actual old/new OID pairs, including prior fast-forwards to the current T. Corroborate with
the saved successful anchor and local branch history. Select the most recent proven remote
line on which the local work was based, before any unincorporated non-fast-forward transition.
For example `O → X` forced, `X → T` fast-forward and `T=N` still requires O when L is based
on O. Partition the reflog into maximal fast-forward runs. Match the last successful
installation or a recorded local fork to one run, then take its last tip before replacement.
For an initial clone use the branch creation/fetch evidence and subsequent parent-linked
local updates. A later verified checkout on the replacement line supersedes old evidence.
In particular, after a rewind both O and T can be ancestors of L. T's ancestry alone
cannot prove the user already adopted it. Never assume
`@{1}`, timestamps, reflog message wording or an arbitrary merge base identifies a remote tip.
Missing objects, discontinuity, multiple plausible bases, a prior uncertain push or expired
evidence that prevents proof mean stop with `base_unknown` and preserve L. A first run
after an unrecorded fetch must not guess that all commits absent from N are local.

**Classify.** Use `git merge-base --is-ancestor O N` with full OIDs. Exit 0 proves
ancestry, 1 disproves it and every other result stops the operation. Use `git merge-base
--all O L` to check a fork, never to infer a missing O from N.
Compute the remote transition separately from local divergence.

| Test in order | Action |
| --- | --- |
| L = N or L ≤ N | Already aligned or safely fast-forward the local branch to N. No local-only commit needs replay. |
| O ≤ N | Normal remote evolution. If N ≤ L and the range is a proven linear local suffix, keep L. Otherwise handle ordinary divergence against the old line. |
| O ≰ N | Rewrite, including rewind, even with a common ancestor of O and N or when N ≤ L. Do **not** keep the obsolete remote suffix as local work. |
| Missing proof, ambiguous local history or query error | Pause before moving the local branch. |

For a proven old line, enumerate `git rev-list --reverse --topo-order O..L`. Usually O ≤ L.
If L was behind O or diverged before O, require a unique proven fork on the old remote
line and verify the range is exactly a single-parent local suffix from that fork. If L ≤ O
the list is empty. Exclude all remote history reachable from O, even if O and N are
unrelated. Require evidence for each local commit and reject local merges, multiple bases,
grafts, missing objects and uncertain already-published work. A known local merge goes to quarantine. If a candidate
is already reachable from N but L is not, pause for review instead of duplicating a
partially published series. Never use `N..L` to identify
local work after a rewrite. A safe empty range aligns directly to N, even across roots.

**Protect and replay.** Before changing L, pin L and O, save the ordered original OIDs and
verify the rescue refs. Inspect each parent diff with rename detection off, both sides of
renames, modes and NUL-safe paths. For each path's first operation, require an ordinary
file in the replay base for edits and deletions. A missing source pauses locally as
`unavailable_path` before sending names. Require an absent destination for additions,
including the added side of a rename. Even an identical add/add is a `replay_conflict`.
Subsequent operations on a path build on the preceding patches. Require affirmative
replay checks for every commit, including creations in new subdirectories. Policy or
workflow changes, unsupported modes and any unsafe part of a mixed commit pause the series.

Run native Git in a private detached temporary worktree at L. Use the equivalent of

```sh
git -c rebase.autoStash=false -c rebase.updateRefs=false rebase --merge \
  --no-fork-point --no-autostash --no-update-refs --no-autosquash \
  --reapply-cherry-picks --keep-empty --empty=keep --onto "$N" "$O"
```

Require Git support for these switches and disable implicit rebase-merges and rename
relocation. With `--empty=keep` an empty result remains detectable by the post-check. Check the resulting chain is grounded
at N with exactly one nonempty result per original in order, same author, author date and
message, and only the expected paths and operations. Verify patch application against N,
reject unexpected auto-resolutions and recheck all resulting paths. Git recreates committers,
committer dates and OIDs and cannot preserve old signatures. Keep originals recoverable.
An empty, skipped, changed-scope or conflicted result pauses, even for an equivalent patch.
Abort only the private rebase. Never run `--skip` or split a mixed commit.

**Quarantine and pause.** On any unsafe candidate or conflict, retain the *entire* original
series, including clean commits before or after it. Use create-only
`refs/gitfacet/quarantine/<id>` pointing to L, with id the lowercase SHA-256 of a versioned,
length-prefixed tuple of local repository binding, tracked ref, O, L and N. Verify an existing
ref matches. Keep the corresponding O anchor. Write a mode-0600 manifest in a 0700 directory
with original OIDs, blocked positions, range, generic reason and recovery commands. Verify
it and ref reachability before releasing temporary pins. A failure to protect work is an
error, never success. The original branch and worktree stay untouched. Print how to inspect
`git log <O>..<ref>` and `git show <oid>` locally, recover on a private branch, then rebuild
only reviewed changes on N. Never publish the rescue ref, use `--mirror`, auto-export patches
or assume conflicts identify revocations. Re-running unchanged returns the same pause and
ref. A deliberate manual reconciliation may align the branch while leaving quarantine intact.

**Install or resume.** Verify the current binding and tip with a fresh authorized
advertisement for a direct alignment, or repeat the replay checks for every candidate.
A stale 409 is a race, not a path denial. A missing route on an older gateway stops
automatic replay as unsupported. Recheck
branch, L, tracking N, index, clean files and checkout collisions. Journal the candidate and
pin it first. Use a guarded two-tree checkout with Git's index lock and expected-old ref
update, never an unconditional hard reset. Serialize local access and document exclusive
use. Git does not transact files and refs together. Journal prepared, files-installed and
published states, then verify HEAD, index and worktree against the candidate. On a crash
finish only a proven transition or return a recovery stop with both histories pinned.
Never overwrite intervening edits. Persist N as the last successful remote anchor, keep
a local recovery record and release temporary refs only after verification. Normal sync
retains pre-install history in a backup ref until explicitly released. Repetition without
changes does no further replay. Sync never pushes or retries a rejection. A rejected
ordinary push requires fresh classification or review, never a push loop.

### B4. Automation and local cleanup

`--json` implies `--non-interactive`. Emit exactly one versioned JSON object on stdout for
every sync result, including expected failures. Capture Git output. No terminal prompts,
raw stderr, credentials, URLs, names of paths, authors, messages or server diagnostics.
All fields below are required. Unknown OIDs, unavailable refs and unknown transition use
null. OIDs and refs are local. `replayed` counts only installed replacements.

```json
{"version":1,"status":"quarantined","exit":4,"transition":"rewrite","old_remote":"1111111111111111111111111111111111111111","new_remote":"2222222222222222222222222222222222222222","replayed":0,"quarantine_ref":"refs/gitfacet/quarantine/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","action":"review_local","purge":"not_requested"}
```

| Exit | Status | Action |
| --- | --- | --- |
| 0 | `unchanged`, `ahead`, `fast_forwarded`, `realigned` or `rebased` | `none` |
| 1 | `error` (local I/O or internal failure) | `inspect_local` |
| 2 | `unsupported` (usage, Git version or checkout) | `check_setup` |
| 3 | `dirty` (also operation in progress) | `save_work` |
| 4 | `quarantined` (conflict or unsafe range) | `review_local` |
| 5 | `base_unknown` (insufficient lineage) | `verify_base` |
| 6 | `access_unavailable` (authentication, binding, no view) | `check_access` |
| 7 | `retry_later` (network, race, busy, rate limit, unavailable server) | `retry_later` |
| 8 | `recovery_required` (interrupted or inconsistent installation) | `inspect_local` |
| 9 | `purge_incomplete` (alignment succeeded, cleanup refused or failed) | `inspect_retention` |

`transition` is `unchanged`, `fast_forward`, `rewrite` or null for O versus N, independent
of the local status. `purge` is `not_requested`, `skipped`, `completed` or `failed`. The first
blocking phase wins. A transport failure never becomes an authorization decision. Only 7
permits a bounded later invocation after backoff. No command schedules one. A successful
alignment makes no assertion about future push acceptance.

`--purge-local` is explicit consent to **repository-wide** removal of reflog recovery points
and unreachable objects, including unrelated ones. Explain this before use in help and
human output. Run only after verified alignment with exclusive use, no concurrent writers,
other worktrees, recovery operations, linked/shared object stores or quarantines. Refuse
when exclusivity or retention safety cannot be established. Release only this tool's verified
completed backup pins covered by that option, never user refs, pending work or quarantine.
Then run `git reflog expire --expire=now --expire-unreachable=now --all` followed on success
by `git gc --prune=now`. On refusal or failure keep alignment and report exit 9. On an earlier
pause skip purge and preserve that exit. Success means commands completed. Other refs, stashes,
packs, other clones, snapshots and backups may retain bytes. No secure deletion or server-side
erasure is promised.

## C. Foundation 2 compatibility

For a fixed main snapshot, compute `F(H, view, c)` identically for each shared c, regardless
of which tip requests it. Future open branches consume the same main timeline and retained
masks, never branch-local ACLs or branch-relative cutoff ranks. A branch-only proposal
cannot change a shared projection. New main restrictions fence every affected tip before
serving any old branch. A future branch publisher must verify the same main snapshot for
the whole set and apply any extra checks on branch-only content without rewriting shared
vertices independently.

For a common source ancestor b with non-null F[b], each descendant tip retains F[b] in
its ancestry by A4, even if a redundant edge disappears. Thus `git merge-base --all` has
at least one result, possibly a newer common descendant or several best bases. If all common
vertices map to null, equality of projections cannot produce a merge base. Withhold the
orphaned branch pending re-anchoring. Never bring back a removed prefix. Key local evidence
by tracked ref so a later multi-branch sync can align each branch against the same snapshot.
Test this now with two internal targets only. No extra ref is fetched, advertised or accepted.

## Risks, rollout and verification

- Fence deployment and rollback across versions. Rebuild and compare golden bytes before
  switching traffic. Keep stale or unverifiable views unavailable. Older clients keep the
  standard Git statuses. An older gateway lacking replay-check cannot approve automatic replay.
- Compare arbitrary generated DAGs against a slow independent oracle using raw ancestry for
  every boundary and exhaustive tree filtering. Vary parent order, octopus width, duplicate
  projections, skewed dates, checkpoints, cache eviction, graph availability and process
  restarts. Exercise real ACL histories through `AclStore` and gateway alongside
  `facet-engine/tests/{projection_tests,three_way_property,policy_store_tests}.rs`.
  Compare object bytes, parent lists, map roots and all reachable paths. Check forbidden
  marker blobs that never have an authorized occurrence and hidden-only messages in fresh
  clones. Keep the existing linear oracle where its semantics apply.
- Use real Git clones for prior-fetch reflogs, rewinds, missing evidence, conflicts, repeated
  invocations, access changes, failed fetches and crash injection at every journal transition.
  Assert original OIDs remain recoverable, protected files are unchanged on pause and no
  network write occurs. Verify identical negative replies and sanitized logs for two callers.
- Release only after the [tasks](tasks.md) and existing engine gates pass. Update P-04
  separately for authoritative reads and client writes. Publish the scoped P-32 guarantee
  with its pause conditions. Keep P-14, P-24, P-33 and the P-03 limitations explicit.
