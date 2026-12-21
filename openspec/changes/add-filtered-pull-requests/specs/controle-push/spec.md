# Spec Delta

## ADDED Requirements

### Requirement: Optional review
The gateway MUST continue accepting ordinary valid direct pushes, including to the default branch. Approvals, requests for changes and check outcomes SHALL be advisory. Existing upstream protections and every push authorization rule SHALL still apply.

#### Scenario: No approvals
- **WHEN** a caller with sufficient rights submits a direct push or requests an otherwise valid merge without approvals and with a failed check
- **THEN** GitFacet adds no review or check requirement

### Requirement: Checked server merge strategies
Only the server SHALL construct a PR merge from verified complete source and target histories. It SHALL offer squash, rebase with fast-forward and a two-parent merge commit. Each generated change MUST satisfy the normal push checks, including the same-readers rule and its existing move exception. The server MUST preserve unrelated content and refuse unsafe strategies without fallback. Client-supplied merge commits remain forbidden.

#### Scenario: Clean merge from an authorized facet
- **WHEN** a fully authorized writer merges a clean single-audience PR with any supported strategy
- **THEN** squash yields one child, rebase yields a linear sequence on the target, or merge yields a commit with the target and source as ordered parents
- **AND** unrelated hidden target content survives and PR numbers, titles, discussions and branch names are never injected into Git messages

#### Scenario: Mixed readers across commits
- **WHEN** two individually valid commits have different readers and a combined commit would fail the same-readers check
- **THEN** squash and the combined merge commit are refused without writing
- **AND** rebase with fast-forward can publish the two commits together if every other check succeeds

#### Scenario: Conflict
- **WHEN** the server cannot uniquely resolve the base or merge the complete trees cleanly
- **THEN** neither branch changes and the response discloses no hidden paths or object identifiers

### Requirement: Fresh authorization of the full change
Under the repository write lock the gateway MUST recheck caller identity, current default policy, complete PR access, both branch tips, reviewed revision and every introduced change. The merging caller MUST have write on every affected path, including parents for creation, admin on each affected .permissions and repository admin on .org changes. Non-default policy edits remain forbidden. A failed check MUST prevent the entire write.

#### Scenario: Unauthorized intermediate edit
- **WHEN** a source commit touches an unauthorized path and another commit reverts it
- **THEN** even a squash with an authorized net diff cannot publish the change

#### Scenario: Rights change while waiting
- **WHEN** a writer loses write on a destination or admin on an affected permission file while the merge waits for the lock
- **THEN** the gateway rejects the entire operation before writing

#### Scenario: Stale reviewed version
- **WHEN** a source or target advances before the locked comparison
- **THEN** the reviewed version is not silently replaced or published

### Requirement: Atomic and recoverable publication
The gateway MUST publish at most one target update conditional on the exact checked old target and confirm it with bounded uncached upstream read-back under existing push outcome rules. It MUST leave the source untouched. Only positive proof SHALL mark a PR merged. Unknown outcomes MUST remain distinguishable from failure and block duplicate publication pending reconciliation.

#### Scenario: Concurrent change after validation
- **WHEN** the upstream target changes before the conditional update
- **THEN** the newer target is never overwritten and the PR cannot be reported merged without positive proof

#### Scenario: Lost response
- **WHEN** an upstream write might have succeeded and no conclusive response reaches the coordinator
- **THEN** repeating the merge cannot publish again and the result remains uncertain until verified

#### Scenario: Crash after confirmed publication
- **WHEN** the service restarts after Git accepted the commit but before the PR was marked merged
- **THEN** a verified target containing the intended commit finalizes the original attempt without another push
