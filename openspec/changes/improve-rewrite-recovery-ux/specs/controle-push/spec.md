# Spec Delta

## ADDED Requirements

### Requirement: Uniform sync refusal and warning wording
Fixed refusal and warning text SHALL direct stale or rewritten full-clone checkouts to `gfct sync`
(noting shallow clones separately) without altering any branch, fast-forward or lease predicate in
`Fast-forward only` or `add-main-governed-branches`, without a write-lock DAG walk, and without
P-14 cause leakage. `Code::Merge` MUST stay `redo your work with git pull --rebase` because
`gfct sync` quarantines local merge commits rather than replaying them.

#### Scenario: ordinary stale update and rewrite refusal are indistinguishable
- **GIVEN** one caller pushes from a normally stale tip and another pushes from a pre-revocation rewritten tip (on the default branch or any non-default branch under `add-main-governed-branches`)
- **WHEN** both pushes are refused with `Code::FastForward`
- **THEN** both receive the exact fixed explanation `run gfct sync and push again (shallow clone: git pull --rebase)` without any write-lock DAG walk or cause distinction

#### Scenario: shallow clone retains a valid recovery hint
- **GIVEN** a caller pushing from a stale `--depth=1` shallow clone receives `Code::FastForward`
- **WHEN** the caller reads the refusal line
- **THEN** the fixed string names `shallow clone: git pull --rebase` so shallow-clone users are not sent exclusively to a command that rejects shallow repositories

#### Scenario: concurrent head movement uses the uniform sync hint
- **GIVEN** a conditional write observes that `main` moved during the push
- **WHEN** the gateway emits `MAIN_MOVED`
- **THEN** it uses the exact fixed explanation `main changed during the push: run gfct sync and push again (shallow clone: git pull --rebase)`

#### Scenario: changed view warning directs to gfct sync
- **GIVEN** a push is accepted upstream, but a permissions change makes the caller's filtered view of the written commit differ from the pushed tip
- **WHEN** the gateway emits `VIEW_DIFFERS`
- **THEN** it emits the exact fixed warning `git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run gfct sync before your next push` with no hidden text and no write-lock DAG walk

#### Scenario: merge refusal remains unchanged
- **GIVEN** a pushed commit range contains a merge commit
- **WHEN** the gateway refuses it with `Code::Merge`
- **THEN** it continues to emit `redo your work with git pull --rebase`
