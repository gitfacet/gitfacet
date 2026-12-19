# Spec Delta

## ADDED Requirements

### Requirement: proposals are linear and capped by current main

A proposal MUST be a linear commit chain anchored to `main`. Its effective permissions MUST always
be capped by the current `main` `.permissions` and `.org/identities.yaml`, including after the
proposal is created. Initial phases MUST reject edits to `.org/`, `.permissions` and workflow policy
unless an explicitly admin-gated metadata phase runs `gfct validate`, `check_push` and a current-main
compare-and-swap.

#### Scenario: main revocation applies to an open proposal

- **GIVEN** a proposal was created while Alice could write `build/`
- **WHEN** `main` revokes Alice's `build/` grant
- **THEN** Alice loses proposal, CI, review and artifact access immediately
- **AND** the proposal does not retain a branch-local permission copy

### Requirement: hidden proposal metadata is filtered server-side

Proposal existence, IDs, labels, diffs, comments, approvals, CI checks, logs and artifacts MUST be
resolved against the caller's current scope rights before loading or returning content. A hidden
record MUST have the same response as a missing record. Comments and logs MUST not quote paths the
caller cannot read.

#### Scenario: a reader cannot enumerate another scope

- **GIVEN** a user can read `build/` and cannot read `crm/`
- **WHEN** the user requests a `crm/` proposal ID, list page or check artifact
- **THEN** the server returns the missing-record response
- **AND** no branch name, path, author, comment, check or timing detail identifies the record

### Requirement: different readers invalidate a single review

A proposal commit whose changed paths do not have one common reader set MUST be rejected or split by
scope. A review approval MUST be invalidated by a new commit, base change, workflow policy change
or permission revocation.

#### Scenario: cross-scope proposal is split

- **GIVEN** a proposal changes `build/` and `crm/` with different readers
- **WHEN** the author submits it
- **THEN** GitFacet requires separate proposals or reviewers with both scopes
- **AND** a prior approval cannot authorize the newly changed chain

### Requirement: touched scopes receive ephemeral CI refs

Updating a proposal MUST synchronize an ephemeral `pr/<id>` ref only to technical repositories for
scopes touched by the proposal. GitFacet MUST store the `facet_sha` to `canonical_proposal_sha`
mapping and accept check results only when the mapping, proposal base and workflow generation match.

#### Scenario: unrelated scope stays untouched

- **GIVEN** a proposal changes only `build/`
- **WHEN** the proposal is updated
- **THEN** only the `build/` technical repository receives `pr/<id>`
- **AND** no `crm/` branch, check or webhook is created

### Requirement: secret-bearing PR jobs fail closed

A proposal that is untrusted, crosses scopes, edits workflow policy or requests production MUST NOT
receive production secrets. Secret-bearing jobs MUST be skipped or held for an explicit admin
approval, and production deployments MUST run only from an approved linear `main` commit.

#### Scenario: workflow edit cannot exfiltrate production

- **GIVEN** a proposal changes `.github/workflows/` and references a production secret
- **WHEN** GitFacet starts PR checks
- **THEN** the secret-bearing job is held or fails closed
- **AND** no production secret is present in the GitHub job environment

### Requirement: merges are linear

Merging a proposal MUST replay, squash or rebase it onto the latest `main` under the repository
push lock, run `check_push`, validate permissions and write only one-parent commits. Two-parent
merge commits, force updates and stale-base merges MUST be refused.

#### Scenario: approved proposal merges linearly

- **GIVEN** all required reviews and checks are valid
- **WHEN** an admin merges the proposal
- **THEN** GitFacet writes a one-parent `main` commit and refreshes affected facets
- **AND** a two-parent merge object is never published
