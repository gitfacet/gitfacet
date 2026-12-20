# Spec Delta

## REMOVED Requirements

### Requirement: Default branch refs only

**Reason**: Visible non-default branches are now supported under the single main policy authority.
**Migration**: Apply the branch namespace, command cardinality, visibility and write predicates in `"Branch namespace and command cardinality"`.

## MODIFIED Requirements

### Requirement: Empty commits and atomic administrative offboarding
A commit that changes no paths MUST be refused with `Code::EmptyCommit` (`empty-commit`) before any upstream write. On the configured default branch, a repository admin MAY submit one atomic offboarding commit whose changed paths are exclusively under `.org/**` and `**/.permissions`. The ACL update remains all-or-nothing and all format, history, and authorization checks still apply. Refusals MUST sanitize unreadable folder names and paths.

#### Scenario: An administrative commit cannot bypass branch policy
- **GIVEN** a repository admin removes a directory entry and its permission grants in one commit
- **WHEN** the admin pushes that commit to a non-default branch
- **THEN** the gateway returns the fixed policy-path refusal before replay and leaves every ref unchanged

#### Scenario: Empty commit in a branch update
- **WHEN** a writer submits a linear fast-forward update containing a commit identical to its parent's tree
- **THEN** the gateway refuses the entire update with `empty-commit` before any upstream write

### Requirement: Check before write
The gateway SHALL receive a push in a temporary repository created for that push, snapshot all branch heads and the current `main` policy under the repository write lock, apply every check in this capability to each new commit, and write no upstream ref before all checks pass. The result displayed by `git push` SHALL be decided from the targeted upstream branch write and uncached read-back.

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
- **GIVEN** bob pushes three commits to `feature/x` and the second changes a path not writable under the current `main` policy
- **WHEN** the gateway validates the range
- **THEN** all three are refused and no upstream branch ref changes

### Requirement: Fast-forward only
Ordinary updates MUST start from the caller facet tip. The default branch never accepts non-fast-forwards. A non-default rewrite MUST satisfy the safe predicate and exact lease.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> When an ordinary update does not start from the caller's current facet tip for its branch, a forced update is attempted without satisfying the safe non-default rewrite predicate, or the upstream refuses the conditional branch write because its expected value is no longer current, the gateway MUST refuse at once with Git's "fetch first" status and the fixed line `remote: git-acl: denied: refs/heads/<branch>: fast-forward: run git pull --rebase and push again`, without changing upstream. The configured default branch never accepts a non-fast-forward update. A non-default branch may use `--force-with-lease` only for the complete safe rewrite predicate under the current main policy.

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


### Requirement: Rights required to write
Every commit MUST pass sequential ACL checks against the branch base while rights come from the fresh `main` snapshot. Side policy edits MUST never authorize a push.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Commits `C1, C2, …, Cn` in a push MUST be authorized sequentially starting from the targeted branch's base commit Y while all identity, group and permission decisions come from the fresh default-branch policy head X. Each commit `Ci` MUST respect the effective ACL and file tree produced by the preceding commit `C_{i-1}` (with Y and its upstream paths before `C1`): role at least `write` for an ordinary file (and on its parent folder when creating), role `admin` on `D/.permissions`, and a repository admin for any file under `.org/`. A caller absent from or `NameTaken` in the `main` directory is unauthorized, with no branch-history or hidden-path leak.
>
> The effective ACL advances from `Ci` to `C_{i+1}` ONLY when `Ci` produces zero `unauthorized` refusals and its resulting permission files parse cleanly. An unauthorized commit MUST NOT advance the ACL or grant rights to subsequent commits. Authorized revocation, narrowing, folder closure (`inherit: false` excluding the caller), or repository-admin self-demotion in `C1` takes effect immediately for `C2`. Any path hidden at branch base Y or by the main snapshot X remains untouchable for the entire push, and format or directory error redaction MUST NOT leak paths hidden under either policy state. Edits to `.permissions` or `.org/**` on a non-default branch are refused as policy edits and never become authority.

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

#### Scenario: side policy edit cannot authorize a later commit
- **GIVEN** a feature push first adds a side `.permissions` grant and then edits the newly visible path
- **WHEN** `check_push` runs under `main`
- **THEN** both commits are refused under the main policy and no grant is applied

#### Scenario: repository admin who modifies a group
- **WHEN** etienne adds `julien` to `members` of `.org/groups/rh.yaml` on `main` and pushes
- **THEN** the push is accepted

#### Scenario: repository admin self-demotion in C1 blocks C2 `.org/` edit
- **WHEN** antoine pushes `C1` removing himself from root `.permissions` (while keeping `etienne: admin`) and `C2` modifying `.org/identities.yaml` on the targeted branch
- **THEN** the push is refused with `unauthorized` on `.org/identities.yaml` and nothing is written upstream

### Requirement: Push result read back from the upstream repository
The gateway MUST decide every push from one bounded uncached read-back of the targeted branch, with positive proof taking precedence and uncertainty returning the fixed unknown outcome.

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


### Requirement: Conditional write with an explicit expected value
Each branch write MUST use one exact `--force-with-lease=refs/heads/<branch>:<expected>` and one bounded uncached read-back. Creation expects zero. The expected value is the exact branch head checked under the lock, not a write-time advertisement. A non-default rewrite is permitted only under the safe predicate in this capability. Uncertain outcomes are never accepted.

#### Scenario: upstream rewound to an ancestor during the push
- **GIVEN** the checks of claire's push on `feature/x` ran at X1, then `feature/x` is moved upstream back to X0, an ancestor of X1
- **WHEN** the gateway writes with the expected value X1
- **THEN** git aborts locally with `[rejected] … (stale info)` before uploading (or the upstream refuses the conditioned update if the rewind happened after advertisement), nothing is written, the push fails with `fetch first`, and the gateway follows X0 before answering

#### Scenario: write between the head check and the sending
- **GIVEN** the upstream advertised `feature/x` = X at the start of the write exchange
- **WHEN** another writer moves `feature/x` to X' before the gateway's update is applied
- **THEN** the upstream refuses the update expected at X, and nothing of the push is written on X'

#### Scenario: small push on a big repository
- **GIVEN** a repository of 1.2 GiB and u01 who adds a 1 KiB file on `feature/x`
- **WHEN** the push is written
- **THEN** the gateway downloads nothing of the repository from the upstream, and sends only the new commit, its new trees and the new file

#### Scenario: concurrent branch update
- **GIVEN** two callers pass validation against the same `feature/x` head
- **WHEN** the first CAS succeeds
- **THEN** the second CAS fails with the fixed stale response and cannot erase the first update


### Requirement: Branch namespace and command cardinality
A receive-pack request SHALL contain exactly one valid `refs/heads/<branch>` command under the current `main` policy. Tags, non-head namespaces and multi-ref pushes MUST be refused with `Code::Branch` before any upstream write.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> A receive-pack request SHALL contain exactly one ref command named `refs/heads/<branch>` and passing Git refname rules under the current `main` policy. The configured default branch (normally `refs/heads/main`) is fast-forward-only and cannot be deleted or force-pushed. A non-default branch may be created from an existing visible facet tip with a zero expected-old lease and a non-empty linear checked range (after caller authorization and source validation under the write lock, refused with `Code::Branch` and a fixed redacted message when the upstream head snapshot already has `>= GITACL_MAX_BRANCHES` total heads, while updates and deletions remain operational at the ceiling), fast-forwarded from the caller's current facet tip, safely rewritten via `--force-with-lease` under the complete safe rewrite predicate, or deleted under a fresh exact lease by a repository `admin` or by a caller with `write`/`admin` under fresh `main` over a non-empty union of paths touched across `anchor..branch_tip`. Tags, every non-head namespace and multi-ref pushes such as `git push --all` MUST be refused with `Code::Branch` and a fixed English hint before any upstream write. Hidden-only, suspended (for the caller), absent and unauthorized branches share an opaque refusal and reveal no branch state; create-only name collisions and the post-authorization repository head ceiling are the documented fixed redacted signals and reveal no hidden branch name, OID, path, identity or policy detail.

#### Scenario: tag and multi-ref push refused
- **WHEN** a client pushes a tag, a non-`refs/heads/*` ref, or sends two head commands in one request
- **THEN** the gateway returns `Code::Branch` and does not change any upstream ref

#### Scenario: non-default reference update is checked under main
- **GIVEN** bob has a visible `feature/x` facet and the fresh `main` policy grants him write access to its changed paths
- **WHEN** bob updates exactly `refs/heads/feature/x`
- **THEN** the gateway checks the range under the current `main` policy, performs one conditional branch write, and leaves `main` unchanged

#### Scenario: non-default branch creation and deletion use safety predicates
- **GIVEN** a caller creates a branch from an existing visible facet tip or deletes an existing branch
- **WHEN** the command satisfies the source, exact-lease, visibility, authorization and complete-linear-range predicates
- **THEN** the gateway accepts the operation without changing any other branch; otherwise it returns an opaque refusal and leaves upstream unchanged

#### Scenario: branch creation at ceiling refused while updates and deletions stay operational
- **GIVEN** the upstream head snapshot already has `GITACL_MAX_BRANCHES` total heads (default `1000`)
- **WHEN** a caller attempts to create a new branch through the gateway
- **THEN** the gateway refuses creation with `Code::Branch` before any upstream write, while updates and deletions on existing visible branches remain operational

#### Scenario: hidden branch collision
- **GIVEN** a hidden branch already uses `feature/x`
- **WHEN** a caller tries to create `feature/x`
- **THEN** the fixed create refusal contains no hidden branch OID, path, identity or policy detail

