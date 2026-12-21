# Spec Delta

## MODIFIED Requirements

### Requirement: Fast-forward only
Ordinary updates MUST start from the caller facet tip. The configured default branch never accepts non-fast-forwards. A non-default rewrite MUST satisfy the safe predicate and exact lease. The fixed explanation is uniform and does not identify whether the refusal came from an ordinary advance, a revocation rewrite or another non-default rewrite condition.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> When an ordinary update does not start from the caller's current facet tip for its branch, a forced update is attempted without satisfying the safe non-default rewrite predicate, or the upstream refuses the conditional branch write because its expected value is no longer current, the gateway MUST refuse at once with Git's "fetch first" status and the fixed line `remote: git-acl: denied: refs/heads/<branch>: fast-forward: run gfct sync (or git pull --rebase) and push again`, without changing upstream. The configured default branch never accepts a non-fast-forward update. A non-default branch may use `--force-with-lease` only for the complete safe rewrite predicate under the current main policy.

#### Scenario: author's view behind before the upload
- **GIVEN** u02's `feature/x` clone is behind its view because u01 wrote in `f-000/`, which u02 reads
- **WHEN** u02 pushes
- **THEN** git prints `! [rejected] feature/x -> feature/x (fetch first)` with its usual advice, before sending the pack

#### Scenario: author's view moved while the push was queued
- **GIVEN** u02's push waits behind u01's push on `feature/x`, which u02 reads
- **WHEN** u01's push is accepted
- **THEN** u02's `git push` fails with `! [remote rejected] feature/x -> feature/x (fetch first)` and the fixed line, and nothing of it is written

#### Scenario: refusal answered after the update of the copy
- **GIVEN** GitHub refused bob's write because `feature/x` moved to X'
- **WHEN** bob's `git push` returns the refusal
- **THEN** the served branch head is already X', and bob's immediate new push is checked at X'

#### Scenario: invisible commit arrived in the meantime (04)
- **GIVEN** carole pushed a change of `rh/direction/grille-salaires.md` after bob's last `git pull`
- **WHEN** bob pushes a commit on `dev/` from his current visible tip
- **THEN** the push is accepted, since the head of bob's view has not changed, and carole's commit is retained in the upstream replay base

#### Scenario: stale branch lease
- **GIVEN** another writer advances `feature/x` after the caller's advertisement
- **WHEN** the caller pushes with the old facet tip
- **THEN** the gateway refuses with the fixed `fetch first` response and writes nothing

### Requirement: Push result read back from the upstream repository
The gateway MUST decide every push from one bounded uncached read-back of the targeted branch, with positive proof taking precedence and uncertainty returning the fixed unknown outcome. A positive read-back whose filtered view differs from the written commit uses one fixed warning and no DAG-cause explanation.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> After each write attempt, the gateway MUST read back the targeted branch head upstream, uncached, retrying for 10 s in all, and decide from it, never from a return code alone:
> - Positive read-back precedence: succeeded if the targeted branch head is the written commit C or descends from it (walking at most 100 commits above the checked expected head X).
> - Pre-upload stale-lease rollback/conflict rule (#91 `server/crates/gateway/src/push.rs` `conclude`): when `git push --force-with-lease=refs/heads/<branch>:<X>` fails locally before sending any packfile with `[rejected] … (stale info)` and the read-back is non-positive, the push MUST fail with `fetch first` per `"Fast-forward only"`, never `push outcome unknown`.
> - Otherwise, the push is refused (`fetch first` per `"Fast-forward only"` when GitHub's `[remote rejected]` status line for the targeted ref reports `non-fast-forward`, or code `upstream` for any other GitHub `[remote rejected]` status line refusing that ref such as a branch rule or hook) ONLY if the write failed with that status line AND the read-back provably cannot contain C (X read twice at least 1 s apart, or a descendant of X without C); any other outcome MUST fail with `push outcome unknown` carrying `git-acl: push outcome unknown: run git fetch to check whether your commit is on <branch>`, never a refusal.

#### Scenario: push written despite a failure reported by the upstream write (19)
- **GIVEN** the upstream applied bob's write and the write call then reported a failure or lost its answer (name kept from #89: the write no longer goes through FacetEngine)
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, and a `git fetch` by bob receives no new commit

#### Scenario: real failure
- **GIVEN** the write returns GitHub's status line refusing `main` (for example `! [remote rejected] … -> main (protected branch hook declined)`) and the head of `main` is still the base commit
- **WHEN** the gateway reads back the head twice in a row, at least 1 s apart
- **THEN** bob's `git push` fails with the code `upstream` and nothing is written

#### Scenario: refusal word outside the upstream status line
- **GIVEN** the write call failed and its output contains a refusal word (for example `cannot lock ref` or `hook declined`) but no upstream status line refusing `main`
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `push outcome unknown`, never with the code `upstream`

#### Scenario: write call failed without an answer
- **GIVEN** the write call times out or its connection drops, with no answer from the upstream repository
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `upstream`

#### Scenario: another push lands right after the write
- **GIVEN** bob's commit was written, then alice's push was written on top of it before the read-back
- **WHEN** the gateway reads back the head of `main` and finds alice's commit
- **THEN** it checks, walking at most 100 commits above the base commit and within the 10 s, that bob's commit is an ancestor of that head, and bob's `git push` succeeds

#### Scenario: positive read-back takes precedence over the write error (#89)
- **GIVEN** the write call reports a failure or a stale-lease refusal after GitHub has accepted bob's commit C
- **WHEN** the uncached read-back finds C at the head, or finds a descendant whose bounded ancestry contains C
- **THEN** bob's push succeeds, even if his filtered view does not have C as its tip, and the gateway logs an alert plus the fixed warning without relaying upstream text

#### Scenario: view of the written commit differs from the pushed commit (#89)
- **GIVEN** the head of `main` contains bob's written commit C, but the filtered view at C is not bob's pushed tip
- **WHEN** the gateway concludes the push from the positive read-back
- **THEN** bob's push succeeds, the gateway logs an alert and sends the fixed warning, and no FacetEngine or GitHub text is relayed

#### Scenario: direct upstream write disconnected without a status line (#89)
- **GIVEN** the direct GitHub write loses its connection without a status line for `main`
- **WHEN** the bounded read-back cannot prove that C landed
- **THEN** bob's push ends with `push outcome unknown`, never `upstream`, and no upstream text is relayed

#### Scenario: head read back older than the base commit
- **GIVEN** the write failed without a pre-upload `[rejected] … (stale info)` lease conflict (or reported accepted), and the head read back is an ancestor of the base commit (stale copy of the upstream repository)
- **WHEN** the gateway relates it to bob's commit
- **THEN** it reads again, and if no read is conclusive within 10 s, bob's `git push` fails with `push outcome unknown`, never with the code `upstream` (a pre-upload `[rejected] … (stale info)` on rollback follows Scenario X16 and fails with `fetch first`)

#### Scenario: head unreadable after the write (F2)
- **GIVEN** bob's write was sent and the upstream stops answering before the gateway can read the head back
- **WHEN** the read-back still fails after 10 seconds, even if an earlier read had returned the base commit
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main` and never with the code `upstream`

#### Scenario: write reported accepted but commit absent
- **GIVEN** the upstream reported bob's write accepted
- **WHEN** the head read back stays the base commit for 10 s, or descends from it without bob's commit
- **THEN** bob's `git push` fails with `push outcome unknown`, never a refusal, and the gateway logs an alert

#### Scenario: service token refused by the upstream repository
- **GIVEN** GitHub answers HTTP 401 or 403 to the write (service token refused), without any status line for `main`
- **WHEN** the head of `main` stays the base commit (or cannot be read) for the whole read-back
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `upstream`
- **AND** the gateway evicts and renews the service token, logs the fixed alert, and relays no upstream text

#### Scenario: accepted push whose rules cannot be loaded
- **GIVEN** GitHub accepted carole's push C, and the rules of C fail to load
- **WHEN** the gateway answers
- **THEN** carole's `git push` succeeds, and the served head follows "Rules of a new head that cannot be loaded" (`reference-repository` capability)

#### Scenario: accepted write with changed facet tip
- **GIVEN** the upstream branch contains the written commit but current `main` policy changes the caller's projection
- **WHEN** read-back completes
- **THEN** the push succeeds with the fixed `VIEW_DIFFERS` warning and no hidden text

## ADDED Requirements

### Requirement: Uniform sync refusal and warning wording
For every caller, fixed outcome text SHALL be selected without a per-cause DAG walk under the write lock. Fast-forward, merge, concurrent-head and changed-view outcomes retain P-14 opacity and the exact mappings below.

#### Scenario: fast-forward and rewrite refusals are indistinguishable
- **GIVEN** two callers encounter an ordinary stale update and a non-default rewrite that fails its
  safe predicate
- **WHEN** both pushes are refused with `Code::FastForward`
- **THEN** each receives exactly `run gfct sync (or git pull --rebase) and push again` and neither
  response identifies the underlying DAG cause

#### Scenario: merge refusal is fixed
- **GIVEN** a pushed range contains a merge commit
- **WHEN** the gateway refuses it with `Code::Merge`
- **THEN** the explanation is exactly `redo your work with gfct sync (or git pull --rebase)`

#### Scenario: concurrent head movement has fixed text
- **GIVEN** a conditional write observes that `main` moved
- **WHEN** the gateway reports `MAIN_MOVED`
- **THEN** it uses exactly `main changed during the push: run gfct sync (or git pull --rebase) and push again`

#### Scenario: changed view warning is fixed
- **GIVEN** a push is accepted but a permissions change makes the caller's written view differ
- **WHEN** the gateway emits a warning
- **THEN** it emits exactly `git-acl: warning: push accepted, but your view of the written commit
  differs from the commit you pushed (for example after a permissions change): run gfct sync before
  your next push` and performs no write-lock DAG walk to explain it
