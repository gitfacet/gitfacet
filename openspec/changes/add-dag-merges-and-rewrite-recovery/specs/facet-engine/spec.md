# Spec Delta

## MODIFIED Requirements

### Requirement: DAG and merge projection

The engine SHALL visit the complete authoritative DAG parents first and propagate eligibility
from the verified adoption or retention floor, and the maximum of zero, the commit's own
main start index and all parent indices. It MUST filter the resolved tree under that rule
and apply canonical simplification to all parent lists, including nested and octopus joins.
Missing fork mappings require bounded recovery or rebuild.

#### Scenario: merge with hidden second parent
- **GIVEN** a side contributes only hidden changes and its mapped tip is null or redundant
- **WHEN** the merged tree matches the sole surviving parent's tree
- **THEN** the merge inherits that OID and neither the side-only objects nor the merge message appear

#### Scenario: equal trees with distinct lineages
- **GIVEN** two incomparable projected parents and a resolved tree identical to both
- **WHEN** the engine projects the merge
- **THEN** it emits a two-parent commit in source order

#### Scenario: octopus simplification
- **GIVEN** ordered mapped parents [A, null, B, A, C, D] where only A is a strict ancestor of C
- **WHEN** the engine projects the join
- **THEN** the parent list is [B, C, D] and the tree is the filtered resolution

#### Scenario: final deletion and no-op
- **GIVEN** an active view with one visible file
- **WHEN** one commit deletes it and a second commit makes no visible change
- **THEN** the first emits a child with the empty tree and the second inherits that child

### Requirement: Semantic checkpoint reuse

Reuse SHALL require verified atomic metadata, a valid hashed periods blob, an upstream
ancestor of the target and identical effective policy, masks and floor over the reused
closure. Each incoming parent needs proven eligibility, target label and mapping.
Missing evidence requires bounded recovery or rebuild. Revokes, retained moves, shifted
floors, rewrites, unresolved forks and untrusted state MUST force a fenced rebuild of
affected history from a proven safe point or root.

#### Scenario: grant after checkpoint
- **GIVEN** the new rules are a proven extension through L with a grant strictly after L
- **WHEN** every frontier parent is verified
- **THEN** the checkpoint is reused without exposing any earlier version

#### Scenario: side fork predates a checkpoint grant
- **GIVEN** a mapped main tip uses period two and a newly merged fork descends from period zero
- **WHEN** the fork's parent index is unavailable after restart
- **THEN** the engine recovers or rebuilds and never substitutes period two for that parent

#### Scenario: hidden-only Bloom shortcut
- **GIVEN** a validated negative changed-path filter and a sole parent of identical eligibility and rule
- **WHEN** projection inherits the parent's result
- **THEN** mappings and OIDs match object traversal
- **AND** merges, transitions and uncertain filters use exact tree filtering

### Requirement: Fan-out mappings

`m2f` and `f2m` SHALL remain content-addressed Git trees with two hexadecimal fan-out
characters and 20-byte raw OID leaf blobs, staged with the branch update. `m2f` SHALL
record each non-null effective projected tip including inherited tips. `f2m` SHALL choose
the smallest raw source OID among actual emitters of that facet OID, including existing
verified entries. It MUST NOT be treated as proof of unique source ancestry. Missing
entries MUST trigger bounded recovery or rebuild.

#### Scenario: mapping lookup
- **GIVEN** an expected fork mapping is absent
- **WHEN** bounded reconstruction cannot prove a result
- **THEN** the engine refuses publication and never guesses a parent

#### Scenario: identical emissions in different batches
- **GIVEN** two independent source commits produce byte-identical facet commits
- **WHEN** cold and incremental projections encounter them in opposite orders
- **THEN** both mapping roots agree and the inverse points to the smaller emitter OID

## ADDED Requirements

### Requirement: Canonical projected parents and bytes

The engine MUST resolve parents in header order, omit proven nulls, keep the first occurrence
of each projected OID, then simultaneously drop strict facet ancestors of other survivors
without reordering. Preserve author, committer, timestamps, offsets, encoding and message
bytes. Drop every extra header including signatures and merge tags. Never add engine data.

#### Scenario: projected parent zero disappears
- **GIVEN** parent zero projects to a strict ancestor of another projected parent
- **WHEN** the merge emits a join
- **THEN** the first remaining parent in source order becomes the first facet parent

### Requirement: Deterministic collapse

Ineligible commits and empty roots SHALL map to null. A nonempty root emits a root. With
history and a visible rule, an empty result uses the Git empty tree. With one survivor
inherit its OID exactly when the filtered tree equals its tree, otherwise emit a child.
With multiple survivors the engine MUST emit the join even for identical trees.

#### Scenario: redundant join with a resolution
- **GIVEN** simplification leaves one parent and the resolution changes its visible tree
- **WHEN** the merge is projected
- **THEN** it emits a single-parent child

### Requirement: Bounded proof of the complete policy graph

The engine MUST validate all starts against raw main positions, count the initial period
against the period ceiling, and account for vertices, parent edges, fan-in, ancestry,
move work, memory and elapsed time including fallback. A detected rights-log overflow
MAY advance the visibility floor. No other exhausted budget SHALL truncate an edge,
rule or exclusion. A failure MUST leave no partly published view.

#### Scenario: oldest state advances
- **GIVEN** 5,001 policy changes with the default 5,000-state limit
- **WHEN** the newer window is compiled and fits the independent projection budgets
- **THEN** every line missing the new floor becomes ineligible and the old checkpoint is invalidated

#### Scenario: octopus over budget
- **GIVEN** a 65-parent merge with the proposed default fan-in limit of 64
- **WHEN** projection starts
- **THEN** it fails closed without publishing a truncated parent list

### Requirement: Shared projection across target tips

For a fixed repository, caller and main policy snapshot, the engine MUST produce the
same result for each shared source vertex irrespective of the requesting target. A
revocation SHALL invalidate all affected targets. Future branch publication MUST require
a common projected ancestor and one coherent main snapshot. Foundation 1 MUST expose only
the configured default branch.

#### Scenario: shared fork rewritten on both targets
- **GIVEN** two internal target tips with a common fork retaining visible content after revocation
- **WHEN** both are projected against the rewritten main periods
- **THEN** the rewritten fork OID is identical and reachable from both tips
- **AND** their merge-base set is nonempty and no additional branch is advertised

#### Scenario: entire common prefix disappears
- **WHEN** every common source ancestor projects to null and no shared projected ancestor remains
- **THEN** the ungrounded target is withheld without fabricating a parent or restoring an old ref

### Requirement: Differential DAG verification

The release suite SHALL generate reproducible arbitrary bounded DAGs and real policy
histories. It MUST compare every incremental checkpoint schedule under test with a fresh
rebuild and a separate per-boundary reachability oracle. It MUST verify reachable objects,
canonical bytes, parent order, tip, map roots and the absence of excluded versions.

#### Scenario: restart between nested merges
- **GIVEN** a seed with grants, a retained move, revocation, re-grant and skewed dates
- **WHEN** projection resumes across cache eviction with Bloom data present, absent or damaged
- **THEN** all successful schedules match the cold result byte for byte and unauthorized marker blobs remain unreachable
