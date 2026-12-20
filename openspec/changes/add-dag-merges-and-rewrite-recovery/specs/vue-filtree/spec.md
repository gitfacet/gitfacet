# Spec Delta

## REMOVED Requirements

### Requirement: Linear history required for the cut

**Reason**: An ordered main timeline and all-parent reachability prove the cut across merges.
**Migration**: Apply "Main boundaries on the content DAG" and rebuild unverified materializations.

## ADDED Requirements

### Requirement: Main boundaries on the content DAG

Each commit SHALL use its latest ancestral main boundary, including itself. Order continuous
read starts and retained move cuts on the default first-parent chain. A path MUST satisfy
the visibility rule through H on every parent line. Only descendants of the first valid
retained main state, including that state, MAY contribute history. Verify the floor against
raw parents.

#### Scenario: fork before a grant and merge afterwards (06)
- **GIVEN** S forks before G grants x and edits x twice without acquiring G as an ancestor
- **WHEN** main merges S at M after G
- **THEN** the caller sees the authorized snapshots at G and M and no x on S
- **AND** fresh clone and fetch succeed without exposing either side-only version or its hidden-only message

#### Scenario: nested merges cross successive grants
- **GIVEN** G1 grants x and G2 later grants y, and a side merges G1 but never G2
- **WHEN** an outer merge after G2 integrates that side
- **THEN** the side shows x only from its join with G1 and never y, regardless of dates
- **AND** the outer result can show both paths

#### Scenario: side policy proposal
- **GIVEN** a side edits a group, an identity and a nested `.permissions`
- **WHEN** M accepts only the group edit relative to its first parent
- **THEN** only the resolved group change can take effect at M and no edit changes earlier side rights
- **AND** side policy files themselves obey the caller's main-defined visibility

#### Scenario: adoption with older and unrelated roots
- **GIVEN** existing commits before adoption A and an independent root without A in its ancestry
- **WHEN** a later merge joins both histories to main
- **THEN** only authorized snapshots descending from A are visible, even for an administrator
- **AND** no pre-adoption parent or message becomes reachable through the join

### Requirement: Retained moves on merged lines

Projection MUST pair exact deletes and adds by full blob ID per parent edge and assign the
cut to the first main commit integrating that edge. For eligible endpoints, retain a move
when its source was readable before the cut and its destination is hidden at observation.
Close chained masks to a fixed point. Exclude the old path on every vertex missing the cut.
No pre-adoption edge may contribute.

#### Scenario: exact move across a merge
- **GIVEN** an exact rename from a readable path to a closed path on a side or in the merge resolution
- **WHEN** M first integrates the move on main
- **THEN** its retained cut hides the old path on every line that does not descend from M
- **AND** a permitted recreation after M remains visible

#### Scenario: chain entirely inside an integrated side
- **GIVEN** a side moves a to b and then b to a closed destination before M
- **WHEN** the projection evaluates the exact moves first integrated at M
- **THEN** both earlier names are masked even if b is absent from M
- **AND** a pure deletion with no exact move retains its readable history

## MODIFIED Requirements

### Requirement: Mixed commit visible in full

A commit with a visible change SHALL retain its original message, author and date and show
only its visible content. This includes an emitted upstream merge crossing any number of
bounds. A join of independent projected lineages counts as visible history. A hidden-only
change collapsed into an existing parent MUST NOT expose its message. The product MUST NOT
promise redaction of free text in a mixed commit, including one made mixed by later restrictions.

#### Scenario: mixed commit made outside the gateway, residual case (03)
- **GIVEN** a source commit edits a visible and a hidden file
- **WHEN** the caller inspects its projected diff
- **THEN** the original message and author remain alongside only the visible edit

#### Scenario: accepted commit that became mixed after a move (21)
- **GIVEN** two files had the same readers at push time and one later moved out of the view
- **WHEN** the original commit is projected again
- **THEN** the remaining visible change keeps the original message

#### Scenario: upstream emergency merge is mixed
- **GIVEN** a merge after a grant resolves a visible and a hidden change
- **WHEN** the merge emits a projected join
- **THEN** the caller receives its metadata and filtered tree with no hidden parent content

### Requirement: Fast-forward on grant

A pure grant or sequence of grants SHALL preserve all existing projected commit OIDs and
advance a clean up-to-date clone by fast-forward or leave it unchanged. A simultaneous
revocation, retained move, source rewrite or advancing retention floor is not a pure grant.

#### Scenario: clone prior to the grant (06)
- **GIVEN** a caller cloned immediately before G
- **WHEN** G grants access, including through a merge, and the caller runs `git pull --ff-only`
- **THEN** the old tip remains reachable and the new tip equals a fresh clone

### Requirement: Revocation

A read revocation, including self-revocation and closure of a shared folder, MUST exclude
the path across the entire DAG, including retained exact-move history, before the next
read or write. Unaffected prefixes SHALL keep their identifiers. A replaced non-ancestor
tip SHALL yield a forced tracking update if a view remains. With no view, access MUST be
denied. Already delivered objects remain local. Disjoint deletions and later additions
do not establish rename continuity.

#### Scenario: carole leaves HR management (08)
- **GIVEN** carole received a file through both parents and still has other access
- **WHEN** a revocation on main removes that history
- **THEN** neither lineage exposes the path in a fresh clone and the old tip cannot authorize a push

#### Scenario: folder open to everyone restricted
- **GIVEN** all members read a folder from the root and retain other files
- **WHEN** the folder closes to those members
- **THEN** each affected clone receives a forced update and may need a transfer as large as a fresh clone

#### Scenario: closing an @all folder requires a new fetch
- **GIVEN** a clone contains history from a formerly shared folder
- **WHEN** main closes it and replaces the old tip
- **THEN** the caller must fetch and realign or re-clone before using the replacement

#### Scenario: volume received when the restricted folder existed from the start (22)
- **GIVEN** the restricted content was present in the first of 250 commits
- **WHEN** the rewrite leaves no common commit
- **THEN** the transfer can approach the size of the newly authorized clone

### Requirement: Realignment of a copy after a rewrite

The product SHALL document `gfct sync` as the supported automatic recovery path for
revocations, restrictions, retained moves and history trimming. It MUST describe preservation
of local work, recovery after a manual fetch, quarantine, manual inspection and optional
cleanup. It MUST NOT advise a blind hard reset, ordinary pull or replay of every missing
remote commit as a general recovery procedure.

#### Scenario: copy without a local commit (22)
- **GIVEN** a clean branch at its old tracked tip
- **WHEN** the tip is replaced and the caller runs `gfct sync`
- **THEN** the branch aligns to the new authorized tip without replaying remote history

#### Scenario: local commit on a file that stayed visible (22)
- **GIVEN** one unpublished edit to a file still visible and writable
- **WHEN** sync verifies the old tip and the edit applies cleanly
- **THEN** the edit is replayed once on the new view and can be pushed normally

#### Scenario: local commit that touches the folder that became hidden (22)
- **GIVEN** a local commit edits a remaining file and a file no longer visible
- **WHEN** recovery runs after a manual fetch
- **THEN** the complete original commit remains recoverable and the user receives local review instructions

#### Scenario: disk cleanup after a rewrite (22)
- **GIVEN** a verified clean alignment and an exclusive clone without quarantines
- **WHEN** the caller explicitly requests `--purge-local`
- **THEN** reflog expiry and garbage collection can reclaim unreachable objects

### Requirement: New grant after a revocation

A later grant MUST start a fresh continuous interval on every parent line. It MUST NOT
restore prior intervals. A clone containing the removed interval SHALL use rewrite recovery
when its tip is no longer an ancestor of the new tip.

#### Scenario: clone of an earlier period after a new grant (13)
- **GIVEN** G1 grants a path, R revokes it and G2 grants it again before the next fetch
- **WHEN** a side descended from G1 but missing G2 merges after G2
- **THEN** the path starts at G2 and no earlier interval appears through that side
- **AND** a clone containing the first interval can recover with `gfct sync`

#### Scenario: moving out of and back into a closed folder does not restore history
- **GIVEN** a file moves to a closed folder and then back to a visible path
- **WHEN** the caller fetches
- **THEN** the return snapshot is visible and the earlier hidden history stays absent

### Requirement: Limit of revocation on the client workstation

The product MUST NOT claim to erase, force deletion of or verify removal of previously
received content on a client. Documentation SHALL explain the explicit cleanup option,
its repository-wide cost and why recovery refs, other copies and backups may retain bytes.

#### Scenario: content still present after revocation (08)
- **GIVEN** a clone has fetched the replacement history
- **WHEN** a local quarantine still references the old history
- **THEN** the old objects remain locally reachable and automatic cleanup does not remove them

### Requirement: View impossible to compute or to serve

An unprovable boundary, incomplete graph, native period or projection failure or exhausted
budget MUST produce a generic HTTP 503 with no wider or stale view. A deterministic failure
also makes `/ready` return 503. Transient rules unavailability or upstream credential denial
remain request-level 503 or 502 outcomes. A valid merge alone MUST NOT fail readiness.

#### Scenario: native period budget exceeded
- **GIVEN** the caller's rules exceed the configured size or period budget
- **WHEN** the caller clones
- **THEN** no object is served, unrelated healthy views remain usable and logs give limits without paths

#### Scenario: no fallback to a wider view
- **GIVEN** a required side parent cannot be read within budget
- **WHEN** the gateway computes the view
- **THEN** it refuses without substituting a first-parent-only or unrestricted view

#### Scenario: no fixed cap on periods or folders
- **GIVEN** 51 successive grants fit the configured budgets
- **WHEN** their recipient fetches a merged history
- **THEN** all applicable cuts are honored and the read succeeds
