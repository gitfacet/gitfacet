# Spec Delta

## MODIFIED Requirements

### Requirement: Write on the checked head
[NEW, product decision] The first written commit MUST have as parent the base commit H of the checks. If `main` moved to H2 during the push without changing the pushed paths nor the author's rights on them, the gateway SHALL replay the pushed commits onto H2. Otherwise nothing MUST be written and the push is refused with the code `amont` and the explanation `main a changé pendant le push : faites git pull --rebase puis poussez à nouveau`. Writes go to `refs/heads/main` only.

#### Scenario: upstream head unchanged (18)
- **GIVEN** the checks of carole's push on `rh/politique-rh.md` read the head H
- **WHEN** the gateway writes through the address pinned on H and `main` is still H
- **THEN** the push is accepted and the written commit has H as parent

#### Scenario: upstream head advanced by a hidden commit during the push (18)
- **GIVEN** the checks of carole's push read the head H, then a commit on `rh/direction/`, hidden for her, becomes the head
- **WHEN** the gateway writes
- **THEN** the push is accepted on top of the new head if the hidden commit modifies no path of hers and her rights are unchanged, and the upstream repository keeps the hidden commit in the history; otherwise the push is refused with the code `amont` and nothing is written

#### Scenario: two simultaneous pushes
- **GIVEN** bob and alice both modify `dev/choix-tech.md`; bob's checks read the head H1
- **WHEN** alice's push is written into the upstream repository (new head H2) before bob's is written
- **THEN** bob's `git push` fails with the code `amont` and nothing of his push is written
- **AND** his next `git pull --rebase` then `git push` succeeds

#### Scenario: two simultaneous pushes on separate folders (E1)
- **GIVEN** u01 pushes on `f-000/` and u02 on `f-001/` at the same time
- **WHEN** u02's push is written first
- **THEN** u01's push is also accepted, replayed on top of u02's commit, and both commits are upstream

#### Scenario: right removed during a push
- **GIVEN** the checks of claire's push on `rh/notes.md` read the head H1, where she has `write` on `rh/`
- **WHEN** a commit that removes this right from her becomes the head before the write
- **THEN** the push is refused with the code `amont` and nothing is written

## ADDED Requirements

### Requirement: Push outcome when the read-back fails
[NEW] If the head of `main` cannot be read back after a write attempt (josh-proxy or the upstream unreachable, shutdown in progress), the gateway MUST NOT announce a refusal: it SHALL end the push with a failed status and the line `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`. A client told that its push was refused MUST find its commit absent from the upstream.

#### Scenario: shutdown during the write (F2)
- **GIVEN** the upstream applied bob's write and holds its answer
- **WHEN** the instance receives SIGTERM before the answer
- **THEN** bob's `git push` either succeeds or prints `push outcome unknown`, never a refusal with the code `amont`

#### Scenario: answer lost after the write, read-back possible (F1)
- **GIVEN** the upstream applies bob's write, then the connection drops before josh-proxy receives the answer
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, as required by "Push result read back from the upstream repository"
