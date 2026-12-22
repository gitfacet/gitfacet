# Spec Delta

## MODIFIED Requirements

### Requirement: Linear history

Each new client commit MUST have one parent in a chain anchored at the fresh authorized
tip V. A new merge reaching parent validation MUST be refused with code `merge` and
explanation `redo your work with git pull --rebase`, even within one period. Existing
upstream merges, including V, SHALL remain valid bases.

#### Scenario: git pull without rebase then push
- **GIVEN** a client ran `git pull --no-rebase` and created a two-parent merge above V
- **WHEN** the current-base push reaches parent validation
- **THEN** the gateway rejects it with `merge` and writes nothing

#### Scenario: ordinary child of a projected merge
- **GIVEN** V is an authorized merge and a hidden-only source edit advances H without changing V
- **WHEN** an authorized ordinary single-parent child of V passes all checks
- **THEN** replay preserves hidden content at H and the pusher's projected tip equals `cmd.new`

### Requirement: Empty commits and atomic administrative offboarding

A commit that changes no paths MUST be refused with `Code::EmptyCommit` (`empty-commit`)
before any upstream write. A repository admin MAY submit one atomic offboarding commit
whose changed paths are exclusively under `.org/**` and `**/.permissions`. The ACL update
remains all-or-nothing and all format, history and authorization checks still apply.
Refusals MUST sanitize unreadable folder names and paths.

#### Scenario: empty client child of a merge
- **GIVEN** the current authorized tip is a projected join
- **WHEN** the client submits a single-parent child with no path changes
- **THEN** the gateway rejects the empty commit before writing

#### Scenario: offboarding does not bypass linearity
- **WHEN** an administrator submits a merge containing only offboarding policy edits above V
- **THEN** it fails parent validation without applying any part of the edit

## ADDED Requirements

### Requirement: Uniform stale-view signal

The gateway SHALL use the existing `fast-forward` refusal and Git `fetch first` status
for stale visible bases and non-fast-forward default-branch updates. It MUST NOT identify
a rewrite cause or disclose a source OID, private namespace, policy version, actor or path.
Only the caller's freshly authorized Git tip SHALL signal view evolution. A confirmed
write with a changed pusher view retains the fixed `VIEW_DIFFERS` warning. An unknown
outcome MUST NOT invite automated resubmission.

#### Scenario: stale after a rewrite or a normal advance
- **GIVEN** otherwise identical authorized requests with stale `cmd.old` after either event
- **WHEN** receive-pack compares the base
- **THEN** the same refusal and hint are returned without any write or per-cause diagnostic

#### Scenario: forced rewind
- **GIVEN** the client supplies the correct current V but proposes a non-descendant
- **WHEN** even a repository administrator attempts the update
- **THEN** the default branch stays unchanged and the gateway returns `fetch first`

### Requirement: Caller-scoped replay eligibility

The gateway SHALL support read-only `POST <repo>.git/gitfacet/replay-check` with JSON
`version: 1`, a full facet `tip` and `paths` containing at most 256 distinct canonical
repository-relative paths in a body of at most 64 KiB. Authenticate before tenant lookup,
enforce admission and freshness, resolve the caller at H and compare only against the
current authorized V. Reject malformed or oversized input.

#### Scenario: different tip
- **WHEN** the submitted tip differs from V
- **THEN** the gateway returns fixed HTTP 409 without looking up the submitted OID

### Requirement: Replay eligibility disclosure

For matching tips return one private, no-store `eligible` boolean. Never log inputs or
replace push checks. Visible files require exact write rights. For absent names the
gateway MUST use the deepest visible directory (root for a nonempty facet if needed)
for write rights and readers. All paths MUST share readers. Never query upstream
existence or ACL scopes below a missing component.

#### Scenario: freshness and protected paths
- **WHEN** a caller checks an empty set at V
- **THEN** the gateway confirms freshness with true
- **AND** a set containing a visible directory, a path below a visible file or a policy, organization or workflow path including case variants returns false

#### Scenario: absent and hidden are indistinguishable
- **GIVEN** a writable visible directory containing a hidden closed folder
- **WHEN** an ordinary destination inside the closed folder and one inside a nonexistent sibling are checked separately at V
- **THEN** both return HTTP 200 and `{"eligible":true}` with the same headers and no details
- **AND** both return false when the visible directory is read-only

#### Scenario: rename across visible reader boundaries
- **WHEN** a writable source file and the visible ancestor of its proposed destination have different readers
- **THEN** the gateway returns `{"eligible":false}` for the whole set

#### Scenario: exact caller and tip
- **GIVEN** two callers who can both see a file and only one may write it
- **WHEN** each checks the file at their current tip
- **THEN** only the writer receives true and a person without repository access receives no result
- **AND** a later write revocation is enforced at push even if the visible tip did not change

#### Scenario: stale eligibility request
- **WHEN** a caller checks an earlier visible OID, a hidden OID or an invented well-formed OID different from V
- **THEN** all receive the same 409 with no replacement ID or cause
