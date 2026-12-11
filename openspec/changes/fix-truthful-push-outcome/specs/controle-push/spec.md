# Spec Delta

## MODIFIED Requirements

### Requirement: Push result read back from the upstream repository
After each write attempt (succeeded, failed or interrupted), the gateway MUST read back the head of `main` upstream without any cache, retrying for at most 10 s, and decide from it, never from josh's return code alone: succeeded if the head is the written commit or descends from it; refused with the code `upstream` if the write failed and the head does not contain it; otherwise a failed status with the line `push outcome unknown`, never a refusal.

#### Scenario: push written despite a failure reported by josh (19)
- **GIVEN** josh-proxy returns an error after having written bob's commit into the upstream repository
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, and a `git fetch` by bob receives no new commit

#### Scenario: real failure
- **GIVEN** josh-proxy returns an error and the head of `main` is still the base commit
- **WHEN** the gateway reads back the head
- **THEN** bob's `git push` fails with the code `upstream` and nothing is written

#### Scenario: another push lands right after the write
- **GIVEN** bob's commit was written, then alice's push was written on top of it before the read-back
- **WHEN** the gateway reads back the head of `main` and finds alice's commit
- **THEN** it checks that bob's commit is an ancestor of that head, fetching only the commits it lacks, and bob's `git push` succeeds

#### Scenario: head unreadable after the write (F2)
- **GIVEN** bob's write was sent and josh-proxy stops before the gateway can read the head back
- **WHEN** the read-back still fails after 10 seconds
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main` and never with the code `upstream`

## ADDED Requirements

### Requirement: View at the new head does not decide the push
Once the head of `main` is the commit written by the gateway, the push SHALL succeed even if the person's view at that head is not the pushed commit; the gateway SHALL then log an alert and send a fixed warning line. No line sent for the push outcome MUST contain text received from josh-proxy or the upstream repository.

#### Scenario: view at the new head differs from the pushed commit
- **GIVEN** the head of `main` is bob's written commit, but bob's view at that head is not his commit
- **WHEN** the gateway checks the view
- **THEN** bob's `git push` succeeds with `remote: git-acl: warning: push accepted, but your view of main at the new head is not your commit (for example after a permissions change): run git pull --rebase before your next push`, and the gateway logs an alert
