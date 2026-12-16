# controle-push — specification

> **Canonical specification** (source of truth). Reconciled on December 14, 2026 with the delivered push-control, readiness, keepalive, load and local reference repository changes.

## Purpose

Empty commits (commits that modify zero paths) are refused with `empty-commit`; the refusal includes the short commit SHA and directs the caller to create a file-changing commit. A repository admin may make one atomic offboarding commit whose modified paths are exclusively `.org/**` and `**/.permissions`; this narrowly bypasses the same-readers check while all format and history checks still apply.

Define the checks that the git-acl gateway applies to a `git push` before any write into the upstream repository. The gateway receives and validates the push, rebuilds an accepted commit from the local reference repository, then writes directly to GitHub with one conditional update of the target `refs/heads/<B>` branch, with `main` as the default-branch specialization. josh-proxy is used for filtered reads and never forwards the write. The gateway therefore owns the write decision, the conditional update and the read-back outcome.

Terms: the "pack" of a push is the compressed set of objects that `git` sends. The "upstream repository" is the GitHub repository that is authoritative. The "base commit" is the head of the target branch `B` checked upstream when `POST git-receive-pack` acquires the per-repository write lock; all checks and the replay base of the push are computed on this commit (`reference-repository` and `resolution-droits` capabilities). A "modified path" is a file added, modified or deleted by a commit compared to its parent; a rename counts as a deletion plus an addition, except for the requirement "Commit made only of moves". An "exact rename" is a file whose path changes without its content changing in the same commit (`git mv` without modification). "Fast-forward": the new commit extends the current head without rewriting it. A "merge commit" has several parents. A "symbolic link" is a file that points to another path; a "submodule" is a Git repository included in another one. Two names "differ only by case" when only upper and lower case change (`Direction` and `direction`); they "differ only by Unicode form" when the same accented character is encoded in two ways (`é` as a single character, or `e` followed by an accent). On a workstation that does not distinguish case (macOS and Windows by default) or that unifies encodings, these two names designate the same file.

Size units, those of GitHub's documentation: 1 MiB (mebibyte) = 1,048,576 bytes; 1 GiB (gibibyte) = 1,024 MiB = 1,073,741,824 bytes. The size limits on the repository content are GitHub's, neither stricter nor wider (decision D26 of `design.md`); the only limit of our own is 64 KiB per permission file (`format-permissions` capability, D27).

Refusal format, one line per reason, at most 20 lines then `… and N more`: `remote: git-acl: denied: <path>: <code>: <explanation>`. For the codes `branch` and `push-too-large`, `<path>` is the name of the pushed reference. The codes are `branch`, `fast-forward`, `merge`, `unauthorized`, `format`, `different-readers`, `file-too-large`, `push-too-large`, `upstream`, `rate-limit`, and `empty-commit`, matching `server/crates/acl/src/push_policy.rs`. Refusal hints include a short commit SHA where relevant, a documentation link, and guidance to fetch a complete branch when a partial clone lacks the required base. Reference set: the one in `tests/e2e/SCENARIOS.md`, section 2, with repository admins `antoine` and `etienne`, built-in `@all`, groups `dev`, `rh`, `rh-directors`, and `managers`, and the folders `company-brain/`, `dev/`, `rh/`, `rh/direction/` closed, `rh/archives/confidentiel/` closed, `users/<name>/`, and `juridique/`, as also described in the `resolution-droits` capability.

## Requirements

### Requirement: Check before write
The gateway SHALL receive a push in a temporary repository created for that push, apply every branch-local check in this capability to each new commit, and write no upstream ref before all checks pass. Branch creation and rewrites use isolated work. Non-empty branch creation fetches visible source views into that work, while exact zero-commit creation uses a separate replay repository that may borrow the checked object store from `ReferenceRepository`; neither path exposes reference-repository objects to the client-facing upload. The result displayed by `git push` SHALL be decided from the upstream write and uncached branch read-back.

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

### Requirement: Push options refused
The gateway MUST NOT advertise to the client support for push options (`git push -o …`), and a push that carries some MUST be refused entirely, without writing anything into the upstream repository. It MUST NOT forward any push option to josh-proxy, which executes some of them: `-o force` forces the write there and erases hidden commits, `-o base=…` creates a branch there (scenarios 16 and 18).

#### Scenario: push forced by an option (18)
- **GIVEN** a hidden commit was added on `main` after bob's last `git pull`
- **WHEN** bob runs `git push -o force origin main` with an authorized commit
- **THEN** `git push` fails (`the receiving end does not support push options`) without sending anything
- **AND** the upstream repository has not changed and the hidden commit stays in the history of `main`

#### Scenario: client that sends options without advertisement
- **WHEN** a modified client sends the option list `force` although the gateway did not advertise it
- **THEN** the gateway ends the push without writing anything, and josh-proxy receives no option

### Requirement: Write on the checked head
Each push is tied to one commit X of its target branch B (`reference-repository` capability, "One commit per operation"): X is the upstream head H_B checked when `POST git-receive-pack` acquires the per-repository write lock (not the earlier `GET info/refs` advertisement nor pre-lock arrival). Every check MUST be computed at X, and an ordinary update's first written commit MUST have X as its only parent. The #90 `main` path remains the default-branch specialization. A non-default branch uses its own `refs/heads/<B>` lease and replay base. The gateway MUST make a single write attempt per push, never retry it, and never rebase the author's work; a rights decision MUST NOT be reused on another commit.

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

### Requirement: Branch refs only (refs/heads/*)
The gateway SHALL accept `refs/heads/<B>` heads under the multi-branch rules in this specification. The default branch remains protected by the canonical main-branch invariants: it cannot be deleted or force-pushed, while ordinary updates use fast-forward and exact CAS. Tags and every non-`refs/heads/*` namespace MUST remain invisible and impossible to write. Multi-ref pushes such as `git push --all` MUST be refused with `Code::Branch`.

#### Scenario: default branch deletion refused
- **WHEN** any identity, including a branch-local repository admin, deletes `refs/heads/main`
- **THEN** the gateway returns `Code::Branch` and leaves `main` unchanged

#### Scenario: non-default branch update is explicit
- **WHEN** an authorized identity pushes one command to `refs/heads/feat/x`
- **THEN** the gateway evaluates that branch at its own head and does not apply `main`'s ACL state

#### Scenario: tag refused
- **WHEN** bob runs `git push origin v2`
- **THEN** the push is refused with the code `branch`

### Requirement: Fast-forward only
When the author's commit does not start from the tip of its branch view at X, a forced push (`--force`) is attempted on `default_branch` or by a non-repository-admin on a non-default branch (guarded non-default repository admin rewrites follow `"Guarded non-fast-forward branch update"`), or the upstream refuses the target branch write because it is no longer X, the gateway MUST refuse at once with Git's "fetch first" status: from its push advertisement when the client can see it before uploading, otherwise `ng refs/heads/<B> fetch first` with the fixed line `remote: git-acl: denied: refs/heads/<B>: fast-forward: run git pull --rebase and push again` (using the gateway's canonical `remote: git-acl: denied: <path>: <code>: <explanation>` refusal format and English `fast-forward` code from `server/crates/acl/src/push_policy.rs`), nothing from the upstream.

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

### Requirement: Linear history
Each new commit MUST have exactly one parent. A merge commit MUST be refused with the code `merge` and the explanation `redo your work with git pull --rebase`, because a merge can reveal content prior to a grant (`vue-filtree` capability).

#### Scenario: git pull without rebase then push
- **GIVEN** bob ran `git pull` without `--rebase`, which created a merge commit
- **WHEN** he runs `git push`
- **THEN** the push is refused with the code `merge`

### Requirement: Rights required to write
Each modified path MUST respect the permissions state of the target branch's base commit `H_B`: role at least `write` for an ordinary file, role `admin` on `D/.permissions`, and a branch-local repository admin for any file under `.org/`. A caller absent from or `NameTaken` in `B`'s directory is unauthorized for `B`, with no branch-history or hidden-path leak. A caller may be authorized on one branch and unauthorized on another.

#### Scenario: folder admin
- **WHEN** alice, `admin` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is accepted and julien has `write` on `dev/` at the next operation

#### Scenario: creation of a protected subfolder
- **WHEN** carole, `admin` on `rh/`, creates `rh/enquetes/.permissions` with `inherit: false` and `"carole": admin`
- **THEN** the push is accepted, since her role on `rh/enquetes/` is `admin` by inheritance at the base commit

#### Scenario: repository admin who modifies a group
- **WHEN** etienne adds `julien` to `members` of `.org/groups/rh.yaml` and pushes
- **THEN** the push is accepted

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
A pushed path MUST be refused with the code `unauthorized` and the single explanation for unauthorized writes if it or one of its parent folders is equal to a path of the upstream repository that the person cannot read, or if it contains such a path. josh can indeed accept a file with the name of a hidden folder and overwrite that folder (scenario 17).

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
Two paths of the same push that differ only by case or Unicode form MUST be refused with the code `format` and the explanation `ambiguous name`. Symbolic links and submodules (the `.gitmodules` file included) MUST be refused everywhere with the code `format` and the explanation `symlinks and submodules are not allowed`. josh forwards a symbolic link as is and silently ignores the entry of a submodule (scenario 17).

#### Scenario: two names that differ only by case
- **WHEN** bob pushes in the same push `dev/Notes.md` and `dev/notes.md`, absent from the upstream repository
- **THEN** the push is refused with the code `format` and the explanation `ambiguous name`

#### Scenario: symbolic link refused (17)
- **WHEN** bob pushes `dev/lien` which points to `../rh/direction/grille-salaires.md`
- **THEN** the push is refused with the code `format` and the explanation `symlinks and submodules are not allowed`

#### Scenario: submodule refused (17)
- **WHEN** bob pushes a `.gitmodules` and a submodule entry `dev/sm`
- **THEN** the push is refused with the code `format` for each of the two paths, and nothing is written

### Requirement: Validation of modified permission files
Any permission file created or modified MUST respect the `format-permissions` capability in the state produced by its commit; otherwise refusal with the code `format`. `.org/users.yaml` MUST NOT be deleted.

#### Scenario: file in the full v2 format refused
- **WHEN** carole pushes a `rh/.permissions` that contains `files:`
- **THEN** the push is refused with the code `format` (`format-permissions` capability)

#### Scenario: deleting the directory is refused
- **WHEN** etienne pushes the deletion of `.org/users.yaml`
- **THEN** the push is refused with the code `format` and the explanation `.org/users.yaml is required`

### Requirement: Same readers for all the paths of a commit
The paths modified by the same commit MUST have the same readers in the sense of the `resolution-droits` capability, computed in the permissions state produced by that commit; otherwise refusal with the code `different-readers`. A repository admin may bypass this check only for an atomic metadata-only offboarding commit whose paths are exclusively `.org/**` or `**/.permissions`; it MUST still pass authorization, format, and history filtering checks and the explanation `split this commit by folder; to move a file, rename it alone (git mv) then edit it in a following commit`. Only exception: the requirement "Commit made only of moves". This check protects the commit message.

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
The `different-readers` reason MUST only be returned for a push without any `unauthorized` refusal (requirement "A single reason per path"): each modified path is then a path that the person can write, and therefore read, at the base commit. The line SHALL cite the first modified path of the commit in byte order, and it alone. Otherwise, mixing a free path and a hidden path would give an answer different from that of a mix of two free paths.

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

### Requirement: Authors not checked
The gateway SHALL forward the author and the committer of each commit as they are, without comparing them to the authenticated identity; the reliable record of who pushed is its log (`image-deployable` capability). A commit written outside the gateway, possible if the served upstream GitHub repository lacks or lifts the operator-configured branch ruleset covering `refs/heads/*` (`image-deployable` capability), escapes all the checks of this capability.

#### Scenario: declared author different
- **WHEN** bob pushes a commit whose declared author is "Carole Petit"
- **THEN** the push is processed according to bob's rights, the author "Carole Petit" is kept, and the log records `bob` as the author of the push


### Requirement: Format and priority of refusals
Each push refusal SHALL be written `remote: git-acl: denied: <path>: <code>: <explanation>`, one line per reason (up to 20 lines, then `git-acl: … and N more`), using the shipped English codes in `server/crates/acl/src/push_policy.rs`: `branch`, `fast-forward`, `merge`, `unauthorized`, `format`, `different-readers`, `file-too-large`, `push-too-large`, `upstream`, `rate-limit`. For `Code::Branch`, multi-branch support replaces the single-branch MVP fallback explanation in `server/crates/acl/src/push_policy.rs` with `"only a single valid refs/heads/<branch> command is accepted"` and emits the fixed zero-leak per-case `Refusal::with` explanations defined in `"Branch namespace and command cardinality"`. For the same path, the gateway MUST apply strict priority `unauthorized` > `format` > `file-too-large` > `different-readers` (per `Code::rank` in `server/crates/acl/src/push_policy.rs`): a path that the person cannot write never receives `format`; a push that contains at least one `unauthorized` refusal never receives `different-readers`. No refusal MUST reveal the existence, the name or the readers of a path, a group or a file that the person does not read (zero information leak). Decision: [ADR-002](../../../docs/adr/ADR-002-controle-push.md).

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
A `POST git-receive-pack` SHALL go through the push rate limit, then take a push permit, as soon as the identity and the workspace are known: before any call to josh-proxy, any read of the tip, the rules or the identity's name, and before its body is read. An admitted push MUST still be checked in full against a tip read during the push (requirement "Check before write"), and an identity without write access goes through the same admission.

#### Scenario: identity absent from the directory
- **GIVEN** `GITACL_MAX_CONCURRENT_PUSHES=1`, the rules at the known tip in memory, and an authenticated identity absent from `.org/users.yaml`
- **WHEN** it sends push requests and pre-flight requests in a loop
- **THEN** each gets the same HTTP 403 as a read, before the rate limit and the permit, and a member's push is processed

#### Scenario: push permit taken (D1)
- **GIVEN** one push permit, held by a push whose upstream write takes 30 s and has moved the tip
- **WHEN** 8 other identities push 3 times each
- **THEN** each gets HTTP 503 with `Retry-After: 1` in less than 1 s, without any tip read, and the holding push succeeds

### Requirement: Directory check at admission
When the rules at the tip last read are in memory, an identity absent from `.org/users.yaml` (or whose name belongs to another account) MUST receive the same HTTP 403 as for a read, before the rate limit and the permit. Admission MUST NOT load the rules: if they are not in memory, the directory check happens after the josh lease, as for any request.

#### Scenario: rules not in memory
- **GIVEN** no tip read since startup
- **WHEN** an identity absent from the directory pushes
- **THEN** admission loads nothing, and the request gets HTTP 403 from the directory check made after the josh lease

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
- **THEN** no line sent to bob contains that text, the log keeps only the code `upstream`, and no partial commit is written

### Requirement: Failed write without an upstream status line
A failed write without the upstream repository's status line refusing `main` (outage, timeout, service token refused with HTTP 401 or 403) MUST follow the push result read back, never a refusal with the code `upstream`. When the cause is the service token, the gateway MUST log a fixed alert and evict the token, without relaying any upstream text.

#### Scenario: josh-proxy unreachable during the write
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
An error found after a push response has started MUST be sent in the Git status as a failed update of the branch (`ng`, or band 3 without `report-status`), so that `git push` exits with a non-zero code. The message MUST be the fixed `git-acl: ` line of that error, or `git-acl: Git server unavailable` for anything else; no upstream or josh-proxy text SHALL reach the client.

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
The gateway SHALL write directly to the upstream with X (target branch tip `H_B` checked when acquiring the write lock, or empty expected value on branch creation), as explicit expected value of the target branch `<B>` (`git push --force-with-lease=refs/heads/<B>:<H_B>` for updates, repository admin deletions, and guarded non-fast-forward rewrites, or `--force-with-lease=refs/heads/<B>:` for branch creation; `main` is the default-branch specialization; no `+` nor bare `--force`): `<B>` is updated only if it matches that expected state when the upstream applies the update, even if `<B>` moved or was created after the head check. The expected value MUST NOT be read from the write-time advertisement nor rely only on fast-forward. Only objects not reachable from `H_B` (or `H_S` on branch creation) SHALL be sent.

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
A branch creation (`cmd.old == ZERO_ID`, `cmd.new != ZERO_ID`) SHALL check under the per-repository `write_lock` that `snapshot.heads.len() < GITACL_MAX_BRANCHES` (refusing creation at or above `GITACL_MAX_BRANCHES` with `Code::Branch` `branch limit reached` while keeping reads, existing-branch updates, and repository admin deletions operational), then enforce the per-caller hourly creation limit `GITACL_BRANCH_CREATES_PER_HOUR` (default `10` creations per `(RepoKey, issuer, external_subject)` per rolling hour, inactive in `dev` unless explicitly set, refusing excess attempts with `Code::RateLimit` `too many branch creations, retry later`). It SHALL use a visible source view `V_S` and branch-local ACL at `H_S`. Exact-tip zero-commit creation (`cmd.new == V_S`) is allowed only when `may_write_somewhere` is true, resolves the unfiltered upstream head `H_S` via the source tie-breaker, and writes `H_S` (never `V_S`) upstream. A non-empty creation MUST be a linear chain whose first parent equals the current advertised `V_S`, never a strict ancestor, and whose commits pass `check_push` and retain a valid directory with at least one repository admin, replayed onto `H_S` to produce `C`. Both creation forms MUST use create-only `--force-with-lease=refs/heads/<B>:`, and bounded uncached read-back MUST confirm `H_S` (or a descendant) for zero-commit creation and `C` (or a descendant) for N-commit creation. The zero-commit replay uses an isolated repository and the checked local reference object store, while non-empty creation fetches the visible source view into isolated work. Orphan roots, merges, ambiguous source branches, invalid names, hidden namespaces, and stale source tips are refused with the codes specified by the design.

#### Scenario: stale source tip refused
- **GIVEN** a caller's new chain starts at an ancestor strictly below a visible `V_S`
- **WHEN** the caller creates branch `feat/x`
- **THEN** the gateway returns `Code::FastForward` and never creates the branch

#### Scenario: branch ceiling blocks creation without locking out updates or deletions
- **GIVEN** the repository currently has `GITACL_MAX_BRANCHES` (200) heads in `BranchSnapshot`
- **WHEN** a writer attempts to create branch `feat/overflow`, an authorized writer pushes an update to `feat/existing`, and a branch-local repository admin deletes `feat/old`
- **THEN** `feat/overflow` is refused with `Code::Branch` (`remote: git-acl: denied: refs/heads/feat/overflow: branch: branch limit reached`), while reads, the existing-branch update, and the repository admin deletion proceed normally

#### Scenario: per-caller branch creation rate limit
- **GIVEN** `GITACL_BRANCH_CREATES_PER_HOUR` is set to 10 for OIDC callers (or explicitly configured)
- **WHEN** an authenticated writer attempts an 11th branch creation in the same rolling hour
- **THEN** the gateway refuses the creation with `Code::RateLimit` (`too many branch creations, retry later`) before writing upstream

### Requirement: Branch deletion by branch-local repository admin
Deleting `default_branch` is always refused with `Code::Branch`. For any healthy non-default branch `B`, if `B` does not exist in `BranchSnapshot` or the caller is not a repository admin resolved at `H_B` (including writers, folder-admins, and users absent from or `NameTaken` in `B`'s directory), the gateway MUST return one indistinguishable `Code::Unauthorized` refusal so absent, hidden, and unauthorized healthy branches produce the exact same response. Only after confirming that `B` exists at `H_B` and the caller is a repository admin at `H_B` SHALL the gateway verify `cmd.old == V_B` (`Code::FastForward` on mismatch). The upstream write MUST be `--force-with-lease=refs/heads/<B>:<H_B> :refs/heads/<B>`. A bounded uncached all-head read-back MUST prove the ref is absent before local pruning. An inconclusive read-back follows #83 `push outcome unknown` naming `<B>`. Two bounded residual side channels remain due to branch-local rule loading: an existing non-default branch with deterministically invalid rules (`RulesError::Invalid`) yields generic HTTP `503` rather than `Code::Unauthorized` (alongside transient `503`/`502`), and resolving uncached existing branches has a different timing class than an immediate absent-branch lookup; hidden OIDs, paths, permission files, and directory members are never disclosed.

#### Scenario: deleting nonexistent, hidden, and unauthorized branches is indistinguishable
- **GIVEN** `feat/nonexistent` does not exist, and healthy branches `feat/secret` (without alice) and `feat/team` (granting alice `write` but not repository admin) both have valid permission rules
- **WHEN** alice attempts to delete each branch (`cmd.new == ZERO_ID`) with any `cmd.old`
- **THEN** all three attempts return the exact same `Code::Unauthorized` line (`remote: git-acl: denied: refs/heads/<target>: unauthorized: write not allowed on this path`) without leaking branch existence, OIDs, paths, or history

### Requirement: Guarded non-fast-forward branch update
A non-fast-forward update SHALL be refused on `default_branch` for every identity and on non-default branches for non-repository-admins. A branch-local repository admin may rewrite a non-default branch only after advertisement CAS, exact upstream lease (`--force-with-lease=refs/heads/<B>:<H_B>`), nearest upstream anchor `M` replay (`tip = M` when resetting backwards with zero new commits; orphan histories refused `Code::Branch`), ACL/format/file-size/different-reader/repository admin-retention validation, merge refusal, and history-cutoff checks. A filtered view cannot rewrite hidden commits before its promotion boundary. A rewrite also needs a view of the whole tree (filter `:/`, no history cutoff): since ADR-019 a repository admin may not see folders that don't inherit, and is then refused with `Code::FastForward` and the message `rewriting history needs a view of the whole repository; push the change as a new commit`. The read-back table SHALL distinguish positive tip/descendant (`Accepted`), `g == H_B` read twice at least 1 s apart with an explicit upstream refusal status line (`Refused`, classified via `classify_upstream_failure`, or `push outcome unknown` when no explicit refusal status line was received), moved upstream (`Observed::Moved` and `fetch first`), and pre-upload `[rejected] (stale info)` without positive read-back (`fetch first`), using the bounded `relate` shallow date rule from the design.

#### Scenario: repository admin rewrites non-default branch while main force-push remains refused
- **GIVEN** etienne is branch-local repository admin on both `main` and `feat/x`, and sees the whole tree
- **WHEN** etienne force-pushes `feat/x` with valid CAS and also force-pushes `main`
- **THEN** `feat/x` is replayed onto its nearest upstream anchor `M` and written with `--force-with-lease=refs/heads/feat/x:<H_B>`, while `main` is refused `fetch first`

#### Scenario: repository admin with a filtered view can't rewrite (M26)
- **GIVEN** antoine is a repository admin but doesn't see `rh/direction/` (`inherit: false`, not granted to him)
- **WHEN** he force-pushes an amended commit to `feat/m3-admin`
- **THEN** the push is refused with `refs/heads/feat/m3-admin: fast-forward: rewriting history needs a view of the whole repository; push the change as a new commit`, and the branch is unchanged

#### Scenario: non-repository-admin force-push on feature branch refused
- **GIVEN** alice has `write` (not repository admin) on `feat/x`
- **WHEN** alice force-pushes `feat/x`
- **THEN** the gateway refuses the push with `fetch first`

### Requirement: Multi-branch write admission
The pre-body `may_write_somewhere` check SHALL inspect `last_branches` and cached rules for every known branch, admitting past `NO_WRITE_BODY_CAP` (`4 MiB`) unless `last_branches` is known, every branch has valid cached rules, and the caller has no write rights on any branch. A caller with write rights only on a feature branch MUST therefore not be capped at `NO_WRITE_BODY_CAP` when `main` is read-only; final target-branch authorization remains branch-local after the isolated pack is parsed. When `may_write_somewhere` returns `false` and an incoming push exceeds `4 MiB` before command parsing, the pre-body `403` refusal intentionally names `refs/heads/<default_branch>` (`remote: git-acl: denied: refs/heads/<default_branch>: unauthorized: write not allowed on this path`); pushes `<= 4 MiB` always proceed to command parsing and report branch-local per-path refusals.

#### Scenario: feature-branch writer admitted past 4 MiB cap while read-only caller refused
- **GIVEN** `main` is read-only for alice and `feat/x` grants alice `write`, while bob has no write rights on any cached branch
- **WHEN** both alice and bob push a pack larger than `4 MiB`
- **THEN** alice's push is admitted past `NO_WRITE_BODY_CAP` for branch-local evaluation on `feat/x`, whereas bob's push is refused pre-body with `403` naming `refs/heads/<default_branch>`
