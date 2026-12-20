## MODIFIED Requirements

### Requirement: Default-branch snapshot and synchronization
The repository MUST synchronize a bounded, validated snapshot of all heads with `--no-tags`, retain main and feature heads, and prune deleted heads. The default ceiling is 100.

#### Scenario: non-default refs are ignored
- **GIVEN** upstream has `main`, `feat/x`, and tag `v1`
- **WHEN** synchronization completes
- **THEN** the snapshot and local `main.git` contain only `main`, with no tag or feature branch

#### Scenario: bounded all-head synchronization
- **GIVEN** upstream has `main`, several feature heads and tags
- **WHEN** synchronization completes below the ceiling
- **THEN** all head OIDs are available in the shared object store, tags are absent and the snapshot contains the heads

#### Scenario: branch ceiling
- **GIVEN** upstream reports more than `GITACL_MAX_BRANCHES` heads
- **WHEN** synchronization runs
- **THEN** it fails closed with a generic unavailable result and publishes no partial snapshot

#### Scenario: remote branch deletion
- **GIVEN** `feature/x` was in the prior snapshot and upstream deleted it
- **WHEN** synchronization runs
- **THEN** the local ref and its served facet are pruned after the new snapshot is validated

### Requirement: Served head advances only with its rules
A non-default rules or projection failure MUST hide only that branch. Main failures retain repository-wide readiness failure.

#### Scenario: reads during the load of a new head
- **GIVEN** the rules of a new head X' are being loaded
- **WHEN** 60 identities run `git ls-remote`
- **THEN** every read is served at X' once the load ends, none is served at X, and none is refused with `git-acl: access rules unavailable` if the load ends within `GITACL_RULES_FAIL_SECS`

#### Scenario: new head without permission change
- **GIVEN** a new head X' that changes no permission file
- **WHEN** bob runs `git fetch`
- **THEN** he is served at X' without any rules load

#### Scenario: feature branch rules are invalid
- **GIVEN** `main` is healthy and `feature/x` contains malformed policy files
- **WHEN** a caller reads the repository
- **THEN** `feature/x` is omitted, `/ready` remains governed by healthy `main`, and no policy text is disclosed

### Requirement: Rules of a new head that cannot be loaded
A branch that cannot validate under the main snapshot MUST be hidden. No older or wider policy is used, and other branches are unaffected.

#### Scenario: invalid permission file written directly on GitHub
- **GIVEN** a commit with a broken `dev/.permissions` is written directly on GitHub (new head X')
- **WHEN** bob runs `git fetch`
- **THEN** he gets HTTP 503 with the generic message, `/ready` answers 503, and the log carries `ALERT rules unavailable` without the file name

#### Scenario: slow rules load
- **GIVEN** a right of julien on `rh/` is removed directly on GitHub (new head X') and loading the rules of X' takes 20 s
- **WHEN** julien runs `git fetch`
- **THEN** his `git fetch` waits 15 s then gets HTTP 503, never his old view of `rh/`, and his next fetch after the load is served at X'

#### Scenario: fix written on GitHub
- **GIVEN** the gateway answers 503 because the rules of X' cannot be loaded
- **WHEN** a commit that fixes `dev/.permissions` becomes the head X''
- **THEN** the next action loads the rules of X'', reads and pushes are served again at X'' without restart, and `/ready` answers 200

#### Scenario: one branch projection times out
- **GIVEN** `feature/x` exceeds its projection budget while `main` and `feature/y` are healthy
- **WHEN** the next advertisement runs
- **THEN** only `feature/x` is hidden and `feature/y` and `main` remain eligible

