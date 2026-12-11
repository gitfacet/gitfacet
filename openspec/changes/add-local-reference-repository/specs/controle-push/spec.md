## MODIFIED Requirements

### Requirement: Write on the checked head
Each push is tied to one commit X of `main` (`reference-repository` capability, "One commit per operation"): every check MUST be computed at X, and the first written commit MUST have X as its only parent. Writes go to `refs/heads/main` only. The gateway MUST make a single write attempt per push, never retry it, and never rebase the author's work; a rights decision MUST NOT be reused on another commit.

#### Scenario: upstream head unchanged (18)
- **GIVEN** the checks of carole's push on `rh/politique-rh.md` ran at X
- **WHEN** the gateway writes with the expected value X and `main` is still X
- **THEN** the push is accepted and the written commit has X as its only parent

#### Scenario: upstream head advanced by a hidden commit during the push (18)
- **GIVEN** the checks of carole's push ran at X, then a commit on `rh/direction/`, hidden for her, is written directly on GitHub (new head X')
- **WHEN** the upstream refuses the write expected at X
- **THEN** carole's `git push` fails with `fetch first`, nothing is written, and the hidden commit stays in the history
- **AND** her `git pull` brings no commit, and her next `git push` is accepted with X' as parent

#### Scenario: two simultaneous pushes
- **GIVEN** bob and alice both read `dev/`, and both push at the same time
- **WHEN** alice's push is written first (new head X2, which changes bob's view)
- **THEN** bob's `git push` fails at once with `fetch first` and nothing of his push is written
- **AND** his next `git pull --rebase` then `git push` succeeds

#### Scenario: right removed during a push
- **GIVEN** the checks of claire's push on `rh/notes.md` ran at X1, where she has `write` on `rh/`
- **WHEN** a commit written directly on GitHub that removes this right becomes the head X2 before the write
- **THEN** the write expected at X1 is refused, her `git push` fails with `fetch first` and nothing is written
- **AND** her next push is checked at X2 and refused with the code `non-autorise`

### Requirement: Push result read back from the upstream repository
After each write attempt (succeeded, failed or interrupted), the gateway MUST read back the head G of `main` upstream without any cache, retrying for 10 s in all, and decide from it, never from a return code alone: succeeded if G is the written commit C or descends from it; refused only if the write failed and G provably cannot contain C; otherwise a failed status with the line `push outcome unknown`, never a refusal. The read-back only reads; it never repeats the write.

#### Scenario: push written despite a failure reported by josh (19)
- **GIVEN** the upstream applied bob's write and the write reported a failure or its answer was lost (the name is kept from the current spec: the write no longer goes through josh-proxy)
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, and a `git fetch` by bob receives no new commit

#### Scenario: real failure
- **GIVEN** the upstream explicitly refused bob's write (for example a branch rule) and the head of `main` is still the base commit X
- **WHEN** the gateway reads back the head
- **THEN** bob's `git push` fails with the code `amont` and nothing is written

#### Scenario: write call failed without an answer
- **GIVEN** the write call times out or its connection drops, with no answer from the upstream repository
- **WHEN** the head of `main` stays the base commit X for the whole read-back
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `amont`

#### Scenario: write reported accepted but commit absent
- **GIVEN** the upstream reported bob's write accepted
- **WHEN** the head read back stays X for 10 s, or descends from X without C
- **THEN** bob's `git push` fails with `push outcome unknown`, never a refusal, and the gateway logs an alert

#### Scenario: another push lands right after the write
- **GIVEN** bob's commit C was written, then another commit was written on top of it before the read-back
- **WHEN** the gateway reads back the head G
- **THEN** it checks, within 100 commits and the 10 s, that C is an ancestor of G, and bob's `git push` succeeds

#### Scenario: head read back older than the base commit
- **GIVEN** the head read back is an ancestor of the base commit X
- **WHEN** the gateway relates it to bob's commit
- **THEN** it reads again, and if no read is conclusive within 10 s, bob's `git push` fails with `push outcome unknown`, never with the code `amont`

#### Scenario: head unreadable after the write (F2)
- **GIVEN** bob's write was sent and the upstream stops answering before the gateway can read the head back
- **WHEN** the read-back still fails after 10 seconds, even if an earlier read had returned the base commit
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main` and never with the code `amont`

#### Scenario: accepted push whose rules cannot be loaded
- **GIVEN** GitHub accepted carole's push C, and the rules of C fail to load
- **WHEN** the gateway answers
- **THEN** carole's `git push` succeeds, and the served head follows "Rules of a new head that cannot be loaded" (`reference-repository` capability)

### Requirement: Upstream repository refusal
If the upstream refuses the write for a reason other than a moved `main` (outage, GitHub rule, token rights), the gateway MUST refuse the push with the code `amont` and the fixed explanation `le dépôt amont a refusé l'écriture : réessayez après git pull --rebase`, without retry. It MUST NOT relay the upstream's text, which can contain names or paths; the log keeps only its code. No partial commit MUST remain written.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during a maintenance
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** `git push` fails with the code `amont` and the fixed explanation, without the text returned by GitHub, nor the service token
- **AND** the log contains the code `amont` and not this text

## ADDED Requirements

### Requirement: Conditional write with an explicit expected value
The gateway SHALL write directly to the upstream with X, the commit of the rights, as explicit expected value of `main` (`git push --force-with-lease=refs/heads/main:<X>`, no `+` nor `--force`): `main` is updated only if it is still exactly X, checked by the upstream when it applies the update, even if `main` moved after the head check. The expected value MUST NOT be the value advertised at write time nor rely only on fast-forward. Only objects not reachable from X SHALL be sent.

#### Scenario: upstream rewound to an ancestor during the push
- **GIVEN** the checks of claire's push ran at X1, then `main` is moved upstream back to X0, an ancestor of X1
- **WHEN** the gateway writes with the expected value X1
- **THEN** the upstream refuses the write, nothing is written, the push fails with `fetch first`, and the gateway follows X0 before answering

#### Scenario: write between the head check and the sending
- **GIVEN** the upstream advertised `main` = X at the start of the write exchange
- **WHEN** another writer moves `main` to X' before the gateway's update is applied
- **THEN** the upstream refuses the update expected at X, and nothing of the push is written on X'

#### Scenario: small push on a big repository
- **GIVEN** a repository of 1.2 GiB and u01 who adds a 1 KiB file
- **WHEN** the push is written
- **THEN** the gateway downloads nothing of the repository from the upstream, and sends only the new commit, its new trees and the new file

### Requirement: Standard refusal when main moved
When the author's commit does not start from the tip of its view at X, or the upstream refuses the write because `main` is no longer X, the gateway MUST refuse at once with Git's "fetch first" status: from its push advertisement when the client can see it before uploading, otherwise `ng refs/heads/main fetch first` with the fixed line `remote: git-acl: refusé : refs/heads/main : avance-rapide : faites git pull --rebase puis poussez à nouveau`, nothing from the upstream.

#### Scenario: author's view behind before the upload
- **GIVEN** u02's clone is behind its view because u01 wrote in `f-000/`, which u02 reads
- **WHEN** u02 pushes
- **THEN** git prints `! [rejected] main -> main (fetch first)` with its usual advice, before sending the pack

#### Scenario: author's view moved while the push was queued
- **GIVEN** u02's push waits behind u01's push on `f-000/`, which u02 reads
- **WHEN** u01's push is accepted
- **THEN** u02's `git push` fails with `! [remote rejected] main -> main (fetch first)` and the fixed line, and nothing of it is written

#### Scenario: refusal answered after the update of the copy
- **GIVEN** GitHub refused bob's write because `main` moved to X'
- **WHEN** bob's `git push` returns the refusal
- **THEN** the served head is already X', and bob's immediate new push is checked at X'

### Requirement: Pushes queued per repository
The gateway SHALL process the checks and the write of the pushes of one repository one after the other, first come first served. A push's base X SHALL be the head checked upstream when it takes the write lock. A push MUST wait for its turn instead of being refused, within `GITACL_MAX_CONCURRENT_PUSHES` pushes in flight (default 8, waiting included) and `GITACL_PUSH_QUEUE_SECS` of wait (default 60); beyond, 503 with `Retry-After`.

#### Scenario: two simultaneous pushes on folders invisible to each other
- **GIVEN** u01 and u03 do not see each other's folders
- **WHEN** they push at the same time
- **THEN** both pushes are accepted, one after the other, and neither gets `fetch first`

#### Scenario: outside write during the wait in the queue
- **GIVEN** u01's push waits in the queue, and a commit in a folder u01 does not see is written directly on GitHub meanwhile
- **WHEN** u01's push takes the write lock
- **THEN** it is checked and rebuilt on the new head and accepted, without `fetch first`

#### Scenario: more than six pushes in a minute
- **GIVEN** six pushes on the repository were written in the last minute
- **WHEN** a seventh arrives
- **THEN** it goes through the queue like any push, is written if accepted, and the log carries `ALERT envelope` for the push rate

#### Scenario: too many pushes
- **GIVEN** 8 pushes are in flight on the instance
- **WHEN** a ninth arrives
- **THEN** it gets HTTP 503 with `Retry-After` in under 1 s, its body not read

#### Scenario: wait too long
- **GIVEN** GitHub is so slow that bob's push waited 60 s for its turn
- **WHEN** the wait ends
- **THEN** bob's push is refused with the code `amont` and `trop de pushs en attente : réessayez dans 30 s`, and nothing is written
