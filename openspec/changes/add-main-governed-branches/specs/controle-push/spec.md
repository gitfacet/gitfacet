## MODIFIED Requirements

### Requirement: Check before write
The gateway MUST lock, snapshot all heads and current main policy, then check every commit before one upstream write. Any failure rejects the whole push.

#### Scenario: push accepted (04)
- **GIVEN** bob has cloned and modifies `dev/choix-tech.md` then `dev/notes.md` in two commits
- **WHEN** he runs `git push origin main`
- **THEN** `git push` succeeds, the upstream repository advances by two commits on the base commit, only these two files change
- **AND** the message, author and date of each commit are kept

#### Scenario: no divergence after an accepted push (04, 07)
- **GIVEN** bob's push has just been accepted
- **WHEN** bob runs `git fetch`
- **THEN** `origin/main` is equal to his local commit, and a fresh clone by bob has the same head

#### Scenario: one faulty commit on a feature branch
- **GIVEN** bob pushes three commits to `feature/x` and the second changes a path not writable under current `main` policy
- **WHEN** the gateway validates the range
- **THEN** all three are refused and no upstream branch ref changes

### Requirement: Default branch refs only
The gateway MUST accept one valid `refs/heads/<branch>` command. Tags, namespaces and multi-ref pushes remain refused. Main cannot be created, deleted or forced.

#### Scenario: non-default reference, creation and deletion refused
- **WHEN** an identity updates, creates, or deletes any `refs/heads/<other>` reference
- **THEN** the gateway returns `Code::Branch`, leaves upstream unchanged, and reveals no branch state

#### Scenario: tag refused
- **WHEN** bob runs `git push origin v2`
- **THEN** the push is refused with the code `branch`

#### Scenario: tag or multi-ref push refused
- **WHEN** a client sends a tag or more than one ref command
- **THEN** the gateway returns `Code::Branch` and performs no upstream write

### Requirement: Fast-forward only
Ordinary updates MUST start at the caller facet tip and be linear. Only the explicit safe non-default rewrite predicate permits a non-fast-forward.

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

#### Scenario: invisible commit arrived in the meantime (04)
- **GIVEN** carole pushed a change of `rh/direction/grille-salaires.md` after bob's last `git pull`
- **WHEN** bob pushes a commit on `dev/`
- **THEN** the push is accepted, since the head of bob's view has not changed, and carole's commit is the parent of bob's commit in the upstream repository

#### Scenario: stale branch lease
- **GIVEN** another writer advances `feature/x` after the caller's advertisement
- **WHEN** the caller pushes with the old facet tip
- **THEN** the gateway refuses with the fixed `fetch first` response and writes nothing

### Requirement: Rights required to write
Every creation, update and permitted rewrite MUST run `check_push` under main policy. Side policy edits are refused and hidden files survive replay.

#### Scenario: folder admin
- **WHEN** alice, `admin` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is accepted and julien has `write` on `dev/` at the next operation

#### Scenario: creation of a protected subfolder
- **WHEN** carole, `admin` on `rh/`, creates `rh/enquetes/.permissions` with `inherit: false` and `"carole": admin`
- **THEN** the push is accepted, since her role on `rh/enquetes/` is `admin` by inheritance at the base commit
- **AND** a second commit in the same push writing `rh/enquetes/notes.md` is accepted because she retained access

#### Scenario: self-revocation or folder closure in C1 blocks C2
- **WHEN** alice pushes two commits where `C1` removes her own write/admin rights on `dev/` (or creates `dev/closed/.permissions` with `inherit: false` excluding herself) and `C2` writes a file or `.permissions` inside that folder
- **THEN** the whole push is refused with `unauthorized` on `C2`'s path and nothing is written upstream

#### Scenario: unauthorized self-elevation in C1 never authorizes C2 (M11)
- **WHEN** claire (`write` on `rh/`, not `admin`) pushes `C1` modifying `rh/.permissions` to grant herself `admin` and `C2` creating `rh/prive/.permissions`
- **THEN** the push is refused with `unauthorized` on both `rh/.permissions` and `rh/prive/.permissions`

#### Scenario: repository admin who modifies a group
- **WHEN** etienne adds `julien` to `members` of `.org/groups/rh.yaml` and pushes
- **THEN** the push is accepted

#### Scenario: repository admin self-demotion in C1 blocks C2 `.org/` edit
- **WHEN** antoine pushes `C1` removing himself from root `.permissions` (while keeping `etienne: admin`) and `C2` modifying `.org/identities.yaml`
- **THEN** the push is refused with `unauthorized` on `.org/identities.yaml` and nothing is written upstream

#### Scenario: side policy edit cannot authorize a later commit
- **GIVEN** a feature push first adds a side `.permissions` grant and then edits the newly visible path
- **WHEN** `check_push` runs
- **THEN** both commits are refused under main policy and no grant is applied

### Requirement: Branch namespace and command cardinality
The parser MUST accept one valid head command. Absent, hidden and unauthorized branches use opaque responses. A create CAS reveals no OID or contents.

#### Scenario: tag and multi-ref push refused
- **WHEN** a client pushes a tag or sends two head commands in one request
- **THEN** the gateway returns `Code::Branch` and does not change any upstream ref

#### Scenario: hidden branch collision
- **GIVEN** a hidden branch already uses `feature/x`
- **WHEN** a caller tries to create `feature/x`
- **THEN** the fixed create refusal contains no hidden branch OID, path, identity or policy detail

### Requirement: Conditional write with an explicit expected value
Each branch write MUST use one exact `--force-with-lease` and one bounded uncached read-back. Creation expects zero. Uncertain outcomes are never accepted.

#### Scenario: upstream rewound to an ancestor during the push
- **GIVEN** the checks of claire's push on the default branch ran at X1, then the default branch is moved upstream back to X0, an ancestor of X1
- **WHEN** the gateway writes with the expected value X1
- **THEN** git aborts locally with `[rejected] … (stale info)` before uploading (or the upstream refuses the conditioned update if the rewind happened after advertisement), nothing is written, the push fails with `fetch first`, and the gateway follows X0 before answering

#### Scenario: write between the head check and the sending
- **GIVEN** the upstream advertised `<default_branch>` = X at the start of the write exchange
- **WHEN** another writer moves `<default_branch>` to X' before the gateway's update is applied
- **THEN** the upstream refuses the update expected at X, and nothing of the push is written on X'

#### Scenario: small push on a big repository
- **GIVEN** a repository of 1.2 GiB and u01 who adds a 1 KiB file on `<default_branch>`
- **WHEN** the push is written
- **THEN** the gateway downloads nothing of the repository from the upstream, and sends only the new commit, its new trees and the new file

#### Scenario: concurrent branch update
- **GIVEN** two callers pass validation against the same `feature/x` head
- **WHEN** the first CAS succeeds
- **THEN** the second CAS fails with the fixed stale response and cannot erase the first update

### Requirement: Push result read back from the upstream repository
The result MUST follow the upstream write and uncached branch read-back. Upstream text is never relayed. Positive proof wins, otherwise refusal or unknown is fixed.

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
- **GIVEN** the upstream branch contains the written commit but current main policy changes the caller's projection
- **WHEN** read-back completes
- **THEN** the push succeeds with the fixed `VIEW_DIFFERS` warning and no hidden text

