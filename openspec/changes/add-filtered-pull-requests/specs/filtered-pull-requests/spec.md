# Spec Delta

## Purpose

Let GitFacet users review changes across folders while keeping the entire conversation private to people who can see all affected content.

## ADDED Requirements

### Requirement: Native repository requests
An authenticated member SHALL be able to open a PR between distinct visible branches of the same enabled repository with a nonempty change they can read in full. Each PR MUST have an immutable opener, a title, an optional description and a unique sequential positive number local to that repository. No upstream user account SHALL be required.

#### Scenario: Concurrent opens
- **WHEN** two different requests open concurrently in the same repository
- **THEN** each receives a distinct successive number and retains its own opener
- **AND** an unrelated repository can independently allocate the same numbers

#### Scenario: Partial facet contributor
- **WHEN** a member with access only to docs opens a docs-only PR in a managed or linked repository
- **THEN** the request opens using the member's GitFacet identity alone

#### Scenario: Unsafe source
- **WHEN** the proposed range contains an unreadable change alongside a readable change
- **THEN** creation fails opaquely without allocating a number or disclosing the path

### Requirement: Whole-request visibility
The server MUST verify the caller's current default-branch policy, branch visibility for live comparisons and historical access to every affected path and version before returning any PR data or allowing any action. Scope MUST include all changes introduced by the source, both sides of moves, deletions, reverted changes and every previously discussed revision. Incomplete proof MUST deny access. Neither authorship nor an administrative preview SHALL bypass the check.

#### Scenario: Mixed readers
- **GIVEN** separate commits affect frontend and backend
- **WHEN** a frontend-only reader can see both branch names
- **THEN** even the title, existence, frontend diff, comments, reviews and checks are withheld
- **AND** a reader of both folders can review the whole request without access to unrelated folders

#### Scenario: Old discussion remains sensitive
- **WHEN** a force push removes the backend change after a review mentions it
- **THEN** the frontend-only reader still cannot see any part of the PR

#### Scenario: Revoked and re-granted rights
- **WHEN** a previously authorized participant loses access on main and later regains access without the earlier history
- **THEN** the next operation after revocation and any operation without proof of historical access disclose nothing, including for closed and merged requests

#### Scenario: New sensitive revision
- **WHEN** a push adds a restricted file or moves a readable file to a hidden folder
- **THEN** earlier viewers without complete access lose the PR before the next response, including cached links and inline threads

### Requirement: Opaque reads and writes
All interfaces MUST treat inaccessible PRs and nested resources like missing ones, using the same response and timing class, HTTP 404 where applicable. Authorization MUST precede content fetch, search, ranking, counts, pagination, conflict details and state validation. Results SHALL reveal no private source IDs or hidden metadata. Public numbers MAY have gaps.

#### Scenario: Guessing a request
- **WHEN** a caller reads, comments on, closes or attempts to merge a hidden number and an absent number
- **THEN** responses are indistinguishable and neither action reads protected blobs or changes state

#### Scenario: Search and pagination
- **WHEN** only requests 1 and 3 are visible and request 2 uniquely matches a search term
- **THEN** unfiltered results contain 1 and 3 with a visible total of two and the search returns zero
- **AND** cursors, counts, excerpts and response metadata contain no information about request 2

#### Scenario: Capped count
- **WHEN** more than 100 visible requests match a list that includes closed or merged requests
- **THEN** the total is 100, the page is complete and the cursor leads to every older visible match
- **AND** only visible matches decide when the server stops examining older requests

#### Scenario: Exact count of active requests
- **WHEN** more than 100 visible open requests match a list limited to the open state
- **THEN** the total is their exact number, and the same holds for the pending state

### Requirement: Revision-bound collaboration
Full readers SHALL be able to view the diff, comment generally or on a valid diff line, and submit an approval, comment or request for changes. Bind feedback to the exact reviewed revision and inline feedback to path, side and line. The opener or a person with write authority over all changes SHALL be able to close an open PR. Closed and merged requests SHALL retain authorized read access without accepting further mutations.

#### Scenario: Revision changes during review
- **WHEN** a reviewer submits feedback against a superseded revision or a line outside the diff
- **THEN** no feedback is attached to a different revision or line
- **AND** existing feedback remains associated with the previous version and is marked outdated

#### Scenario: Close and retain
- **WHEN** the opener closes the PR and later deletes the source branch
- **THEN** authorized readers can still consult the frozen discussion and diff subject to current policy and history

### Requirement: Unlimited history
The number of closed and merged requests SHALL NOT be limited, and they SHALL NOT count toward the limit on open and pending requests. Only deleting the repository SHALL remove them.

#### Scenario: Long history
- **GIVEN** a repository with more than 500 closed or merged requests
- **WHEN** members open, close and merge further requests
- **THEN** every operation succeeds and the oldest request keeps its discussion, diff, attempts and checks
- **AND** reading one request examines that request alone, whatever the length of the history

### Requirement: Consistent Web API and connector
Web, API and MCP SHALL support creation, list and search, detail, diff, comments, reviews, checks, close and merge through the same authorization rules. Existing MCP grants MUST remain read-only. Mutating tools MUST require explicit write consent for the workspace resource, advertise their effects and execute only with the caller's rights.

#### Scenario: Read-only connector
- **WHEN** an existing read-only client lists tools or attempts to call a write tool by name
- **THEN** it can discover authorized read tools only and cannot mutate PRs or Git

#### Scenario: Explicit write consent
- **WHEN** a write-enabled client and the Web UI request the same merge with a caller who lacks write access on one affected folder
- **THEN** both refuse without publishing any changes

#### Scenario: Workspace isolation
- **WHEN** a caller combines a workspace, repository number and comment identifier from different repositories
- **THEN** no foreign content or existence signal is returned and no record is changed
