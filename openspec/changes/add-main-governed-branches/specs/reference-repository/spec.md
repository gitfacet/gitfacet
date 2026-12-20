# Spec Delta

## MODIFIED Requirements

### Requirement: Served head advances only with its rules
A branch head SHALL switch atomically only after its content and current-`main` rules are loaded. Non-default failures MUST not affect readiness or healthy branches.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Each served branch head SHALL switch from X to a new head X' only once X' is in the reference repository and its rules, rights history and paths are loaded under the current `main` policy snapshot; the switch MUST be atomic. A rules load SHALL happen only if a permission file (any `.permissions` file and any file under `.org/`, deliberately wider than the subset validated by `format-permissions`) changed between X and X'. An action whose branch-head check announced X' MUST wait for the switch and be served at X', never at X. A non-default branch load or projection failure is isolated to that branch and MUST NOT fail `/ready`, hide `main`, or hide a healthy branch. A default-branch load failure follows `Rules of a new head that cannot be loaded` and keeps repository readiness failed.

#### Scenario: reads during the load of a new head
- **GIVEN** the rules of a new feature head X' are being loaded while `main` is healthy
- **WHEN** 60 identities run `git ls-remote`
- **THEN** every read of that branch is served at X' once the load ends, none is served at X, and `main` remains eligible throughout

#### Scenario: new head without permission change
- **GIVEN** a new branch head X' that changes no permission file under the current main policy
- **WHEN** bob runs `git fetch`
- **THEN** he is served at X' without any rules load

#### Scenario: feature branch rules are invalid
- **GIVEN** `main` is healthy and `feature/x` contains malformed policy-shaped content
- **WHEN** a caller reads the repository
- **THEN** `feature/x` is omitted, `/ready` remains governed by healthy `main`, and no policy text is disclosed


### Requirement: Rules of a new head that cannot be loaded
The gateway SHALL fetch a new configured default-branch head and load required policy within `GITACL_RULES_FAIL_SECS=30` in total. `RulesError::Invalid`, `ViewError::Period`, `ViewError::NonLinear`, unprovable main boundaries or timeout MUST fail closed with generic HTTP 503 or failed side-band status after keepalive, `/ready` at 503 and `ALERT rules unavailable` without paths. It MUST never fall back to the old `main` head or old `main` rules. Transient failures remain request-level 503/502 outcomes. A non-default branch failure is isolated: that branch MUST be hidden with no old or wider branch view, while a healthy `main` keeps `/ready` healthy and remains readable and writable. A merge alone MUST NOT fail.

#### Scenario: invalid permission file written directly on GitHub
- **GIVEN** a commit with a broken `dev/.permissions` is written directly on GitHub as a new `main` head X'
- **WHEN** bob runs `git fetch`
- **THEN** he gets HTTP 503 with the generic message, `/ready` answers 503, and the log carries `ALERT rules unavailable` without the file name or path

#### Scenario: slow rules load
- **GIVEN** a right of julien on `rh/` is removed directly on GitHub as a new `main` head X' and loading the rules of X' takes 35 s
- **WHEN** julien runs `git fetch` under the default rules deadline
- **THEN** his `git fetch` waits at most 30 s then gets HTTP 503, never his old view of `rh/` or old `main` rules, and the next fetch after a valid load is served at the current head

#### Scenario: fix written on GitHub
- **GIVEN** the gateway answers 503 because the rules of `main` head X' cannot be loaded
- **WHEN** a commit that fixes `dev/.permissions` becomes the `main` head X''
- **THEN** the next action loads the rules of X'', reads and pushes are served again at X'' without restart, and `/ready` answers 200

#### Scenario: non-default branch failure is isolated
- **GIVEN** `main` is healthy and `feature/x` contains malformed policy-shaped content or exceeds its branch projection budget
- **WHEN** the next advertisement or branch read runs
- **THEN** only `feature/x` is hidden with an opaque unavailable result, no old or wider `feature/x` view is served, `/ready` remains 200, and `main` plus healthy branches remain available

#### Scenario: one branch projection times out
- **GIVEN** `feature/x` exceeds its projection budget while `main` and `feature/y` are healthy
- **WHEN** the next advertisement runs
- **THEN** only `feature/x` is hidden and `feature/y` and `main` remain eligible


### Requirement: Default-branch snapshot and synchronization
The reference repository SHALL fetch a bounded, validated all-head snapshot with `--no-tags`, retain `main` and feature heads in one object store, and prune deletions only after validation.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> The reference repository SHALL request and parse a bounded set of `refs/heads/*` heads from upstream, including `refs/heads/<default_branch>` (by default `refs/heads/main`), with `--no-tags`. Synchronization SHALL fetch and validate up to `GITACL_MAX_BRANCHES` total heads (including `main`) into one shared object store, set `HEAD` to the configured default branch, retain validated non-default head refs, and prune deleted heads only after the replacement snapshot is complete. It MUST reject or fail closed without publishing a partial snapshot when the upstream reports more than `GITACL_MAX_BRANCHES` total heads. Tags and non-head namespaces MUST remain absent. The HTTP ls-refs client keeps a two-second idle pool timeout and retries one non-timeout transport failure.

#### Scenario: non-default refs are ignored
- **GIVEN** upstream has `main`, `feat/x`, and tag `v1`
- **WHEN** synchronization completes
- **THEN** the validated snapshot and shared object store retain `main` and `feat/x`, contain no tag, and expose `feat/x` only after caller-specific visibility checks

#### Scenario: bounded all-head synchronization
- **GIVEN** upstream has `main`, `feat/x`, `feat/y` and tag `v1`, with no more than `GITACL_MAX_BRANCHES` heads
- **WHEN** synchronization completes
- **THEN** the shared object store contains the validated OIDs and required ancestors for `main`, `feat/x` and `feat/y`, the snapshot retains those heads, `HEAD` points to `main`, and no tag is present

#### Scenario: branch ceiling
- **GIVEN** upstream reports more than `GITACL_MAX_BRANCHES` heads
- **WHEN** synchronization runs
- **THEN** it rejects the excess deterministically, publishes no partial snapshot, and prunes or replaces no existing served snapshot

#### Scenario: remote branch deletion
- **GIVEN** `feature/x` was in the prior snapshot and upstream deleted it
- **WHEN** synchronization runs
- **THEN** the replacement snapshot is validated, then the local ref and its served facet are pruned while `main` and remaining feature heads stay available

