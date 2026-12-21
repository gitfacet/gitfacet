# Spec Delta

## MODIFIED Requirements

### Requirement: Fast-forward only
When a push does not start from the caller's current default-branch view tip at X, attempts a force
update, or fails upstream because the head moved, the gateway MUST refuse at once with Git's
"fetch first" status and `remote: git-acl: denied: refs/heads/<default_branch>: fast-forward: run gfct sync and push again`,
without modifying upstream. Reconciled with `add-main-governed-branches`, the same uniform text
applies to every targeted `<branch>` without revealing the refusal cause.

#### Scenario: author's view behind before the upload
- **GIVEN** u02's clone is behind its view because u01 wrote in `f-000/`, which u02 reads
- **WHEN** u02 pushes
- **THEN** git prints `! [rejected] main -> main (fetch first)` with its usual advice, before sending the pack

#### Scenario: author's view moved while the push was queued
- **GIVEN** u02's push waits behind u01's push on `f-000/`, which u02 reads
- **WHEN** u01's push is accepted
- **THEN** u02's `git push` fails with `! [remote rejected] main -> main (fetch first)` and `remote: git-acl: denied: refs/heads/main: fast-forward: run gfct sync and push again`, and nothing of it is written

#### Scenario: refusal answered after the update of the copy
- **GIVEN** GitHub refused bob's write because `main` moved to X'
- **WHEN** bob's `git push` returns the refusal
- **THEN** the served head is already X', and bob's immediate new push is checked at X'

#### Scenario: invisible commit arrived in the meantime (04)
- **GIVEN** carole pushed a change of `rh/direction/grille-salaires.md` after bob's last sync
- **WHEN** bob pushes a commit on `dev/`
- **THEN** the push is accepted, since the head of bob's view has not changed, and carole's commit is the parent of bob's commit in the upstream repository

## ADDED Requirements

### Requirement: Uniform sync refusal and warning wording
Fixed refusal and warning text SHALL direct stale or rewritten checkouts to `gfct sync` without a
write-lock DAG walk or P-14 cause leak. `Code::Merge` MUST stay `redo your work with git pull --rebase`
because `gfct sync` quarantines local merge commits rather than replaying them.

#### Scenario: ordinary stale update and rewrite refusal are indistinguishable
- **GIVEN** one caller pushes from a normally stale tip and another pushes from a pre-revocation rewritten tip
- **WHEN** both pushes are refused with `Code::FastForward`
- **THEN** both receive the exact fixed explanation `run gfct sync and push again` without any per-cause DAG walk or raw `git pull --rebase` suggestion

#### Scenario: concurrent head movement uses the uniform sync hint
- **GIVEN** a conditional write observes that `main` moved during the push
- **WHEN** the gateway emits `MAIN_MOVED`
- **THEN** it uses the exact fixed explanation `main changed during the push: run gfct sync and push again`

#### Scenario: changed view warning directs to gfct sync
- **GIVEN** a push is accepted upstream, but a permissions change makes the caller's filtered view of the written commit differ from the pushed tip
- **WHEN** the gateway emits `VIEW_DIFFERS`
- **THEN** it emits the exact fixed warning `git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run gfct sync before your next push` with no hidden text and no write-lock DAG walk

#### Scenario: merge refusal remains unchanged
- **GIVEN** a pushed commit range contains a merge commit
- **WHEN** the gateway refuses it with `Code::Merge`
- **THEN** it continues to emit `redo your work with git pull --rebase`
