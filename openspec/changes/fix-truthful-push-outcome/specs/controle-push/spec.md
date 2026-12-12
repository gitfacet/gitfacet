# Spec Delta

## MODIFIED Requirements

### Requirement: Upstream repository refusal
If the upstream repository or josh-proxy refuses the write (GitHub rule, conflict), the gateway MUST refuse the push with the code `amont` and the fixed explanation `le dépôt amont a refusé l'écriture : réessayez après git pull --rebase` ("the upstream repository refused the write: try again after git pull --rebase"), without automatic retry. This refusal MUST rest on the upstream's status line refusing `main`; any other failed write follows the push result read back.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during a maintenance
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** `git push` fails with the code `amont` and the fixed explanation, without the text returned by GitHub or by josh-proxy, nor the service token
- **AND** the log contains the code `amont` and not this text

#### Scenario: service token refused by the upstream repository
- **GIVEN** the upstream repository answers the gateway's write with HTTP 401 or 403 (service token refused), without any status line for `main`
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `amont`
- **AND** the gateway logs a fixed alert, evicts the service token, and relays no text of the upstream repository

### Requirement: Push result read back from the upstream repository
After each write attempt, the gateway MUST read back the head of `main` upstream, uncached, retrying for 10 s in all, and decide from it, never from josh's return code alone: succeeded if the head is the written commit or descends from it; refused with the code `amont` only if the write failed and the head provably cannot contain it (an upstream refusal is only its status line for `main`); otherwise a failed status with the line `push outcome unknown`, never a refusal.

#### Scenario: push written despite a failure reported by josh (19)
- **GIVEN** josh-proxy returns an error after having written bob's commit into the upstream repository
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, and a `git fetch` by bob receives no new commit

#### Scenario: real failure
- **GIVEN** josh-proxy relays the upstream repository's status line refusing `main` (for example `! [rejected] … -> main (non-fast-forward)`) and the head of `main` is still the base commit
- **WHEN** the gateway reads back the head twice in a row, at least 1 s apart
- **THEN** bob's `git push` fails with the code `amont` and nothing is written

#### Scenario: refusal word outside the upstream status line
- **GIVEN** the write call failed and its output contains a refusal word (for example `cannot lock ref` or `hook declined`) but no upstream status line refusing `main`
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `push outcome unknown`, never with the code `amont`

#### Scenario: write call failed without an answer
- **GIVEN** the write call times out or its connection drops, with no answer from the upstream repository
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `amont`

#### Scenario: another push lands right after the write
- **GIVEN** bob's commit was written, then alice's push was written on top of it before the read-back
- **WHEN** the gateway reads back the head of `main` and finds alice's commit
- **THEN** it checks, fetching only commits not older than the base commit, at most 100 of them and within the 10 s, that bob's commit is an ancestor of that head, and bob's `git push` succeeds

#### Scenario: head read back older than the base commit
- **GIVEN** the head read back is an ancestor of the base commit (stale copy of the upstream repository)
- **WHEN** the gateway relates it to bob's commit
- **THEN** it reads again, and if no read is conclusive within 10 s, bob's `git push` fails with `push outcome unknown`, never with the code `amont`

#### Scenario: head unreadable after the write (F2)
- **GIVEN** bob's write was sent and josh-proxy stops before the gateway can read the head back
- **WHEN** the read-back still fails after 10 seconds, even if an earlier read had returned the base commit
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main` and never with the code `amont`

## ADDED Requirements

### Requirement: View of the written commit does not decide the push
Once the head of `main` contains the commit written by the gateway, the push SHALL succeed even if the person's view of that written commit is not the pushed commit; the gateway SHALL then log an alert and send a fixed warning line. No line sent for the push outcome MUST contain text received from josh-proxy or the upstream repository.

#### Scenario: view of the written commit differs from the pushed commit
- **GIVEN** the head of `main` contains bob's written commit, but bob's view of that commit is not the commit he pushed
- **WHEN** the gateway checks the view
- **THEN** bob's `git push` succeeds with `remote: git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push`, and the gateway logs an alert

### Requirement: Upstream refusal text not relayed
The gateway MUST NOT relay the text of an upstream refusal, which can contain the filter (hence hidden names) or branch names; the log only keeps its code. No partial commit MUST remain written.

#### Scenario: refusal text naming a hidden folder
- **GIVEN** the upstream repository refuses bob's write with a text naming `rh/direction/`, which bob cannot read
- **WHEN** the gateway answers bob
- **THEN** no line sent to bob contains that text, the log keeps only the code `amont`, and no partial commit is written

### Requirement: Failed write without an upstream status line
A failed write without the upstream repository's status line refusing `main` (outage, timeout, service token refused with HTTP 401 or 403) MUST follow the push result read back, never a refusal with the code `amont`. When the cause is the service token, the gateway MUST log a fixed alert and evict the token, without relaying any upstream text.

#### Scenario: josh-proxy unreachable during the write
- **GIVEN** the write call to josh-proxy times out with no status line for `main`
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `push outcome unknown`, never with the code `amont`
