# Spec Delta

## Purpose

Record revision-specific checks for native pull requests and protect all results using the scope of the opener's execution.

## ADDED Requirements

### Requirement: Execution as the opener
The check API MUST bind each run to the immutable PR opener, repository and exact revision. Future execution MUST use only the opener's currently authorized facet. A retry or new push MUST NOT substitute the pusher, reviewer, merger, service identity or a stored credential for the opener. Authorization MUST be revalidated at dispatch. Missing opener access MUST prevent execution.

#### Scenario: Another person pushes
- **WHEN** an administrator pushes a new commit to a contributor's PR and requests a run
- **THEN** only the contributor's current rights can authorize the run and its inputs

#### Scenario: Opener removed
- **WHEN** the opener loses access to one affected folder before a queued run starts
- **THEN** the run cannot start under any identity

### Requirement: Trusted check updates
Only an authorized producer SHALL create or update a check. It MUST provide a verified input scope, run key, revision, name and state. Updates SHALL be idempotent and allow queued, running and completed states with a terminal conclusion. No result from another repository or revision SHALL be substituted for a current result.

#### Scenario: Redelivery after a new revision
- **WHEN** a completion for an older revision arrives twice
- **THEN** the old revision has one completed run and the new revision has no success from it

#### Scenario: Forged result
- **WHEN** an ordinary PR reviewer submits a successful check or a producer supplies a different opener
- **THEN** the request cannot create or change a result

### Requirement: Complete input visibility
A viewer MUST be authorized for the whole PR and every file and version made available to the run. Apply the same rule to the run's existence, counts, name, status, conclusion, links, logs and artifacts. Unknown or incomplete input scope MUST hide the entire run. No unauthenticated result URL SHALL bypass this rule.

#### Scenario: Wider checkout
- **GIVEN** a PR affects docs and Web and the opener's checkout also includes finance
- **WHEN** a reviewer can read docs and Web only
- **THEN** the reviewer sees the PR but no trace of the run and direct access behaves as missing
- **AND** a reader authorized for all three scopes may see the result

#### Scenario: Partial reader of a mixed request
- **WHEN** a docs-only check belongs to a docs and Web PR
- **THEN** a docs-only reader cannot see the check even if every input to that check is readable

#### Scenario: Revoked access
- **WHEN** an authorized reader loses access to a run input after completion
- **THEN** subsequent reads, including earlier log links, reveal nothing about the run
