## MODIFIED Requirements

> This delta is applied to the canonical [`controle-push`](../../../../../specs/controle-push/spec.md) after `#90` [`add-local-reference-repository`](../../../../add-local-reference-repository/proposal.md) R1/R2/R3 is archived. It retains the `#90` read-back decision table, `#91` X15/X16 cases, temporary repository isolation, direct upstream CAS, and English refusal contract while extending them from `main`-only to per-branch heads `<B>`. Ordering dependency: `#90`'s archival prerequisite in [`add-local-reference-repository/tasks.md`](../../../../add-local-reference-repository/tasks.md) (task `5.0`) refreshes canonical `openspec/specs/controle-push/spec.md`'s `## Purpose` preamble (lines 7–14: direct conditional GitHub writes, `X` checked when acquiring the per-repository write lock, and shipped English refusal format/codes) and legacy French refusal lines before `#90` is archived; this multi-branch delta assumes that refresh has already landed in canonical `controle-push`.


### Requirement: main branch only
The gateway SHALL accept `refs/heads/<B>` heads under the branch rules in this delta. The default branch remains protected by the canonical main-branch invariants: it cannot be deleted or force-pushed, while ordinary updates use fast-forward and exact CAS. Tags and every non-`refs/heads/*` namespace MUST remain invisible and impossible to write. Multi-ref pushes such as `git push --all` MUST be refused with `Code::Branch`. (This intentionally supersedes canonical single-branch scenarios `new branch refused` and `existing branch of the upstream repository (16)`, while retaining `tag refused`.)

#### Scenario: default branch deletion refused
- **WHEN** any identity, including a branch-local super-admin, deletes `refs/heads/main`
- **THEN** the gateway returns `Code::Branch` and leaves `main` unchanged

#### Scenario: non-default branch update is explicit
- **WHEN** an authorized identity pushes one command to `refs/heads/feat/x`
- **THEN** the gateway evaluates that branch at its own head and does not apply `main`'s ACL state

#### Scenario: tag refused
- **WHEN** bob runs `git push origin v2`
- **THEN** the push is refused with the code `branch`

### Requirement: Check before write
The gateway SHALL receive a push in a temporary repository created for that push, apply every branch-local check in this capability to each new commit, and write no upstream ref before all checks pass. Branch creation and rewrites may fetch visible source views into isolated work, but MUST NOT borrow objects from `ReferenceRepository`. The result displayed by `git push` SHALL be decided from the upstream write and uncached branch read-back.

#### Scenario: push accepted (04)
- **GIVEN** bob has cloned and modifies `dev/choix-tech.md` then `dev/notes.md` in two commits
- **WHEN** he runs `git push origin main`
- **THEN** `git push` succeeds, the upstream repository advances by two commits on the base commit, only these two files change
- **AND** the message, author and date of each commit are kept

#### Scenario: no divergence after an accepted push (04, 07)
- **GIVEN** bob's push has just been accepted
- **WHEN** bob runs `git fetch`
- **THEN** `origin/main` is equal to his local commit, and a fresh clone by bob has the same head

### Requirement: Isolated temporary repository
The temporary repository that receives a push MUST be created for that push only, in a private folder, and deleted after accepted, refused, errored, or disconnected requests. No object MUST be shared between simultaneous push repositories. Branch creation source fetches and multi-branch replay work use additional private directories with the same cleanup guarantee.

#### Scenario: folder deleted after a refusal
- **WHEN** bob's push is refused with the code `unauthorized`
- **THEN** the temporary folder of this push no longer exists

#### Scenario: two simultaneous pushes by different people
- **GIVEN** carole and bob push at the same time on the same instance
- **WHEN** one inspects the temporary repository of bob's push during its check
- **THEN** it contains no object of `rh/direction/`, not even through a reference to another repository

### Requirement: Rights required to write
Each modified path MUST respect the permissions state of the target branch's base commit `H_B`: role at least `write` for an ordinary file, role `admin` on `D/.permissions`, and a branch-local super-admin for any file under `.org/`. A caller absent from or `NameTaken` in `B`'s directory is unauthorized for `B`, with no branch-history or hidden-path leak. A caller may be authorized on one branch and unauthorized on another.

#### Scenario: folder admin
- **WHEN** alice, `admin` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is accepted and julien has `write` on `dev/` at the next operation

#### Scenario: creation of a protected subfolder
- **WHEN** carole, `admin` on `rh/`, creates `rh/enquetes/.permissions` with `inherit: false` and `"carole": admin`
- **THEN** the push is accepted, since her role on `rh/enquetes/` is `admin` by inheritance at the base commit

#### Scenario: super-admin who modifies a group
- **WHEN** etienne adds `julien` to `members` of `.org/groups/rh.yaml` and pushes
- **THEN** the push is accepted



### Requirement: Write on the checked head
Each push is tied to one commit X of its target branch B (`reference-repository` capability, "One commit per operation"): X is the upstream head H_B checked when `POST git-receive-pack` acquires the per-repository write lock (not the earlier `GET info/refs` advertisement nor pre-lock arrival, superseding canonical `controle-push` `## Purpose` line 9). Every check MUST be computed at X, and an ordinary update's first written commit MUST have X as its only parent. The #90 `main` path remains the default-branch specialization. A non-default branch uses its own `refs/heads/<B>` lease and replay base. The gateway MUST make a single write attempt per push, never retry it, and never rebase the author's work; a rights decision MUST NOT be reused on another commit.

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
- **AND** her next push is checked at X2 and refused with the code `unauthorized`

#### Scenario X15: revocation during an in-flight push (#89/#91)
- **GIVEN** the checks for claire's push to `rh/` ran at X1, where she has `write`, and an administrator removes that right in a direct GitHub commit X2 before the conditional write
- **WHEN** the gateway writes with the expected value X1
- **THEN** GitHub refuses the write, `main` remains X2, and claire's push fails with `fetch first` without writing any of her objects
- **AND** a subsequent push is checked at X2 and fails with `unauthorized`

#### Scenario X16: branch rollback before the conditional write (#91)
- **GIVEN** the checks for claire's push ran at X1, then an administrator moves `main` back to ancestor X0 before the gateway sends the conditioned update
- **WHEN** the gateway writes with `--force-with-lease=refs/heads/main:<X1>`
- **THEN** git rejects the stale lease locally before uploading any packfile (`[rejected] … (stale info)`) when GitHub advertises X0 (or GitHub rejects the conditioned `<X1> <C>` update if the rollback happened after advertisement), `main` remains X0, and claire's push fails with `fetch first`, never `push outcome unknown`
- **AND** no object from claire's push is written

### Requirement: Push result read back from the upstream repository
After each write attempt, the gateway MUST read back the target branch head upstream, uncached, retrying for 10 s in all, and decide from it, never from a return code alone:
- Positive read-back precedence: succeeded if the head is the written commit C or descends from it (walking at most 100 commits above X).
- Pre-upload stale-lease rollback/conflict rule (#91 `server/crates/gateway/src/push.rs` `conclude`): when `git push --force-with-lease=refs/heads/<B>:<X>` (or `--force-with-lease=refs/heads/<B>:` on branch creation; `main` is the default-branch specialization) fails locally before sending any packfile with `[rejected] … (stale info)` and the read-back is non-positive (including when target branch `<B>` was rolled back to an ancestor X0 older than X, Scenario X16), the push MUST fail with `fetch first` per `"Fast-forward only"`, never `push outcome unknown`.
- Otherwise, the push is refused (`fetch first` per `"Fast-forward only"` when GitHub's `[remote rejected]` status line for `refs/heads/<B>` reports `non-fast-forward`, or code `upstream` for any other GitHub `[remote rejected]` status line refusing `refs/heads/<B>` such as a branch rule or hook) ONLY if the write failed with that status line AND the read-back provably cannot contain C (X read twice at least 1 s apart, or a descendant of X without C); any other outcome MUST fail with `push outcome unknown` carrying `git-acl: push outcome unknown: run git fetch to check whether your commit is on <B>` (naming target branch `<B>`, e.g. `main` or `feat/x`), never a refusal.

#### Scenario: push written despite a failure reported by josh (19)
- **GIVEN** the upstream applied bob's write and the write call then reported a failure or lost its answer (name kept from #89: the write no longer goes through josh-proxy)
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
- **THEN** bob's push succeeds, the gateway logs an alert and sends the fixed warning, and no josh-proxy or GitHub text is relayed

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

#### Scenario: unknown outcome on a non-default branch
- **GIVEN** bob's write to `feat/x` times out without an upstream refusal status line and read-back cannot prove `C` landed within 10 s
- **WHEN** the gateway answers
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on feat/x`, never with the code `upstream`

### Requirement: Upstream repository refusal
When GitHub's status line refuses the target branch `refs/heads/<B>` for a reason other than a moved head or stale conditional lease (such as a protected-branch or hook rule), the gateway MUST refuse the push with the code `upstream` and the fixed explanation `the upstream repository did not accept the push: try again, then contact the administrator if the failure persists` (the shipped `Code::Upstream` wording in `server/crates/acl/src/push_policy.rs`, rendered as `remote: git-acl: denied: <path>: upstream: <explanation>`), without automatic retry. If GitHub's status line refuses `refs/heads/<B>` because `<B>` moved or the `--force-with-lease` value is stale (`non-fast-forward` / `stale info`), "Fast-forward only" takes precedence (`fetch first`, subject to positive read-back precedence). Any other failed write without a GitHub status line refusing `refs/heads/<B>` (outage, timeout, or service token refused with HTTP 401/403) follows the read-back table (`push outcome unknown`, never `upstream`, matching `fix-truthful-push-outcome` #89). No partial commit MUST remain written; the refusal text is never relayed.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during a maintenance
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** `git push` fails with the code `upstream` and the fixed explanation, without the text returned by GitHub or by josh-proxy, nor the service token
- **AND** the log contains the code `upstream` and not this text

#### Scenario: service token refused by the upstream repository
- **GIVEN** GitHub answers HTTP 401 or 403 to the gateway's write (service token refused), without any status line for `main`
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** bob's `git push` fails with `remote: git-acl: push outcome unknown: run git fetch to check whether your commit is on main`, never with the code `upstream`
- **AND** the gateway logs the fixed alert, evicts the service token, and relays no upstream text

#### Scenario: write left without an answer
- **GIVEN** GitHub stops answering while bob's write is being sent
- **WHEN** the gateway decides the outcome
- **THEN** it follows "Push result read back from the upstream repository": `push outcome unknown`, never the code `upstream`

#### Scenario: write failed without a status line for main
- **GIVEN** bob's write fails with a refusal word in its output (for example `cannot lock ref`) but no GitHub status line refusing `main`
- **WHEN** the gateway decides the outcome
- **THEN** it follows the read-back table, never the code `upstream` on that word alone

### Requirement: Fast-forward only
When the author's commit does not start from the tip of its branch view at X, a forced push (`--force`) is attempted on `default_branch` or by a non-super-admin on a non-default branch (guarded non-default super-admin rewrites follow `"Guarded non-fast-forward branch update"`), or the upstream refuses the target branch write because it is no longer X, the gateway MUST refuse at once with Git's "fetch first" status: from its push advertisement when the client can see it before uploading, otherwise `ng refs/heads/<B> fetch first` with the fixed line `remote: git-acl: denied: refs/heads/<B>: fast-forward: run git pull --rebase and push again` (using the gateway's canonical `remote: git-acl: denied: <path>: <code>: <explanation>` refusal format and English `fast-forward` code from `server/crates/acl/src/push_policy.rs`), nothing from the upstream.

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

### Requirement: Format and priority of refusals
Each push refusal SHALL be written `remote: git-acl: denied: <path>: <code>: <explanation>`, one line per reason (up to 20 lines, then `git-acl: … and N more`), using the shipped English codes in `server/crates/acl/src/push_policy.rs`: `branch`, `fast-forward`, `merge`, `unauthorized`, `format`, `different-readers`, `file-too-large`, `push-too-large`, `upstream`, `rate-limit`. For `Code::Branch`, multi-branch support replaces the single-branch MVP fallback explanation in `server/crates/acl/src/push_policy.rs` with `"only a single valid refs/heads/<branch> command is accepted"` and emits the fixed zero-leak per-case `Refusal::with` explanations defined in `"Branch namespace and command cardinality"`. For the same path, the gateway MUST apply strict priority `unauthorized` > `format` > `file-too-large` > `different-readers` (per `Code::rank` in `server/crates/acl/src/push_policy.rs`): a path that the person cannot write never receives `format`; a push that contains at least one `unauthorized` refusal never receives `different-readers`. No refusal MUST reveal the existence, the name or the readers of a path, a group or a file that the person does not read (zero information leak). Decision: [ADR-002](../../../../../../docs/adr/ADR-002-controle-push.md).

#### Scenario: non-admin who pushes a broken .permissions (M13)
- **WHEN** bob, `read` on `rh/`, pushes a `rh/.permissions` with broken YAML
- **THEN** the push is refused with the single line `remote: git-acl: denied: rh/.permissions: unauthorized: write not allowed on this path`, without a `format` line

#### Scenario: forbidden path and mixed commit (M07)
- **WHEN** bob pushes a commit that modifies `dev/notes.md` (`write`) and `rh/politique-rh.md` (`read`)
- **THEN** the push is refused with a single `unauthorized` line on `rh/politique-rh.md`, never `different-readers`

#### Scenario: same answer for a hidden folder and a non-existent folder (A11, A12)
- **WHEN** bob creates `rh/direction/x.md` (hidden), then `rh/nimportequoi/x.md` (non-existent), and pushes each
- **THEN** both refusals have exactly the same code and the same explanation, except for the path

### Requirement: Conditional write with an explicit expected value
The gateway SHALL write directly to the upstream with X (target branch tip `H_B` checked when acquiring the write lock, or empty expected value on branch creation), as explicit expected value of the target branch `<B>` (`git push --force-with-lease=refs/heads/<B>:<H_B>` for updates, super-admin deletions, and guarded non-fast-forward rewrites, or `--force-with-lease=refs/heads/<B>:` for branch creation; `main` is the default-branch specialization; no `+` nor bare `--force`): `<B>` is updated only if it matches that expected state when the upstream applies the update, even if `<B>` moved or was created after the head check. The expected value MUST NOT be read from the write-time advertisement nor rely only on fast-forward. Only objects not reachable from `H_B` (or `H_S` on branch creation) SHALL be sent.

#### Scenario: upstream rewound to an ancestor during the push
- **GIVEN** the checks of claire's push on `main` (or another branch `B`) ran at X1, then `B` is moved upstream back to X0, an ancestor of X1
- **WHEN** the gateway writes with the expected value X1
- **THEN** git aborts locally with `[rejected] … (stale info)` before uploading (or the upstream refuses the conditioned update if the rewind happened after advertisement), nothing is written, the push fails with `fetch first`, and the gateway follows X0 before answering

#### Scenario: write between the head check and the sending
- **GIVEN** the upstream advertised `<B>` = X at the start of the write exchange
- **WHEN** another writer moves `<B>` to X' before the gateway's update is applied
- **THEN** the upstream refuses the update expected at X, and nothing of the push is written on X'

#### Scenario: small push on a big repository
- **GIVEN** a repository of 1.2 GiB and u01 who adds a 1 KiB file on `<B>`
- **WHEN** the push is written
- **THEN** the gateway downloads nothing of the repository from the upstream, and sends only the new commit, its new trees and the new file

## ADDED Requirements

### Requirement: Branch namespace and command cardinality
A receive-pack request SHALL contain exactly one ref command and the name MUST be `refs/heads/<B>` passing Git `check-ref-format --branch` rules and the configured length limit. Tags, non-head namespaces, and multiple commands such as `git push --all` MUST be refused with `Code::Branch` before forwarding anything upstream. Deleting `default_branch` is always `Code::Branch`. Multi-branch `Code::Branch` refusals SHALL replace the single-branch MVP explanation with `"only a single valid refs/heads/<branch> command is accepted"` as fallback and emit fixed per-case `Refusal::with` explanations: `"only valid refs/heads/<branch> names are accepted"` for tags, non-head namespaces, or invalid/overlong branch names; `"only one branch command per push is accepted"` for multiple ref commands; `"the default branch cannot be deleted"` for `default_branch` deletion; `"orphan history without a common ancestor is not accepted"` for orphan roots or ancestorless rewrites; `"source branch is ambiguous"` for ambiguous branch-creation sources; and `"branch limit reached"` at `GITACL_MAX_BRANCHES`.

#### Scenario: tag and multi-ref push refused
- **WHEN** a client pushes a tag or sends two head commands in one request
- **THEN** the gateway returns `Code::Branch` and does not change any upstream ref

### Requirement: Branch-local authorization and update CAS
For an update of branch `B`, the gateway SHALL evaluate identity, directory, groups, permissions, and history at `H_B`, the current upstream tip of `B`. A normal update MUST have `cmd.old == V_B`, where `V_B` is the caller's advertised view tip at `H_B`, and MUST be written with `--force-with-lease=refs/heads/<B>:<H_B>` without `+` or bare `--force`. Independent branches MUST queue on the #90 per-repository lock without sharing a false lease conflict.

#### Scenario: independent branch writes
- **GIVEN** `main` and `feat/x` are both visible and two authorized writers push concurrently
- **WHEN** each branch still equals its own expected `H_B`
- **THEN** both writes are checked and conditionally written without a cross-branch `fetch first`

### Requirement: Branch creation from a visible current tip
A branch creation (`cmd.old == ZERO_ID`, `cmd.new != ZERO_ID`) SHALL enforce the per-caller hourly creation limit `GITACL_BRANCH_CREATES_PER_HOUR` (default `10` creations per `(RepoKey, issuer, external_subject)` per rolling hour, inactive in `dev` unless explicitly set, refusing excess attempts with `Code::RateLimit` `too many branch creations, retry later`) and check under the per-repository `write_lock` that `snapshot.heads.len() < GITACL_MAX_BRANCHES` (refusing creation at or above `GITACL_MAX_BRANCHES` with `Code::Branch` `branch limit reached` while keeping reads, existing-branch updates, and super-admin deletions operational). It SHALL use a visible source view `V_S` and branch-local ACL at `H_S`. Exact-tip zero-commit creation (`cmd.new == V_S`) is allowed only when `may_write_somewhere` is true, resolves the unfiltered upstream head `H_S` via the source tie-breaker, and writes `H_S` (never `V_S`) upstream. A non-empty creation MUST be a linear chain whose first parent equals the current advertised `V_S`, never a strict ancestor, and whose commits pass `check_push` and retain a valid directory with at least one super-admin, replayed onto `H_S` to produce `C`. Both creation forms MUST use create-only `--force-with-lease=refs/heads/<B>:`, and bounded uncached read-back MUST confirm `H_S` (or a descendant) for zero-commit creation and `C` (or a descendant) for N-commit creation. Orphan roots, merges, ambiguous source branches, invalid names, hidden namespaces, and stale source tips are refused with the codes specified by the design.

#### Scenario: stale source tip refused
- **GIVEN** a caller's new chain starts at an ancestor strictly below a visible `V_S`
- **WHEN** the caller creates branch `feat/x`
- **THEN** the gateway returns `Code::FastForward` and never creates the branch

#### Scenario: branch ceiling blocks creation without locking out updates or deletions
- **GIVEN** the repository currently has `GITACL_MAX_BRANCHES` (200) heads in `BranchSnapshot`
- **WHEN** a writer attempts to create branch `feat/overflow`, an authorized writer pushes an update to `feat/existing`, and a branch-local super-admin deletes `feat/old`
- **THEN** `feat/overflow` is refused with `Code::Branch` (`remote: git-acl: denied: refs/heads/feat/overflow: branch: branch limit reached`), while reads, the existing-branch update, and the super-admin deletion proceed normally

#### Scenario: per-caller branch creation rate limit
- **GIVEN** `GITACL_BRANCH_CREATES_PER_HOUR` is set to 10 for OIDC callers (or explicitly configured)
- **WHEN** an authenticated writer attempts an 11th branch creation in the same rolling hour
- **THEN** the gateway refuses the creation with `Code::RateLimit` (`too many branch creations, retry later`) before writing upstream

### Requirement: Branch deletion by branch-local super-admin
Deleting `default_branch` is always refused with `Code::Branch`. For any healthy non-default branch `B`, if `B` does not exist in `BranchSnapshot` or the caller is not a super-admin resolved at `H_B` (including writers, folder-admins, and users absent from or `NameTaken` in `B`'s directory), the gateway MUST return one indistinguishable `Code::Unauthorized` refusal so absent, hidden, and unauthorized healthy branches produce the exact same response. Only after confirming that `B` exists at `H_B` and the caller is a super-admin at `H_B` SHALL the gateway verify `cmd.old == V_B` (`Code::FastForward` on mismatch). The upstream write MUST be `--force-with-lease=refs/heads/<B>:<H_B> :refs/heads/<B>`. A bounded uncached all-head read-back MUST prove the ref is absent before local pruning. An inconclusive read-back follows #83 `push outcome unknown` naming `<B>`. Two bounded residual side channels remain due to branch-local rule loading: an existing non-default branch with deterministically invalid rules (`RulesError::Invalid`) yields generic HTTP `503` rather than `Code::Unauthorized` (alongside transient `503`/`502`), and resolving uncached existing branches has a different timing class than an immediate absent-branch lookup; hidden OIDs, paths, permission files, and directory members are never disclosed.

#### Scenario: deleting nonexistent, hidden, and unauthorized branches is indistinguishable
- **GIVEN** `feat/nonexistent` does not exist, and healthy branches `feat/secret` (without alice) and `feat/team` (granting alice `write` but not super-admin) both have valid permission rules
- **WHEN** alice attempts to delete each branch (`cmd.new == ZERO_ID`) with any `cmd.old`
- **THEN** all three attempts return the exact same `Code::Unauthorized` line (`remote: git-acl: denied: refs/heads/<target>: unauthorized: write not allowed on this path`) without leaking branch existence, OIDs, paths, or history

### Requirement: Guarded non-fast-forward branch update
A non-fast-forward update SHALL be refused on `default_branch` for every identity and on non-default branches for non-super-admins. A branch-local super-admin may rewrite a non-default branch only after advertisement CAS, exact upstream lease (`--force-with-lease=refs/heads/<B>:<H_B>`), nearest upstream anchor `M` replay (`tip = M` when resetting backwards with zero new commits; orphan histories refused `Code::Branch`), ACL/format/file-size/different-reader/super-admin-retention validation, merge refusal, and history-cutoff checks. A filtered view cannot rewrite hidden commits before its promotion boundary. The read-back table SHALL distinguish positive tip/descendant (`Accepted`), `g == H_B` read twice at least 1 s apart with an explicit upstream refusal status line (`Refused`, classified via `classify_upstream_failure`, or `push outcome unknown` when no explicit refusal status line was received), moved upstream (`Observed::Moved` and `fetch first`), and pre-upload `[rejected] (stale info)` without positive read-back (`fetch first`), using the bounded `relate` shallow date rule from the design.

### Requirement: Multi-branch write admission
The pre-body `may_write_somewhere` check SHALL inspect `last_branches` and cached rules for every known branch, admitting past `NO_WRITE_BODY_CAP` (`4 MiB`) unless `last_branches` is known, every branch has valid cached rules, and the caller has no write rights on any branch. A caller with write rights only on a feature branch MUST therefore not be capped at `NO_WRITE_BODY_CAP` when `main` is read-only; final target-branch authorization remains branch-local after the isolated pack is parsed. When `may_write_somewhere` returns `false` and an incoming push exceeds `4 MiB` before command parsing, the pre-body `403` refusal intentionally names `refs/heads/<default_branch>` (`remote: git-acl: denied: refs/heads/<default_branch>: unauthorized: write not allowed on this path`); pushes `<= 4 MiB` always proceed to command parsing and report branch-local per-path refusals.
