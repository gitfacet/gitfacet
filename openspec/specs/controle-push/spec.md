# controle-push — specification

> **Canonical specification** (source of truth). Reconciled on December 14, 2026 with the delivered push-control, readiness, keepalive, load and local reference repository changes.

## Purpose

Define the checks that the git-acl gateway applies to a `git push` before any write into the upstream repository. The gateway receives and validates the push, rebuilds an accepted commit from the local reference repository, then writes directly to GitHub with one conditional update of the configured default branch `refs/heads/<default_branch>` (by default `main`). Only that branch is served and writable. FacetEngine is an in-process projection component and never receives a client push option or upstream write. The gateway therefore owns the write decision, the conditional update and the read-back outcome.

Terms: the "pack" of a push is the compressed set of objects that `git` sends. The "upstream repository" is the GitHub repository that is authoritative. The "base commit" is the head of the configured default branch checked upstream when `POST git-receive-pack` acquires the per-repository write lock; all checks and the replay base of the push are computed on this commit (`reference-repository` and `resolution-droits` capabilities). A "modified path" is a file added, modified or deleted by a commit compared to its parent; a rename counts as a deletion plus an addition, except for the requirement "Commit made only of moves". An "exact rename" is a file whose path changes without its content changing in the same commit (`git mv` without modification). "Fast-forward": the new commit extends the current head without rewriting it. A "merge commit" has several parents. A "symbolic link" is a file that points to another path; a "submodule" is a Git repository included in another one. Two names "differ only by case" when only upper and lower case change (`Direction` and `direction`); they "differ only by Unicode form" when the same accented character is encoded in two ways (`é` as a single character, or `e` followed by an accent). On a workstation that does not distinguish case (macOS and Windows by default) or that unifies encodings, these two names designate the same file.

Size units, those of GitHub's documentation: 1 MiB (mebibyte) = 1,048,576 bytes; 1 GiB (gibibyte) = 1,024 MiB = 1,073,741,824 bytes. The size limits on the repository content are GitHub's, neither stricter nor wider (decision D26 of `design.md`); the only limit of our own is 64 KiB per permission file (`format-permissions` capability, D27).

Refusal format, one line per reason, at most 20 lines then `… and N more`: `remote: git-acl: denied: <path>: <code>: <explanation>`. For the codes `branch` and `push-too-large`, `<path>` is the name of the pushed reference. The codes are `branch`, `fast-forward`, `merge`, `unauthorized`, `format`, `different-readers`, `file-too-large`, `push-too-large`, `upstream`, `rate-limit`, and `empty-commit`, matching `server/crates/acl/src/push_policy.rs`. Reference set: the one in `tests/e2e/SCENARIOS.md`, section 2, with repository admins `antoine` and `etienne`, built-in `@all`, groups `dev`, `rh`, `rh-directors`, and `managers`, and the folders `company-brain/`, `dev/`, `rh/`, `rh/direction/` closed, `rh/archives/confidentiel/` closed, `users/<name>/`, and `juridique/`, as also described in the `resolution-droits` capability.

## Requirements

### Requirement: Empty commits and atomic administrative offboarding
A commit that changes no paths MUST be refused with `Code::EmptyCommit` (`empty-commit`) before any upstream write. A repository admin MAY submit one atomic offboarding commit whose changed paths are exclusively under `.org/**` and `**/.permissions`; the ACL update remains all-or-nothing and all format, history, and authorization checks still apply. Refusals MUST sanitize unreadable folder names and paths.

### Requirement: Check before write
The gateway SHALL receive a push in a temporary repository created for that push, apply every check in this capability to each new commit, and write no upstream ref before all checks pass. The result displayed by `git push` SHALL be decided from the upstream write and uncached default-branch read-back.

#### Scenario: push accepted (04)
- **GIVEN** bob has cloned and modifies `dev/choix-tech.md` then `dev/notes.md` in two commits
- **WHEN** he runs `git push origin main`
- **THEN** `git push` succeeds, the upstream repository advances by two commits on the base commit, only these two files change
- **AND** the message and dates of each commit are kept, with bob as author and committer

#### Scenario: no divergence after an accepted push (04, 07)
- **GIVEN** bob's push has just been accepted
- **WHEN** bob runs `git fetch`
- **THEN** `origin/main` is equal to his local commit, and a fresh clone by bob has the same head

### Requirement: Isolated temporary repository
The temporary repository that receives a push MUST be created for that push only, in a private folder, and deleted after accepted, refused, errored, or disconnected requests. No object MUST be shared between simultaneous push repositories.

#### Scenario: folder deleted after a refusal
- **WHEN** bob's push is refused with the code `unauthorized`
- **THEN** the temporary folder of this push no longer exists

#### Scenario: two simultaneous pushes by different people
- **GIVEN** carole and bob push at the same time on the same instance
- **WHEN** one inspects the temporary repository of bob's push during its check
- **THEN** it contains no object of `rh/direction/`, not even through a reference to another repository

### Requirement: Push options refused
The gateway MUST NOT advertise to the client support for push options (`git push -o …`), and a push that carries some MUST be refused entirely, without writing anything into the upstream repository. It MUST NOT pass push options to any Git helper. `-o force` and `-o base=…` are refused before projection and cannot alter native refs.

#### Scenario: push forced by an option (18)
- **GIVEN** a hidden commit was added on `main` after bob's last `git pull`
- **WHEN** bob runs `git push -o force origin main` with an authorized commit
- **THEN** `git push` fails (`the receiving end does not support push options`) without sending anything
- **AND** the upstream repository has not changed and the hidden commit stays in the history of `main`

#### Scenario: client that sends options without advertisement
- **WHEN** a modified client sends the option list `force` although the gateway did not advertise it
- **THEN** the gateway ends the push without writing anything, and FacetEngine receives no option

### Requirement: Write on the checked head
Each push is tied to one commit X of the configured default branch (`reference-repository` capability, "One commit per operation"): X is the upstream head checked when `POST git-receive-pack` acquires the per-repository write lock (not the earlier `GET info/refs` advertisement nor pre-lock arrival). Every check MUST be computed at X, and an ordinary update's first written commit MUST have X as its only parent. The gateway MUST make a single write attempt per push, never retry it, and never rebase the author's work; a rights decision MUST NOT be reused on another commit.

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

### Requirement: All or nothing
If a single check fails on a single commit of the push, the gateway MUST refuse the whole push and write no commit into the upstream repository. The refusal SHALL list all the reasons found, in the format of this capability, according to the requirement "A single reason per path".

#### Scenario: one faulty commit among three
- **GIVEN** claire pushes three commits; only the second one modifies `dev/choix-tech.md`, where she only has `read`
- **WHEN** she runs `git push`
- **THEN** the push is refused with `remote: git-acl: denied: dev/choix-tech.md: unauthorized: write not allowed on this path`
- **AND** the upstream repository has received none of the three commits

### Requirement: A single reason per path
For each pushed path, the gateway SHALL report at most one reason: the first that applies in this order, `unauthorized` (requirements "Rights required to write", "Paths close to…" and "Case variants…"), then `format` for a reserved name (`format-permissions` capability), then the other checks. The same-readers check MUST only be performed, and its reason returned, if the push contains no `unauthorized` refusal.

#### Scenario: case variant of .permissions in a writable folder
- **GIVEN** `dev/.permissions` exists and alice is `admin` on `dev/`
- **WHEN** alice pushes `dev/.Permissions`
- **THEN** the push is refused with a single line: `remote: git-acl: denied: dev/.Permissions: format: reserved name, only lowercase .permissions is accepted`

#### Scenario: case variant of .permissions in a hidden folder
- **WHEN** claire, who does not see `rh/direction/`, pushes `rh/direction/.Permissions`
- **THEN** the push is refused with a single line, with the code `unauthorized`

### Requirement: Default branch refs only
The gateway SHALL accept exactly one update command for `refs/heads/<default_branch>` (by default `refs/heads/main`). The default branch is fast-forward-only and cannot be deleted or force-pushed. Tags, every other branch, every non-head namespace, branch creation, branch deletion, and multi-ref pushes MUST be refused with `Code::Branch` and a fixed English hint to rebase onto the default branch.

#### Scenario: non-default reference, creation and deletion refused
- **WHEN** an identity updates, creates, or deletes any `refs/heads/<other>` reference
- **THEN** the gateway returns `Code::Branch`, leaves upstream unchanged, and reveals no branch state

#### Scenario: tag refused
- **WHEN** bob runs `git push origin v2`
- **THEN** the push is refused with the code `branch`

### Requirement: Fast-forward only
When the author's commit does not start from the tip of its default-branch view at X, a forced push is attempted, or the upstream refuses the default-branch write because it is no longer X, the gateway MUST refuse at once with Git's "fetch first" status and the fixed line `remote: git-acl: denied: refs/heads/<default_branch>: fast-forward: run git pull --rebase and push again`, without changing the upstream.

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

### Requirement: Fast-forward pushes from shallow clones
A `git-receive-pack` request carrying one or more validated `shallow <oid>` pkt-lines (such as a push from `git clone --depth=1`) SHALL be accepted ONLY for a strict fast-forward update on an existing visible branch:
- the caller's view MUST exist at X (`base` is present), `cmd.old` MUST equal that view tip V, and the update MUST NOT be a rewrite, deletion, or branch creation;
- the pushed commits in `(V, cmd.new]` MUST form a non-empty strict linear single-parent chain grounded at V (`commits[0]` has exact single parent V, each `commits[i]` has exact single parent `commits[i-1]`, and `commits.last()` equals `cmd.new`), with complete object closure over `V..cmd.new`;
- no pushed commit OID in `(V, cmd.new]` MUST appear in the client's `shallow` list.

Stale or unreachable historical OIDs left in `.git/shallow` outside `(V, cmd.new]` (for example from before an upstream history rewrite) MUST NOT cause an otherwise valid fast-forward push to be refused. Malformed `shallow` lines MUST be refused as unreadable pkt-lines. Any shallow push that fails the invariants above (empty/absent base, branch creation, non-fast-forward or rewrite, ungrounded or missing-parent chain, or a pushed commit listed as `shallow`) MUST be refused with `Code::FastForward` (`fast-forward`), without modifying upstream; merge commits continue to return `Code::Merge`.

#### Scenario: shallow clone fast-forward push accepted
- **GIVEN** bob ran `git clone --depth=1` and commits one or more linear changes on top of his view tip V
- **WHEN** he runs `git push origin main`
- **THEN** the push is accepted, upstream advances with the replayed commits, and a fresh clone sees the changes

#### Scenario: stale shallow clone refused then rebased
- **GIVEN** bob's `--depth=1` clone is behind his current view because another visible commit landed upstream
- **WHEN** bob pushes without rebasing, or attempts a shallow force push
- **THEN** the push is refused with `fast-forward` (`fetch first`) and upstream is unchanged
- **AND** after `git pull --rebase`, his next `git push` succeeds even if `.git/shallow` still contains an unreachable historical OID

#### Scenario: forged shallow boundary on pushed commit refused
- **GIVEN** a client sends a valid fast-forward pack for commit C1 on top of V, accompanied by a `shallow <C1>` pkt-line
- **WHEN** the gateway validates the push
- **THEN** the push is refused with `fast-forward` and upstream is unchanged

### Requirement: Linear history
Each new commit MUST have exactly one parent. A merge commit MUST be refused with the code `merge` and the explanation `redo your work with git pull --rebase`, because a merge can reveal content prior to a grant (`vue-filtree` capability).

#### Scenario: git pull without rebase then push
- **GIVEN** bob ran `git pull` without `--rebase`, which created a merge commit
- **WHEN** he runs `git push`
- **THEN** the push is refused with the code `merge`

### Requirement: Rights required to write
Commits `C1, C2, …, Cn` in a push MUST be authorized sequentially starting from the default branch's base commit X: each commit `Ci` MUST respect the effective ACL and file tree produced by the preceding commit `C_{i-1}` (with X and its upstream paths before `C1`): role at least `write` for an ordinary file (and on its parent folder when creating), role `admin` on `D/.permissions`, and a repository admin for any file under `.org/`. A caller absent from or `NameTaken` in the default branch directory is unauthorized, with no branch-history or hidden-path leak.

The effective ACL advances from `Ci` to `C_{i+1}` ONLY when `Ci` produces zero `unauthorized` refusals and its resulting permission files parse cleanly:
- an unauthorized commit (such as an attempted self-elevation in `C1`) MUST NOT advance the ACL or grant rights to subsequent commits (M11);
- an authorized revocation, narrowing, folder closure (`inherit: false` excluding the caller), or repository-admin self-demotion in `C1` takes effect immediately for `C2`;
- any path hidden at base commit X remains untouchable (`unauthorized`) for the entire push (even if an earlier commit edits `.org/groups/`), in addition to paths hidden under `Ci`'s effective ACL, and format or directory error redaction MUST NOT leak paths hidden under either X or `Ci`'s pre-commit ACL.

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

### Requirement: Single refusal for unauthorized writes
Any unauthorized write MUST be refused with the code `unauthorized` and the explanation `write not allowed on this path`, identical whatever the role held (`none`, `read`, `write`), whether the path exists or not, and whatever the file (ordinary, `.permissions`, `.org/`). It MUST NOT be silently ignored. This code and this message say neither the role nor whether the path exists (limit: requirement "Hidden name guessable by whoever writes in the folder").

#### Scenario: write into a hidden folder (05)
- **GIVEN** bob does not see `rh/direction/`
- **WHEN** he creates `rh/direction/x.md` in his clone and pushes
- **THEN** the push is refused with `remote: git-acl: denied: rh/direction/x.md: unauthorized: write not allowed on this path`
- **AND** the upstream repository is not modified and his clone does not diverge

#### Scenario: same answer for a folder that does not exist
- **WHEN** bob, `read` on `rh/`, creates `rh/nimportequoi/x.md` and pushes
- **THEN** the push is refused with exactly the same line, except for the path: `remote: git-acl: denied: rh/nimportequoi/x.md: unauthorized: write not allowed on this path`

#### Scenario: reader who modifies
- **WHEN** julien, `read` on `rh/`, pushes a modification of `rh/politique-rh.md`
- **THEN** the push is refused with the code `unauthorized`

#### Scenario: write member who changes the permissions
- **WHEN** bob, `write` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is refused with `remote: git-acl: denied: dev/.permissions: unauthorized: write not allowed on this path`

#### Scenario: non-repository-admin who modifies .org
- **WHEN** carole adds `julien` to `.org/groups/rh.yaml`, or alice creates `.org/groups/plateforme.yaml`, and pushes
- **THEN** the push is refused with the code `unauthorized`

#### Scenario: modification of a readable file and of an invisible file
- **GIVEN** the variant without `@all` at the root: `prestataire` writes `company-brain/` and does not see `.org/`
- **WHEN** they push a commit that modifies `company-brain/SKILL.md` and `.org/users.yaml` (existing file, absent from their view)
- **THEN** the whole push is refused, with a `unauthorized` line for each of the two paths
- **AND** nothing is written into the upstream repository

### Requirement: Hidden name guessable by whoever writes in the folder
The product MUST NOT promise that a refusal never reveals the existence of a hidden name: a person who has the right to write in a folder can test whether a hidden name exists in that folder, since pushing to a free name is accepted and pushing to a hidden name is refused. They can do so without writing anything, by adding to the same push a path that is certain to be refused. This is inherent to the checking of writes; the documentation SHALL say so.

#### Scenario: claire tests a name in rh/
- **GIVEN** claire has `write` on `rh/` and does not see `rh/direction/`
- **WHEN** she pushes `rh/direction/x.md`, then `rh/zzz/x.md`
- **THEN** the first push is refused with the code `unauthorized` and the second is accepted: claire knows that `rh/direction` exists and is closed to her

#### Scenario: test without writing anything
- **GIVEN** claire only has `read` on `dev/`
- **WHEN** she pushes a commit that modifies `dev/x.md` and creates `rh/zzz/x.md`, then another that modifies `dev/x.md` and creates `rh/direction/x.md`
- **THEN** both pushes are refused and nothing is written
- **AND** the first refusal has only one line (`dev/x.md`), the second has two

### Requirement: Paths close to a repository path refused
A pushed path MUST be refused with the code `unauthorized` and the single explanation for unauthorized writes if it or one of its parent folders is equal to a path of the upstream repository that the person cannot read, or if it contains such a path. the legacy runtime could accept a file with the name of a hidden folder and overwrite that folder (scenario 17).

#### Scenario: file with the name of a hidden folder (17)
- **GIVEN** claire has `write` on `rh/` and does not see `rh/direction/`
- **WHEN** she pushes a file named `rh/direction`
- **THEN** the push is refused with `remote: git-acl: denied: rh/direction: unauthorized: write not allowed on this path`
- **AND** `rh/direction/` and its content stay intact in the upstream repository

### Requirement: Case variants of an existing path refused
A pushed path MUST be refused with the code `unauthorized` and the single explanation for unauthorized writes if it or one of its parent folders differs from a path of the upstream repository, readable or not, only by case or Unicode form. This rule does not target a file name that differs from `.permissions` only by case: it is refused with the code `format` (`format-permissions` capability, requirement "A single reason per path").

#### Scenario: case variant of a hidden folder (17)
- **WHEN** claire pushes `rh/Direction/plan.md`
- **THEN** the push is refused with the same `unauthorized` explanation, since the parent folder `rh/Direction` differs from `rh/direction` only by case

#### Scenario: case variant of a readable file
- **GIVEN** `rh/politique-rh.md` exists and claire has `write` on `rh/`
- **WHEN** claire pushes `rh/Politique-RH.md`
- **THEN** the push is refused with the code `unauthorized`

### Requirement: Ambiguous names, symbolic links and submodules refused
Two paths of the same push that differ only by case or Unicode form MUST be refused with the code `format` and the explanation `ambiguous name`. Submodules (the `.gitmodules` file included) MUST be refused everywhere with the code `format` and the explanation `symlinks and submodules are not allowed`. Symbolic links MUST be refused the same way unless the root `.permissions` says `symlinks: intra-facet` (next requirement). the legacy runtime forwarded a symbolic link as is and silently ignores the entry of a submodule (scenario 17).

#### Scenario: two names that differ only by case
- **WHEN** bob pushes in the same push `dev/Notes.md` and `dev/notes.md`, absent from the upstream repository
- **THEN** the push is refused with the code `format` and the explanation `ambiguous name`

#### Scenario: symbolic link refused (17)
- **WHEN** bob pushes `dev/lien` which points to `../rh/direction/grille-salaires.md`
- **THEN** the push is refused with the code `format` and the explanation `symlinks and submodules are not allowed`

#### Scenario: submodule refused (17)
- **WHEN** bob pushes a `.gitmodules` and a submodule entry `dev/sm`
- **THEN** the push is refused with the code `format` for each of the two paths, and nothing is written

### Requirement: Opt-in intra-facet symbolic links
When the root `.permissions` of the tree a commit produces says `symlinks: intra-facet` (on a branch other than `main`: when both `main` and that branch say so), the gateway MUST accept a pushed symbolic link only if its target is a relative, non-empty UTF-8 path of at most 4096 bytes, without control character or `.git` component (in any case), that stays inside the repository and leads, through at most 8 links and without a cycle, to a regular file, or leads directly to an accepted folder. No hop may be `.org`, a path under `.org/`, a `.permissions`, a `.gitfacet/ci.yaml`, `.github/workflows` or a path under it, in any case or Unicode form. Every reader of the link MUST be a reader of every hop. All other links MUST be refused with the code `format`. A target that is missing, hidden from the pusher, a folder that is not accepted, a submodule, part of a cycle, too many links away or readable by fewer people MUST get one single explanation (ADR-029).

A folder is accepted as a target only when the link names it directly, not through another link; when it is not empty and holds, at any depth, nothing but regular files, none of which is a `.permissions`, a `.gitfacet/ci.yaml` or a GitHub workflow file, in any case or Unicode form; when no `.permissions` of the rules in force governs the folder itself or a path below it; and when the readers of the link are exactly the readers of the folder.

A commit that breaks a link the pusher can see, by moving or deleting a hop, by narrowing its readers or by making a linked folder no longer acceptable, MUST be refused with the code `format` until that link is updated or removed. A broken link the pusher cannot see MUST NOT be mentioned: the push goes through and the link leaves every facet. Changing, replacing or deleting a link that is masked for the pusher MUST be refused with the code `unauthorized`, in a push as in the merge of a pull request. A pusher whose facet shows a link MUST be able to change it, even when other readers of its folder do not see it.

#### Scenario: link to a sibling file accepted
- **GIVEN** the root `.permissions` says `symlinks: intra-facet` and bob has `write` on `dev/`
- **WHEN** bob pushes `dev/link` which points to `stack.md`
- **THEN** the push is accepted and the upstream repository holds `dev/link` with mode `120000` and the same target bytes

#### Scenario: hidden and missing targets get the same answer
- **WHEN** bob pushes `dev/link` which points to `../rh/direction/grille-salaires.md`, then to `../rh/direction/none.md`
- **THEN** both pushes are refused with the code `format` and the same explanation, which names neither target

#### Scenario: target moved while a visible link points to it
- **WHEN** bob deletes `dev/stack.md` and leaves `dev/link`
- **THEN** the push is refused with the code `format` and an explanation that names `dev/link`

#### Scenario: link to a folder of the same readers accepted
- **GIVEN** the root `.permissions` says `symlinks: intra-facet`, and `.agents/skills/openspec/` holds only regular files and no `.permissions`
- **WHEN** antoine pushes `.claude/skills/openspec` which points to `../../.agents/skills/openspec`, with the same readers on both sides
- **THEN** the push is accepted and the upstream repository holds the link with mode `120000` and the same target bytes

#### Scenario: folder with a restricted subfolder
- **GIVEN** bob reads `rh/` but not `rh/direction/`
- **WHEN** bob pushes `dev/link` which points to `../rh`
- **THEN** the push is refused with the code `format` and the explanation given for a missing target, which does not mention `rh/direction`

#### Scenario: rules added below a linked folder
- **GIVEN** `dev/link` points to `docs`, which alice administers
- **WHEN** alice pushes `dev/docs/private/.permissions` and leaves `dev/link`
- **THEN** the push is refused with the code `format` on that file and an explanation that names `dev/link`

### Requirement: GitHub workflow paths are repository-governed
The gateway MUST treat `.github/workflows` and every descendant, after case-folding and Unicode
normalization, as repository-governed paths. Creating, modifying, deleting, or renaming one of
these paths MUST require `current_acl.is_admin(user)`. A folder-level administrator is insufficient.
Unauthorized callers MUST receive only `Code::Unauthorized`, with the same refusal whether the
path exists, is hidden, shadowed by a file, or is new. Repository super-admins remain subject to
all normal checks, including path collisions, file size, symlink and submodule rejection,
different-readers, and format validation. `.github` files outside the workflow subtree retain
their ordinary ACL behavior.

Blocking `.github/workflows/**` prevents direct workflow injection by non-super-admins. It does
**not** close the residual upstream-CI execution risk (tracked in the external scenario register as
RIS-35) if a non-admin writer can modify a script, configuration, or manifest that an existing
workflow executes. That risk is mitigated separately with opt-in path-based merge protections and
isolated runners under ADR-026.

#### Scenario: non-admin workflow changes refused
- **WHEN** a caller with `write` on `.github/` creates, modifies, deletes, or renames a workflow
  path
- **THEN** every workflow-side path is refused with `Code::Unauthorized`

#### Scenario: repository admin workflow change keeps normal checks
- **WHEN** a repository super-admin changes `.github/workflows/ci.yml`
- **THEN** authorization succeeds, but ordinary collision, size, format, symlink, submodule, and
  reader checks still apply

### Requirement: Validation of modified permission files
Any permission file created or modified MUST respect the `format-permissions` capability in the state produced by its commit; otherwise refusal with the code `format`. `.org/users.yaml` MUST NOT be deleted.

#### Scenario: file in the full v2 format refused
- **WHEN** carole pushes a `rh/.permissions` that contains `files:`
- **THEN** the push is refused with the code `format` (`format-permissions` capability)

#### Scenario: deleting the directory is refused
- **WHEN** etienne pushes the deletion of `.org/users.yaml`
- **THEN** the push is refused with the code `format` and the explanation `.org/users.yaml is required`

### Requirement: Same readers for all the paths of a commit
The paths modified by the same commit MUST have the same readers in the sense of the `resolution-droits` capability, computed in the permissions state produced by that commit; otherwise refusal with the code `different-readers` and the explanation `split this commit by folder; to move a file, rename it alone (git mv) then edit it in a following commit`. Only exception: the requirement "Commit made only of moves". This check protects the commit message.

#### Scenario: open folder and personal folder in the same commit
- **GIVEN** `dev/` has the readers (true, {}) and `users/alice/` (false, {alice, antoine, etienne})
- **WHEN** etienne pushes a commit that modifies `dev/notes.md` and `users/alice/notes.md`
- **THEN** the push is refused with the code `different-readers`, even for a repository admin

#### Scenario: HR policy and salary grid in the same commit
- **GIVEN** `rh/` has the readers (true, {}) and `rh/direction/` (false, {antoine, carole, etienne})
- **WHEN** carole pushes a commit that modifies `rh/politique-rh.md` and `rh/direction/grille-salaires.md`
- **THEN** the push is refused with `remote: git-acl: denied: rh/direction/grille-salaires.md: different-readers: split this commit by folder; to move a file, rename it alone (git mv) then edit it in a following commit`
- **AND** the same work pushed in two commits, one per folder, is accepted

#### Scenario: move with modification into a closed folder
- **WHEN** carole moves `rh/notes-direction.md` to `rh/direction/notes.md` and modifies its content in the same commit, then pushes
- **THEN** the push is refused with the code `different-readers` and the explanation that says to rename first, alone, then modify in a following commit
- **AND** a first commit that only does `git mv rh/notes-direction.md rh/direction/notes.md`, followed by a second one that modifies `rh/direction/notes.md`, is accepted (requirement "Commit made only of moves")

#### Scenario: folders with the same readers
- **WHEN** etienne pushes a commit that modifies `dev/choix-tech.md` and `rh/politique-rh.md`
- **THEN** the push is accepted, since both paths have the readers (true, {})

#### Scenario: closing a folder and another change in the same commit
- **WHEN** carole pushes a commit that creates `rh/enquetes/.permissions` (`inherit: false`, `"carole": admin`) and modifies `rh/politique-rh.md`
- **THEN** the push is refused with the code `different-readers`, since in the state produced by this commit `rh/enquetes/` has the readers (false, {antoine, carole, etienne})

### Requirement: Different-readers reason without leak
The `different-readers` reason MUST only be returned for a push without any `unauthorized` refusal (requirement "A single reason per path"): each modified path is then a path that the person can write, and therefore read, under the push's effective permissions. The line SHALL cite the first modified path of the commit in byte order, and it alone. Otherwise, mixing a free path and a hidden path would give an answer different from that of a mix of two free paths.

#### Scenario: hidden path or free path mixed with a writable path
- **GIVEN** bob reads `rh/` without writing it, writes `dev/` and does not see `rh/direction/`
- **WHEN** he pushes a commit that modifies `dev/a.md` and creates `rh/direction/x.md`, then a commit that modifies `dev/a.md` and creates `rh/zzz/x.md`
- **THEN** both pushes are refused with a single line, `unauthorized`, on the path under `rh/`, without a `different-readers` line
- **AND** bob cannot deduce from it that `rh/direction/` exists

### Requirement: Commit made only of moves
A commit whose changes are all exact renames (detection described in `openspec/changes/mvp-phase-1/design.md`, section 7) SHALL pass the same-readers check if all its destinations have the same readers among themselves and if, for each rename from P to Q, the readers of Q are included in those of P (`resolution-droits` capability), in the state produced by that commit. Otherwise this check MUST apply as for any commit. The other checks, including the rights required on P and on Q, remain unchanged.

#### Scenario: file moved into a closed folder by a rename alone (21)
- **GIVEN** carole has `write` on `rh/` and `admin` on `rh/direction/`
- **WHEN** she pushes a commit that only does `git mv rh/notes-direction.md rh/direction/notes.md`
- **THEN** the push is accepted, since (false, {antoine, carole, etienne}) is included in (true, {})
- **AND** for julien, who reads `rh/` without reading `rh/direction/`, this commit is absent from the view, and so are the old versions of `rh/notes-direction.md` (`vue-filtree` capability)

#### Scenario: whole folder moved by a rename alone
- **WHEN** carole pushes a commit that only does `git mv rh/projet-x rh/direction/projet-x`, a folder of three files without `.permissions`
- **THEN** the push is accepted: three exact renames, to destinations with the same readers, included in those of the source

#### Scenario: rename towards wider readers
- **WHEN** carole pushes a commit that only does `git mv rh/direction/bilan.md rh/bilan.md`
- **THEN** the push is refused with the code `different-readers`, since the readers of `rh/` are not included in those of `rh/direction/`

#### Scenario: renames towards destinations with different readers
- **GIVEN** etienne, repository admin, can write everywhere
- **WHEN** he pushes a commit that only does two exact renames, `rh/a.md` to `rh/direction/a.md` and `rh/b.md` to `dev/b.md`
- **THEN** the push is refused with the code `different-readers`: each destination has readers included in those of its source, but the two destinations do not have the same readers, and the commit message would be visible to the readers of `dev/` who do not read `rh/direction/`

#### Scenario: rename accompanied by another change
- **WHEN** carole pushes a commit that does `git mv rh/notes-direction.md rh/direction/notes.md` and modifies `rh/politique-rh.md`
- **THEN** the push is refused with the code `different-readers`, since not all the changes of the commit are exact renames

### Requirement: Hidden content preserved
A push MUST NOT modify a path outside the person's view. Deleting all the visible content of a folder SHALL leave its hidden subfolders intact.

#### Scenario: deletion of a folder that contains a hidden subfolder (05)
- **GIVEN** a folder `rh/archives/`, without `.permissions`, contains `2025.md` and a subfolder `rh/archives/confidentiel/` with `inherit: false` that claire does not see
- **WHEN** claire, `write` on `rh/`, runs `git rm -r rh/archives` then pushes
- **THEN** the push is accepted and `rh/archives/2025.md` is deleted in the upstream repository
- **AND** `rh/archives/confidentiel/` and its content stay intact in the upstream repository

### Requirement: Upstream repository refusal
When GitHub's status line refuses the default branch `refs/heads/<default_branch>` for a reason other than a moved head or stale conditional lease (such as a protected-branch or hook rule), the gateway MUST refuse the push with the code `upstream` and the fixed explanation `the upstream repository did not accept the push: try again, then contact the administrator if the failure persists` (the shipped `Code::Upstream` wording in `server/crates/acl/src/push_policy.rs`, rendered as `remote: git-acl: denied: <path>: upstream: <explanation>`), without automatic retry. If GitHub's status line refuses `refs/heads/<default_branch>` because `<default_branch>` moved or the `--force-with-lease` value is stale (`non-fast-forward` / `stale info`), "Fast-forward only" takes precedence (`fetch first`, subject to positive read-back precedence). Any other failed write without a GitHub status line refusing `refs/heads/<default_branch>` (outage, timeout, or service token refused with HTTP 401/403) follows the read-back table (`push outcome unknown`, never `upstream`, matching `fix-truthful-push-outcome` #89). No partial commit MUST remain written; the refusal text is never relayed.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during a maintenance
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** `git push` fails with the code `upstream` and the fixed explanation, without the text returned by GitHub or by FacetEngine, nor the service token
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

### Requirement: Push result read back from the upstream repository
After each write attempt, the gateway MUST read back the configured default branch head upstream, uncached, retrying for 10 s in all, and decide from it, never from a return code alone:
- Positive read-back precedence: succeeded if the head is the written commit C or descends from it (walking at most 100 commits above X).
- Pre-upload stale-lease rollback/conflict rule (#91 `server/crates/gateway/src/push.rs` `conclude`): when `git push --force-with-lease=refs/heads/<default_branch>:<X>`  fails locally before sending any packfile with `[rejected] … (stale info)` and the read-back is non-positive (including when the default branch was rolled back to an ancestor X0 older than X, Scenario X16), the push MUST fail with `fetch first` per `"Fast-forward only"`, never `push outcome unknown`.
- Otherwise, the push is refused (`fetch first` per `"Fast-forward only"` when GitHub's `[remote rejected]` status line for `refs/heads/<default_branch>` reports `non-fast-forward`, or code `upstream` for any other GitHub `[remote rejected]` status line refusing `refs/heads/<default_branch>` such as a branch rule or hook) ONLY if the write failed with that status line AND the read-back provably cannot contain C (X read twice at least 1 s apart, or a descendant of X without C); any other outcome MUST fail with `push outcome unknown` carrying `git-acl: push outcome unknown: run git fetch to check whether your commit is on <default_branch>`, never a refusal.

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

### Requirement: Messages without leak
No refusal, format error or unavailability message MUST name a path, a group or a file that the requester cannot read. The path cited in a push refusal is always a path that the person pushed themselves; a message that cites another file (for example `groupe « rh-directors » encore utilisé par rh/direction/.permissions`) is only possible for a repository admin, who reads everything.

#### Scenario: refusal of a push outside the view
- **WHEN** bob pushes `rh/direction/notes.md`
- **THEN** the message cites `rh/direction/notes.md` but does not say whether this folder exists nor who reads it

### Requirement: File size limited as on GitHub
A path for which a new commit of the push contains a version of more than 100 MiB (104,857,600 bytes), the threshold at which GitHub refuses a file, MUST be refused with the code `file-too-large` and the explanation `file larger than 100 MiB, rejected by GitHub (Git LFS not supported)`, without writing anything. The gateway performs this check itself: it does not relay the text of an upstream refusal. A file of 100 MiB or less SHALL be accepted without warning.

#### Scenario: file just above the threshold
- **WHEN** bob pushes a commit that adds `dev/demo.mp4` of 104,857,601 bytes (100 MiB and 1 byte)
- **THEN** the push is refused with `remote: git-acl: denied: dev/demo.mp4: file-too-large: file larger than 100 MiB, rejected by GitHub (Git LFS not supported)`
- **AND** the upstream repository is not modified

#### Scenario: file at the threshold accepted
- **WHEN** bob pushes a commit that adds `dev/demo.mp4` of 104,857,600 bytes (exactly 100 MiB)
- **THEN** the push is accepted, without a warning message from the gateway

#### Scenario: big file added then deleted in the same push
- **WHEN** bob pushes two commits: the first adds `dev/demo.mp4` of 150 MiB, the second deletes it
- **THEN** the push is refused with the code `file-too-large` on `dev/demo.mp4`, since GitHub would refuse the file present in the first commit

#### Scenario: big file in a hidden folder
- **WHEN** claire, who does not see `rh/direction/`, pushes `rh/direction/x.bin` of 150 MiB
- **THEN** the push is refused with a single line, with the code `unauthorized` (requirement "A single reason per path")

### Requirement: Push size limited as on GitHub
A push whose received pack (compressed objects sent by `git`) exceeds 2 GiB (2,147,483,648 bytes), GitHub's limit for a push, MUST be refused with the code `push-too-large` and the explanation `push too large for the gateway: push in smaller batches`, without writing anything into the upstream repository. The bytes received beyond this threshold MUST NOT be stored in the temporary repository. A pack of 2 GiB or less SHALL be checked normally.

#### Scenario: push just above the threshold
- **WHEN** bob pushes at once commits on `dev/` whose pack is 2 GiB and 1 MiB, each file being smaller than 100 MiB
- **THEN** the push is refused with the single line `remote: git-acl: denied: refs/heads/main: push-too-large: push too large for the gateway: push in smaller batches`
- **AND** the upstream repository is not modified, and the temporary folder of the push never exceeded 2 GiB of received pack

#### Scenario: push just below the threshold
- **WHEN** bob pushes at once commits on `dev/` whose pack is 2 GiB minus 1 MiB, each file being smaller than 100 MiB
- **THEN** the gateway does not refuse the push for its size and applies the other checks

### Requirement: Big files and Git LFS not supported
Git LFS (an extension that stores big files outside the repository) is not supported in the MVP: the gateway SHALL answer HTTP 404 to its requests (`vue-filtree` capability) and treat an LFS pointer file as an ordinary file. A file of more than 100 MiB therefore cannot be stored in the repository, as on GitHub without LFS; the documentation MUST say so.

#### Scenario: LFS pointer pushed
- **WHEN** bob pushes `dev/maquette.psd` as an LFS pointer (small text file), with LFS enabled on his workstation
- **THEN** the pointer is checked and written as an ordinary file, and the upload of the content to `/company-brain.git/info/lfs/…` receives HTTP 404

### Requirement: Author and committer set by the gateway
The gateway SHALL write the authenticated identity as `author` and `committer` of every commit a push adds upstream, on the default branch, on another branch and on a new branch. That identity is `Name <email>`: the name is the person's name in the directory (`.org/`), the email is the verified email of the identity. Without a verified email (machine token, `dev` provider), or when the email contains a character that a commit header does not allow, the email is `<name>@users.noreply.gitfacet.com`. The same person therefore always gets the same text, and no value can add a line to the commit header.

The timestamp and timezone of the author and of the committer, the message and the encoding MUST be unchanged; signatures are dropped, since they no longer match. A commit that already declares this identity MUST keep its content, and hence its id in the person's view. A pushed commit that another branch visible to the person already contains MUST keep its author: moving a branch forward to a colleague's commits does not make them the pusher's.

When at least one author or committer was replaced, the push SHALL succeed with a warning that gives the recorded identity and asks for `gfct sync` before the next push, because the commit ids changed. This expected change MUST NOT be logged as an alert.

A pull request merged with `rebase` keeps the authors recorded when its commits were pushed. The commit created by `merge` or `squash` carries the identity of the person who merged, dated from the source commit.

Who pushed is also recorded in the audit event of the log (`image-deployable` capability, "Minimal log"). A commit written outside the gateway, possible if the served upstream GitHub repository lacks or lifts the operator-configured branch ruleset covering `refs/heads/*` (`image-deployable` capability), escapes all the checks of this capability.

#### Scenario: declared author different
- **WHEN** bob pushes a commit whose declared author is "Carole Petit"
- **THEN** the push is processed according to bob's rights, the upstream commit and every view of it name bob as author and committer with the dates and message of the pushed commit, and the audit event names `bob` with the upstream heads before and after
- **AND** `git push` displays the warning with bob's recorded identity, and the gateway logs no alert

#### Scenario: declared author already right
- **GIVEN** bob's Git configuration carries the recorded name and email
- **WHEN** he pushes two commits
- **THEN** `git push` displays no warning, and `git fetch` gives the exact ids he pushed

#### Scenario: branch moved to a colleague's commits
- **GIVEN** the branch `topic` contains a commit recorded under Carole's identity, which bob can read
- **WHEN** bob adds one commit on top of it and pushes the result to `main`
- **THEN** Carole's commit keeps its author and its id, and only the added commit names bob


### Requirement: Format and priority of refusals
Each push refusal SHALL be written `remote: git-acl: denied: <path>: <code>: <explanation>`, one line per reason (up to 20 lines, then `git-acl: … and N more`), using the shipped English codes in `server/crates/acl/src/push_policy.rs`. Non-default references and multiple commands use fixed zero-leak `Code::Branch` explanations. For the same path, the gateway MUST apply strict priority `unauthorized` > `format` > `file-too-large` > `different-readers`; no refusal MUST reveal the existence, name or readers of a path, group or file that the person does not read.

#### Scenario: non-admin who pushes a broken .permissions (M13)
- **WHEN** bob, `read` on `rh/`, pushes a `rh/.permissions` with broken YAML
- **THEN** the push is refused with the single line `remote: git-acl: denied: rh/.permissions: unauthorized: write not allowed on this path`, without a `format` line

#### Scenario: forbidden path and mixed commit (M07)
- **WHEN** bob pushes a commit that modifies `dev/notes.md` (`write`) and `rh/politique-rh.md` (`read`)
- **THEN** the push is refused with a single `unauthorized` line on `rh/politique-rh.md`, never `different-readers`

#### Scenario: same answer for a hidden folder and a non-existent folder (A11, A12)
- **WHEN** bob creates `rh/direction/x.md` (hidden), then `rh/nimportequoi/x.md` (non-existent), and pushes each
- **THEN** both refusals have exactly the same code and the same explanation, except for the path

### Requirement: Push admission before any read
A `POST git-receive-pack` SHALL go through the push rate limit, then take a push permit, as soon as the identity and the workspace are known: before any native projection, read of the tip, rules or identity name, and before its body is read. An admitted push MUST still be checked in full against a tip read during the push (requirement "Check before write"), and an identity without write access goes through the same admission.

#### Scenario: identity absent from the directory
- **GIVEN** `GITACL_MAX_CONCURRENT_PUSHES=1`, the rules at the known tip in memory, and an authenticated identity absent from `.org/users.yaml`
- **WHEN** it sends push requests and pre-flight requests in a loop
- **THEN** each gets the same HTTP 403 as a read, before the rate limit and the permit, and a member's push is processed

#### Scenario: push permit taken (D1)
- **GIVEN** one push permit, held by a push whose upstream write takes 30 s and has moved the tip
- **WHEN** 8 other identities push 3 times each
- **THEN** each gets HTTP 503 with `Retry-After: 1` in less than 1 s, without any tip read, and the holding push succeeds

### Requirement: Directory check at admission
When the rules at the tip last read are in memory, an identity absent from `.org/users.yaml` (or whose name belongs to another account) MUST receive the same HTTP 403 as for a read, before the rate limit and the permit. Admission MUST NOT load the rules: if they are not in memory, the directory check happens after the repository admission lock, as for any request.

#### Scenario: rules not in memory
- **GIVEN** no tip read since startup
- **WHEN** an identity absent from the directory pushes
- **THEN** admission loads nothing, and the request gets HTTP 403 from the directory check made after the repository admission lock

### Requirement: Push rate limit per identity
Per workspace and identity (issuer and subject), at most `GITACL_PUSHES_PER_MINUTE` push requests SHALL be admitted per sliding minute (default 6, unlimited with `dev` unless set). Only push requests are counted; the push advertisement and Git's pre-flight request (declared length 4) are checked, not counted. Beyond the limit, the request MUST be refused with HTTP 429 and `Retry-After` set to the seconds until a slot frees, without taking a permit.

#### Scenario: rate limit before the permit
- **GIVEN** `GITACL_PUSHES_PER_MINUTE=1` and bob, who pushed once in the last minute
- **WHEN** bob pushes again, then alice pushes
- **THEN** bob gets HTTP 429 with a `Retry-After` between 1 and 60 without taking a permit, git shows him the `rate-limit` refusal line, and alice's push is processed

### Requirement: Push permit refusal
Per repository, at most `GITACL_MAX_CONCURRENT_PUSHES` pushes (default 8, queued pushes included) SHALL be admitted at the same time. Beyond, the request MUST be refused before reading its body with HTTP 503 and `Retry-After: 1` in under 1 s. Git's pre-flight request (declared length 4) only checks access and MUST NOT take a permit; its body is capped at 4 bytes and MUST be exactly `0000`.

#### Scenario: one permit
- **GIVEN** `GITACL_MAX_CONCURRENT_PUSHES=1` and a push in progress
- **WHEN** another identity pushes
- **THEN** it gets HTTP 503 with `Retry-After: 1`, while a pre-flight request from the same identity is answered HTTP 200

### Requirement: View of the written commit does not decide the push
Once the head of `main` contains the commit written by the gateway, the push SHALL succeed even if the person's view of that written commit is not the pushed commit, or its copy with the author and committer set by the gateway; the gateway SHALL then log an alert and send a fixed warning line. No line sent for the push outcome MUST contain text received from FacetEngine or the upstream repository.

#### Scenario: view of the written commit differs from the pushed commit
- **GIVEN** the head of `main` contains bob's written commit, but bob's view of that commit is neither the commit he pushed nor its copy with the author and committer set by the gateway
- **WHEN** the gateway checks the view
- **THEN** bob's `git push` succeeds with `remote: git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run git pull --rebase before your next push`, and the gateway logs an alert

### Requirement: Upstream refusal text not relayed
The gateway MUST NOT relay the text of an upstream refusal, which can contain the filter (hence hidden names) or branch names; the log only keeps its code. No partial commit MUST remain written.

#### Scenario: refusal text naming a hidden folder
- **GIVEN** the upstream repository refuses bob's write with a text naming `rh/direction/`, which bob cannot read
- **WHEN** the gateway answers bob
- **THEN** no line sent to bob contains that text, the log keeps only the code `upstream`, and no partial commit is written

### Requirement: Failed write without an upstream status line
A failed write without the upstream repository's status line refusing `main` (outage, timeout, service token refused with HTTP 401 or 403) MUST follow the push result read back, never a refusal with the code `upstream`. When the cause is the service token, the gateway MUST log a fixed alert and evict the token, without relaying any upstream text.

#### Scenario: FacetEngine unreachable during the write
- **GIVEN** the write call to the upstream times out with no status line for `main` (scenario name kept from #89; writes go directly to the upstream since #90)
- **WHEN** the head of `main` stays the base commit for the whole read-back
- **THEN** bob's `git push` fails with `push outcome unknown`, never with the code `upstream`

### Requirement: Push keepalive interval
Once the body of a push is fully received and the client negotiated side-band, if its processing lasts longer than `GITACL_PUSH_KEEPALIVE_SECS` (default 5; 0 disables), the gateway SHALL start an HTTP 200 response and send Git's empty side-band packet `0005\x01` at once and then at each interval, until the final status. The packet MUST carry no data. Any value from 1 to 8 meets `load-robustness` "Push keepalive" (data at least every 10 s), leaving two seconds for timer scheduling.

#### Scenario: long push with the default setting (H1)
- **GIVEN** the default setting and an upstream that holds its answer to the write for 25 s
- **WHEN** u01 runs `git push`
- **THEN** a keepalive packet arrives about every 5 s, so the client never waits 10 s without data, the push succeeds, and git prints no error line

### Requirement: Whole response without keepalive
A push that ends within the keepalive interval, a push from a client that did not negotiate side-band, and every push when `GITACL_PUSH_KEEPALIVE_SECS` is 0 MUST keep their whole response: same HTTP status and body as without keepalive. Refusals decided before the end of the body read (401, 403, 404, 413, 429, 503 of the push permit, pre-flight answer) MUST be unchanged.

#### Scenario: push without side-band
- **GIVEN** a push whose processing lasts longer than the interval, from a client that did not request `side-band-64k`
- **WHEN** the processing fails
- **THEN** the response is the same HTTP error, with the same body, as without keepalive, and no keepalive is sent

#### Scenario: keepalive disabled
- **GIVEN** `GITACL_PUSH_KEEPALIVE_SECS=0`
- **WHEN** a push takes longer than 5 s
- **THEN** no keepalive is sent and the response is whole, without keepalive

### Requirement: HTTP code of an error decided after the push body
Any requirement that imposes an HTTP code for an error decided after the pushed content is fully read SHALL be met, once the push response has started with keepalive packets, by a failed update in the Git status carrying the same fixed explanation. Until the response has started, the imposed HTTP code MUST still be answered. The requirements concerned are listed in `openspec/changes/archive/2026-12-14-fix-push-keepalive/design.md`.

#### Scenario: view impossible to compute during a long push
- **GIVEN** a push sending keepalives, whose view cannot be computed for a technical reason (`vue-filtree`, "View impossible to compute or to serve")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: view unavailable: contact a repository admin)` and exits with code 1

#### Scenario: rules become invalid during a long push
- **GIVEN** a push sending keepalives, whose permission files at the tip are invalid (`format-permissions`, "Invalid permission files at the head of main")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: access rules unavailable)` and exits with code 1

#### Scenario: read right lost during a long push
- **GIVEN** a push sending keepalives, by an identity left without any visible path at the tip (`vue-filtree`, "Empty view")
- **WHEN** the gateway answers
- **THEN** git prints `! [remote rejected] HEAD -> main (git-acl: no access to this repository)` and exits with code 1

#### Scenario: same error before the response started
- **GIVEN** a push whose view cannot be computed, found before the keepalive interval
- **WHEN** the gateway answers
- **THEN** the answer is HTTP 503 with the fixed message, as `vue-filtree` requires

### Requirement: Errors after the push response has started
An error found after a push response has started MUST be sent in the Git status as a failed update of the branch (`ng`, or band 3 without `report-status`), so that `git push` exits with a non-zero code. The message MUST be the fixed `git-acl: ` line of that error, or `git-acl: Git server unavailable` for anything else; no upstream or FacetEngine text SHALL reach the client.

#### Scenario: upstream unavailable after the response started
- **GIVEN** a push with side-band whose rules read takes longer than the interval, then fails
- **WHEN** etienne runs `git push`
- **THEN** git receives keepalives, then `ng refs/heads/main git-acl: Git server unavailable`, prints `! [remote rejected] HEAD -> main (git-acl: Git server unavailable)` and exits with code 1

#### Scenario: interrupted stream
- **GIVEN** a push response that started with keepalives
- **WHEN** the connection is cut before the final status
- **THEN** `git push` fails with a non-zero code and never reports the branch as updated

### Requirement: Push outcome after keepalives
After keepalives, the accepted, refused and unknown outcomes of a push MUST be sent with the same Git status as without keepalive. A failure of the processing itself MUST give the "push outcome unknown" status and be counted as an error.

#### Scenario: refused push after keepalives
- **GIVEN** a push refused by the permission rules whose processing lasts longer than the interval
- **WHEN** the final status is sent
- **THEN** it is byte for byte the status the client would have received without keepalive

### Requirement: Keepalive does not extend a push
The keepalive MUST NOT add any wait, retry or deadline to a push, and the push permit SHALL be held until its result, as before. During a shutdown drain, keepalives SHALL continue until the push ends or the drain deadline cuts the stream; the drain SHALL also wait, within the same deadline, for pushes still running without a connection.

#### Scenario: shutdown during a long push
- **GIVEN** a push sending keepalives when the gateway receives SIGTERM
- **WHEN** the push is still running at the end of `GITACL_DRAIN_SECS`
- **THEN** keepalives are sent until that deadline, then the stream is cut and `git push` fails

### Requirement: Client gone during a streamed push
When a streamed push response is dropped (client gone, end of the shutdown drain) before the upstream write has started, the processing MUST stop like any dropped request. Once the write has started, the processing SHALL run to its outcome (write, then read-back of `main`) within its existing time limits, keep its push permit until then, and log the outcome with fixed text and the workspace identifier. The choice between the two MUST be a single atomic decision: a dropped response and the start of the write never both take effect, and one of them always does. A processing that fails (panic) MUST be logged with fixed text and the workspace identifier, never with the panic's message, and counted as an error.

#### Scenario: client gone before the write
- **GIVEN** a push response that started with keepalives, still checking the push
- **WHEN** the client closes the connection
- **THEN** the processing stops, its temporary repository is removed and its push permit is released

#### Scenario: client gone during the write
- **GIVEN** a push response that started with keepalives, whose upstream write has started
- **WHEN** the client closes the connection
- **THEN** the processing goes on to its outcome, logs `push finished after its response was dropped` with the workspace and the outcome (`accepted`, `refused`, `unknown` or `error`), then releases its push permit

#### Scenario: client gone at the instant the write starts
- **GIVEN** a push response that started with keepalives, whose processing is about to start the upstream write
- **WHEN** the client closes the connection at that same instant
- **THEN** either the write is never started and the processing stops, or the write starts and the processing goes on to its logged outcome; never a write followed by an abort

#### Scenario: processing fails after the client left
- **GIVEN** a push response dropped after its upstream write started
- **WHEN** the processing panics
- **THEN** it logs `push processing task failed: outcome unknown` with the workspace, then `push finished after its response was dropped` with outcome `unknown`, releases its push permit, and `push.run` is recorded as `error`

### Requirement: Conditional write with an explicit expected value
The gateway SHALL write directly to the upstream with X, the configured default-branch tip checked when acquiring the write lock, as the explicit expected value `--force-with-lease=refs/heads/<default_branch>:X`, with no `+` or bare `--force`. The default branch is updated only if it matches that expected state when the upstream applies the update. The expected value MUST NOT be read from the write-time advertisement nor rely only on fast-forward. Only objects not reachable from X SHALL be sent.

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

### Requirement: Pushes queued per repository
The gateway SHALL process the checks and the write of the pushes of one repository one after the other, first come first served, in two distinct stages:
1. **Pre-body admission (`GITACL_MAX_CONCURRENT_PUSHES`, default `8` per repository, counting both the push holding the write lock and admitted pushes waiting for it)**: using per-repository permits in `limits.rs` (so one workspace's push burst cannot exhaust another repository's permits, while instance-wide load shedding remains governed by `GITACL_MAX_CONNECTIONS`), any push beyond a repository's permits MUST be refused at admission before reading its body with HTTP `503` and `Retry-After: 1` in under `1 s` (per `"Push permit refusal"` and `load-robustness` `"Push saturation"`).
2. **Post-body write-lock wait (`GITACL_PUSH_QUEUE_SECS`, default `60`)**: once admitted, the gateway reads and indexes the packfile into the isolated temporary repository, starts `#85` keepalive if `side-band` was negotiated and `GITACL_PUSH_KEEPALIVE_SECS > 0`, and waits FIFO on the per-repository write lock for at most `GITACL_PUSH_QUEUE_SECS`. A push's base X SHALL be the head checked upstream when it acquires the write lock, rather than refusing because another write moved `main` while queued. If waiting for the write lock exceeds `GITACL_PUSH_QUEUE_SECS`, the push SHALL abort before any upstream write with the fixed line `git-acl: too many pushes queued: retry in 30 s` (never with the code `upstream`):
   - when `#85` keepalive has already opened the HTTP `200` stream (default `GITACL_PUSH_KEEPALIVE_SECS=5 < GITACL_PUSH_QUEUE_SECS=60` with `side-band`), delivered as a failed side-band Git status (`ng refs/heads/main git-acl: too many pushes queued: retry in 30 s`), per `"HTTP code of an error decided after the push body"`;
   - when keepalive has not opened the HTTP response (client did not negotiate `side-band`, `GITACL_PUSH_KEEPALIVE_SECS=0`, or `GITACL_PUSH_QUEUE_SECS < GITACL_PUSH_KEEPALIVE_SECS`), delivered as HTTP `503` with `Retry-After: 30` and that fixed body.

#### Scenario: two simultaneous pushes on folders invisible to each other
- **GIVEN** u01 and u03 do not see each other's folders
- **WHEN** they push at the same time
- **THEN** both pushes are accepted, one after the other, and neither gets `fetch first`

#### Scenario: outside write during the wait in the queue
- **GIVEN** u01's push waits in the queue, and a commit in a folder u01 does not see is written directly on GitHub meanwhile
- **WHEN** u01's push takes the write lock
- **THEN** it is checked and rebuilt on the new head and accepted, without `fetch first`

#### Scenario: more than six pushes in a minute across identities
- **GIVEN** six pushes on the repository were written in the last minute (each author within the retained per-identity `GITACL_PUSHES_PER_MINUTE=6` limit)
- **WHEN** a seventh push arrives from an identity that has not reached its per-identity limit
- **THEN** it goes through the queue like any push, is written if accepted, and the log carries `ALERT envelope` for the push rate (a seventh push from the same identity in one minute is still refused at admission by the per-identity rate limiter)

#### Scenario: too many pushes
- **GIVEN** 8 pushes are in flight for a repository
- **WHEN** a ninth arrives for that same repository
- **THEN** it gets HTTP 503 with `Retry-After` in under 1 s, its body not read
- **AND** on a hosted instance with another repository within `GITACL_MAX_CONNECTIONS`, pushes to that other repository still queue and succeed using its own per-repository permits

#### Scenario: wait too long
- **GIVEN** GitHub is so slow that bob's admitted push waits past `GITACL_PUSH_QUEUE_SECS` (60 s default) for the write lock after its packfile was read
- **WHEN** the queue timeout expires
- **THEN** bob's push aborts before any upstream write with `ng refs/heads/main git-acl: too many pushes queued: retry in 30 s` on the side-band stream when `#85` keepalive already opened HTTP `200` (or HTTP `503` with `Retry-After: 30` and body `git-acl: too many pushes queued: retry in 30 s` when keepalive did not open HTTP `200`), never with the code `upstream`, and nothing is written

### Requirement: Branch namespace and command cardinality
A receive-pack request SHALL contain exactly one ref command named `refs/heads/<default_branch>` and passing Git refname rules. Tags, non-head namespaces, non-default branches, deletion, and multiple commands such as `git push --all` MUST be refused with `Code::Branch` before forwarding anything upstream. The refusal uses a fixed English hint to rebase onto the default branch.

#### Scenario: tag and multi-ref push refused
- **WHEN** a client pushes a tag or sends two head commands in one request
- **THEN** the gateway returns `Code::Branch` and does not change any upstream ref

### Requirement: Native FacetEngine push integration

The gateway SHALL acquire latest upstream H under the repository lock, apply the pre-unlock
revocation fence, compare `cmd.old` with the caller facet tip, replay onto H and perform exactly one
`--force-with-lease=refs/heads/<default_branch>:<H>`. It SHALL publish the pusher facet and all impacted V1 facets
through native atomic metadata transactions. Runtime Josh, legacy URLs and legacy environment variables MUST NOT
be used by production push handling.

#### Scenario: latest-H revoke race
- **GIVEN** a revoke lands after advertisement and before `POST git-receive-pack`
- **WHEN** the gateway acquires the write lock
- **THEN** it sees the revoke at H and refuses or rebuilds before CAS, without writing the stale push


### Requirement: Cross-file policy errors fail closed
A push SHALL be refused for every policy-state error that would make the resulting repository invalid, including a deletion of a referenced legacy `.org/groups/<name>.yml`. Hidden folder names SHALL be removed from explanations.

#### Scenario: referenced legacy group deletion
- **GIVEN** a permission file references a legacy group file
- **WHEN** the group file is deleted
- **THEN** the push is refused with a format issue and no hidden-folder disclosure

### Requirement: Unauthorized changes do not leak policy details
Unauthorized policy and organization changes SHALL not affect simulated rights or trigger secondary format errors.

#### Scenario: unauthorized policy file
- **GIVEN** a caller cannot write a policy path
- **WHEN** the caller pushes malformed identities, groups, or grants there
- **THEN** the only refusal for that path is unauthorized

### Requirement: Organization edits preserve closed-folder administrators
An organization edit SHALL be refused if it removes the last effective human administrator from a previously administered closed folder. Atomic handoffs SHALL remain accepted, and hidden folders SHALL be described generically.

#### Scenario: group emptied without handoff
- **GIVEN** a closed folder is administered only through a group
- **WHEN** that group is emptied without updating the folder policy
- **THEN** the organization edit is refused without naming a hidden folder
