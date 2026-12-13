# controle-push — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/controle-push/spec.md`, consolidated on December 9, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) and the scenarios of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). Implementation status: **not built** (the gateway still answers `403` to every push); target scenarios `A01`–`A16`, `S01`–`S11`, `M01`–`M14`, `C01`–`C12`, `X01`–`X15`.

## Purpose

Define the checks that the git-acl gateway applies to a `git push` before any write into the upstream repository, the format of refusals, and what these checks do not cover. josh-proxy (the software placed behind the gateway that computes the views) checks nothing before writing, silently ignores a write outside the view (`tests/phase0/scenarios/05-…`), accepts pushes to other branches (16), can overwrite a hidden folder (17), executes the client's push options (18) and can write a push it reports as failed (19): the gateway therefore receives the push itself, checks it entirely, and only then forwards it to josh. The numbers in parentheses refer to the `tests/phase0/scenarios/NN-…` scenarios, which prove the behavior of josh alone.

Terms: the "pack" of a push is the compressed set of objects that `git` sends. The "upstream repository" is the GitHub repository that is authoritative. The "base commit" is the head of `main` of the upstream repository read at the start of the HTTP request that receives the push (a `git push` makes two requests: the reference advertisement, then the sending of the commits); all the roles of the push are computed on it (`resolution-droits` capability). A "modified path" is a file added, modified or deleted by a commit compared to its parent; a rename counts as a deletion plus an addition, except for the requirement "Commit made only of moves". An "exact rename" is a file whose path changes without its content changing in the same commit (`git mv` without modification). "Fast-forward": the new commit extends the current head without rewriting it. A "merge commit" has several parents. A "symbolic link" is a file that points to another path; a "submodule" is a Git repository included in another one. Two names "differ only by case" when only upper and lower case change (`Direction` and `direction`); they "differ only by Unicode form" when the same accented character is encoded in two ways (`é` as a single character, or `e` followed by an accent). On a workstation that does not distinguish case (macOS and Windows by default) or that unifies encodings, these two names designate the same file.

Size units, those of GitHub's documentation: 1 MiB (mebibyte) = 1,048,576 bytes; 1 GiB (gibibyte) = 1,024 MiB = 1,073,741,824 bytes. The size limits on the repository content are GitHub's, neither stricter nor wider (decision D26 of `design.md`); the only limit of our own is 64 KiB per permission file (`format-permissions` capability, D27).

Refusal format, one line per reason, at most 20 lines then `… et N autres` ("… and N others"): `remote: git-acl: refusé : <path> : <code> : <explanation>`. For the codes `branche` and `push-trop-gros`, `<path>` is the name of the pushed reference. The codes are `branche`, `avance-rapide`, `fusion`, `non-autorise`, `format`, `lecteurs-differents`, `fichier-trop-gros`, `push-trop-gros`, `amont`. Reference set: the one in `tests/e2e/SCENARIOS.md`, section 2 (super-admins `antoine` and `etienne`; built-in `@all`; groups `dev`, `rh`, `rh-directors`, `managers`; folders `company-brain/`, `dev/`, `rh/`, `rh/direction/` closed, `rh/archives/confidentiel/` closed, `users/<name>/`, `juridique/`), also described in the `resolution-droits` capability.

## Requirements

### Requirement: Check before write
The gateway SHALL receive the push in a temporary repository, apply all the checks of this capability to each new commit, and only then write the commits into the upstream repository. No write into the upstream repository MUST take place before the end of the checks. The result displayed by `git push` SHALL be that of the write into the upstream repository (requirement "Push result read back from the upstream repository").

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
The temporary repository that receives a push MUST be created for that push only, in a folder of its own, accessible only to the gateway process, and deleted at the end whatever the result (accepted, refused, error, connection cut). No object MUST be shared between the temporary repositories of two pushes by different people, even simultaneous ones.

#### Scenario: folder deleted after a refusal
- **WHEN** bob's push is refused with the code `non-autorise`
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
The first written commit MUST have as parent the base commit H of the checks. While client reads and views stay pinned on H (`vue-filtree` capability), the gateway SHALL forward the write to `refs/heads/main` only, conditioned on `refs/heads/main` still equaling H via `--force-with-lease=refs/heads/main:<H>` (never `--force`) through josh-proxy's unpinned repository address (`<repository>.git`, because `<repository>.git@<H><filter>.git` advertises only `refs/heads/_<H>`). If `main` has changed (advanced or rolled back before the lease check), nothing MUST be written and the push is refused with the code `amont` and the explanation `main a changé pendant le push : faites git pull --rebase puis poussez à nouveau` ("main changed during the push: run git pull --rebase then push again"), without retry; if a positive read-back proves the replayed commit itself landed concurrently (`Observed::Tip` or `Descendant`), the outcome follows read-back truth (`Accepted`). (Known boundary while relaying through josh-proxy r26.08.28: josh's own upstream `git push` omits `--force-with-lease`, leaving a single-round-trip rollback window between Git's ref advertisement check and upstream push until direct upstream push replaces josh writes; concurrent advances remain blocked atomically by upstream's non-fast-forward rule.)

#### Scenario: upstream head unchanged (18)
- **GIVEN** the checks of carole's push on `rh/politique-rh.md` read the head H
- **WHEN** the gateway writes through josh's unpinned repository address with `--force-with-lease=refs/heads/main:<H>` and `main` is still H
- **THEN** the push is accepted and the written commit has H as parent

#### Scenario: upstream head advanced by a hidden commit during the push (18)
- **GIVEN** the checks of carole's push read the head H, then a commit on `rh/direction/`, hidden for her, becomes the head
- **WHEN** the gateway writes with `--force-with-lease=refs/heads/main:<H>`
- **THEN** the write is rejected, the push is refused with the code `amont`, and the upstream repository keeps the hidden commit as head

#### Scenario: upstream head rolled back during the push (#91)
- **GIVEN** the checks of a push read the head H, then `main` is rolled back on upstream to an ancestor of H before the lease check
- **WHEN** the gateway writes with `--force-with-lease=refs/heads/main:<H>`
- **THEN** Git rejects the stale lease `(stale info)`, nothing is written, and if read-back does not observe the replayed commit upstream the push is refused with the code `amont`

#### Scenario: two simultaneous pushes
- **GIVEN** bob pushes on `dev/`; his checks read the head H1
- **WHEN** alice's push is written into the upstream repository (new head H2) before bob's is written
- **THEN** bob's `git push` fails with the code `amont` and nothing of his push is written
- **AND** his next `git pull --rebase` then `git push` succeeds

#### Scenario: right removed during a push
- **GIVEN** the checks of claire's push on `rh/notes.md` read the head H1, where she has `write` on `rh/`
- **WHEN** a commit that removes this right from her becomes the head before the write
- **THEN** the push is refused with the code `amont` and nothing is written

### Requirement: All or nothing
If a single check fails on a single commit of the push, the gateway MUST refuse the whole push and write no commit into the upstream repository. The refusal SHALL list all the reasons found, in the format of this capability, according to the requirement "A single reason per path".

#### Scenario: one faulty commit among three
- **GIVEN** claire pushes three commits; only the second one modifies `dev/choix-tech.md`, where she only has `read`
- **WHEN** she runs `git push`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/choix-tech.md : non-autorise : écriture non autorisée sur ce chemin`
- **AND** the upstream repository has received none of the three commits

### Requirement: A single reason per path
For each pushed path, the gateway SHALL report at most one reason: the first that applies in this order, `non-autorise` (requirements "Rights required to write", "Paths close to…" and "Case variants…"), then `format` for a reserved name (`format-permissions` capability), then the other checks. The same-readers check MUST only be performed, and its reason returned, if the push contains no `non-autorise` refusal.

#### Scenario: case variant of .permissions in a writable folder
- **GIVEN** `dev/.permissions` exists and alice is `admin` on `dev/`
- **WHEN** alice pushes `dev/.Permissions`
- **THEN** the push is refused with a single line: `remote: git-acl: refusé : dev/.Permissions : format : nom réservé, seul .permissions (en minuscules) est accepté`

#### Scenario: case variant of .permissions in a hidden folder
- **WHEN** claire, who does not see `rh/direction/`, pushes `rh/direction/.Permissions`
- **THEN** the push is refused with a single line, with the code `non-autorise`

### Requirement: main branch only
The push SHALL only be able to update `refs/heads/main`. Updating, creating or deleting another branch, pushing a tag, or deleting `main` MUST be refused by the gateway with the code `branche`, without forwarding anything to josh-proxy: josh accepts a push to another existing branch, even through an address limited to `main` (scenario 16).

#### Scenario: new branch refused
- **WHEN** alice runs `git push origin HEAD:refs/heads/essai`
- **THEN** the push is refused with `remote: git-acl: refusé : refs/heads/essai : branche : seule la branche main est acceptée au MVP` ("only the main branch is accepted in the MVP")

#### Scenario: existing branch of the upstream repository (16)
- **GIVEN** the upstream repository contains a branch `brouillon`, which the gateway does not advertise
- **WHEN** bob runs `git push origin HEAD:refs/heads/brouillon`
- **THEN** the push is refused with the code `branche` and the `brouillon` branch of the upstream repository is unchanged

#### Scenario: tag refused
- **WHEN** bob runs `git push origin v2`
- **THEN** the push is refused with the code `branche`

### Requirement: Fast-forward only
The new head commit MUST descend from the head of `main` in the person's view at the base commit; otherwise the push is refused with the code `avance-rapide` and the explanation `faites git pull --rebase puis poussez à nouveau` ("run git pull --rebase then push again"). A forced push (`--force`) MUST be refused in the same way.

#### Scenario: view behind
- **GIVEN** alice pushed a change of `dev/choix-tech.md` after bob's last `git pull`
- **WHEN** bob pushes a commit made on the old head
- **THEN** the push is refused with the code `avance-rapide`

#### Scenario: invisible commit arrived in the meantime (04)
- **GIVEN** carole pushed a change of `rh/direction/grille-salaires.md` after bob's last `git pull`
- **WHEN** bob pushes a commit on `dev/`
- **THEN** the push is accepted, since the head of bob's view has not changed, and carole's commit is the parent of bob's commit in the upstream repository

### Requirement: Linear history
Each new commit MUST have exactly one parent. A merge commit MUST be refused with the code `fusion` and the explanation `refaites votre travail avec git pull --rebase` ("redo your work with git pull --rebase"), because a merge can reveal content prior to a grant (`vue-filtree` capability).

#### Scenario: git pull without rebase then push
- **GIVEN** bob ran `git pull` without `--rebase`, which created a merge commit
- **WHEN** he runs `git push`
- **THEN** the push is refused with the code `fusion`

### Requirement: Rights required to write
Each modified path MUST respect, in the permissions state of the base commit: role at least `write` for an ordinary file; role `admin` on D for `D/.permissions`; super-admin for any file under `.org/`. Otherwise the path is an unauthorized write.

#### Scenario: folder admin
- **WHEN** alice, `admin` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is accepted and julien has `write` on `dev/` at the next operation

#### Scenario: creation of a protected subfolder
- **WHEN** carole, `admin` on `rh/`, creates `rh/enquetes/.permissions` with `inherit: false` and `"carole": admin`
- **THEN** the push is accepted, since her role on `rh/enquetes/` is `admin` by inheritance at the base commit

#### Scenario: super-admin who modifies a group
- **WHEN** etienne adds `julien` to `members` of `.org/groups/rh.yaml` and pushes
- **THEN** the push is accepted

### Requirement: Single refusal for unauthorized writes
Any unauthorized write MUST be refused with the code `non-autorise` and the explanation `écriture non autorisée sur ce chemin` ("write not allowed on this path"), identical whatever the role held (`none`, `read`, `write`), whether the path exists or not, and whatever the file (ordinary, `.permissions`, `.org/`). It MUST NOT be silently ignored. This code and this message say neither the role nor whether the path exists (limit: requirement "Hidden name guessable by whoever writes in the folder").

#### Scenario: write into a hidden folder (05)
- **GIVEN** bob does not see `rh/direction/`
- **WHEN** he creates `rh/direction/x.md` in his clone and pushes
- **THEN** the push is refused with `remote: git-acl: refusé : rh/direction/x.md : non-autorise : écriture non autorisée sur ce chemin`
- **AND** the upstream repository is not modified and his clone does not diverge

#### Scenario: same answer for a folder that does not exist
- **WHEN** bob, `read` on `rh/`, creates `rh/nimportequoi/x.md` and pushes
- **THEN** the push is refused with exactly the same line, except for the path: `remote: git-acl: refusé : rh/nimportequoi/x.md : non-autorise : écriture non autorisée sur ce chemin`

#### Scenario: reader who modifies
- **WHEN** julien, `read` on `rh/`, pushes a modification of `rh/politique-rh.md`
- **THEN** the push is refused with the code `non-autorise`

#### Scenario: write member who changes the permissions
- **WHEN** bob, `write` on `dev/`, pushes a `dev/.permissions` that adds `"julien": write`
- **THEN** the push is refused with `remote: git-acl: refusé : dev/.permissions : non-autorise : écriture non autorisée sur ce chemin`

#### Scenario: non-super-admin who modifies .org
- **WHEN** carole adds `julien` to `.org/groups/rh.yaml`, or alice creates `.org/groups/plateforme.yaml`, and pushes
- **THEN** the push is refused with the code `non-autorise`

#### Scenario: modification of a readable file and of an invisible file
- **GIVEN** the variant without `@all` at the root: `prestataire` writes `company-brain/` and does not see `.org/`
- **WHEN** they push a commit that modifies `company-brain/SKILL.md` and `.org/users.yaml` (existing file, absent from their view)
- **THEN** the whole push is refused, with a `non-autorise` line for each of the two paths
- **AND** nothing is written into the upstream repository

### Requirement: Hidden name guessable by whoever writes in the folder
The product MUST NOT promise that a refusal never reveals the existence of a hidden name: a person who has the right to write in a folder can test whether a hidden name exists in that folder, since pushing to a free name is accepted and pushing to a hidden name is refused. They can do so without writing anything, by adding to the same push a path that is certain to be refused. This is inherent to the checking of writes; the documentation SHALL say so.

#### Scenario: claire tests a name in rh/
- **GIVEN** claire has `write` on `rh/` and does not see `rh/direction/`
- **WHEN** she pushes `rh/direction/x.md`, then `rh/zzz/x.md`
- **THEN** the first push is refused with the code `non-autorise` and the second is accepted: claire knows that `rh/direction` exists and is closed to her

#### Scenario: test without writing anything
- **GIVEN** claire only has `read` on `dev/`
- **WHEN** she pushes a commit that modifies `dev/x.md` and creates `rh/zzz/x.md`, then another that modifies `dev/x.md` and creates `rh/direction/x.md`
- **THEN** both pushes are refused and nothing is written
- **AND** the first refusal has only one line (`dev/x.md`), the second has two

### Requirement: Paths close to a repository path refused
A pushed path MUST be refused with the code `non-autorise` and the single explanation for unauthorized writes if it or one of its parent folders is equal to a path of the upstream repository that the person cannot read, or if it contains such a path. josh can indeed accept a file with the name of a hidden folder and overwrite that folder (scenario 17).

#### Scenario: file with the name of a hidden folder (17)
- **GIVEN** claire has `write` on `rh/` and does not see `rh/direction/`
- **WHEN** she pushes a file named `rh/direction`
- **THEN** the push is refused with `remote: git-acl: refusé : rh/direction : non-autorise : écriture non autorisée sur ce chemin`
- **AND** `rh/direction/` and its content stay intact in the upstream repository

### Requirement: Case variants of an existing path refused
A pushed path MUST be refused with the code `non-autorise` and the single explanation for unauthorized writes if it or one of its parent folders differs from a path of the upstream repository, readable or not, only by case or Unicode form. This rule does not target a file name that differs from `.permissions` only by case: it is refused with the code `format` (`format-permissions` capability, requirement "A single reason per path").

#### Scenario: case variant of a hidden folder (17)
- **WHEN** claire pushes `rh/Direction/plan.md`
- **THEN** the push is refused with the same `non-autorise` explanation, since the parent folder `rh/Direction` differs from `rh/direction` only by case

#### Scenario: case variant of a readable file
- **GIVEN** `rh/politique-rh.md` exists and claire has `write` on `rh/`
- **WHEN** claire pushes `rh/Politique-RH.md`
- **THEN** the push is refused with the code `non-autorise`

### Requirement: Ambiguous names, symbolic links and submodules refused
Two paths of the same push that differ only by case or Unicode form MUST be refused with the code `format` and the explanation `nom ambigu` ("ambiguous name"). Symbolic links and submodules (the `.gitmodules` file included) MUST be refused everywhere with the code `format` and the explanation `liens symboliques et sous-modules refusés` ("symbolic links and submodules refused"). josh forwards a symbolic link as is and silently ignores the entry of a submodule (scenario 17).

#### Scenario: two names that differ only by case
- **WHEN** bob pushes in the same push `dev/Notes.md` and `dev/notes.md`, absent from the upstream repository
- **THEN** the push is refused with the code `format` and the explanation `nom ambigu`

#### Scenario: symbolic link refused (17)
- **WHEN** bob pushes `dev/lien` which points to `../rh/direction/grille-salaires.md`
- **THEN** the push is refused with the code `format` and the explanation `liens symboliques et sous-modules refusés`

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
The paths modified by the same commit MUST have the same readers in the sense of the `resolution-droits` capability, computed in the permissions state produced by that commit; otherwise refusal with the code `lecteurs-differents` and the explanation `séparez ce commit par dossier ; pour déplacer un fichier, renommez-le seul (git mv) puis modifiez-le dans un commit suivant` ("split this commit by folder; to move a file, rename it alone (git mv) then modify it in a following commit"). Only exception: the requirement "Commit made only of moves". This check protects the commit message.

#### Scenario: open folder and personal folder in the same commit
- **GIVEN** `dev/` has the readers (true, {}) and `users/alice/` (false, {alice, antoine, etienne})
- **WHEN** etienne pushes a commit that modifies `dev/notes.md` and `users/alice/notes.md`
- **THEN** the push is refused with the code `lecteurs-differents`, even for a super-admin

#### Scenario: HR policy and salary grid in the same commit
- **GIVEN** `rh/` has the readers (true, {}) and `rh/direction/` (false, {antoine, carole, etienne})
- **WHEN** carole pushes a commit that modifies `rh/politique-rh.md` and `rh/direction/grille-salaires.md`
- **THEN** the push is refused with `remote: git-acl: refusé : rh/direction/grille-salaires.md : lecteurs-differents : séparez ce commit par dossier ; pour déplacer un fichier, renommez-le seul (git mv) puis modifiez-le dans un commit suivant`
- **AND** the same work pushed in two commits, one per folder, is accepted

#### Scenario: move with modification into a closed folder
- **WHEN** carole moves `rh/notes-direction.md` to `rh/direction/notes.md` and modifies its content in the same commit, then pushes
- **THEN** the push is refused with the code `lecteurs-differents` and the explanation that says to rename first, alone, then modify in a following commit
- **AND** a first commit that only does `git mv rh/notes-direction.md rh/direction/notes.md`, followed by a second one that modifies `rh/direction/notes.md`, is accepted (requirement "Commit made only of moves")

#### Scenario: folders with the same readers
- **WHEN** etienne pushes a commit that modifies `dev/choix-tech.md` and `rh/politique-rh.md`
- **THEN** the push is accepted, since both paths have the readers (true, {})

#### Scenario: closing a folder and another change in the same commit
- **WHEN** carole pushes a commit that creates `rh/enquetes/.permissions` (`inherit: false`, `"carole": admin`) and modifies `rh/politique-rh.md`
- **THEN** the push is refused with the code `lecteurs-differents`, since in the state produced by this commit `rh/enquetes/` has the readers (false, {antoine, carole, etienne})

### Requirement: Different-readers reason without leak
The `lecteurs-differents` reason MUST only be returned for a push without any `non-autorise` refusal (requirement "A single reason per path"): each modified path is then a path that the person can write, and therefore read, at the base commit. The line SHALL cite the first modified path of the commit in byte order, and it alone. Otherwise, mixing a free path and a hidden path would give an answer different from that of a mix of two free paths.

#### Scenario: hidden path or free path mixed with a writable path
- **GIVEN** bob reads `rh/` without writing it, writes `dev/` and does not see `rh/direction/`
- **WHEN** he pushes a commit that modifies `dev/a.md` and creates `rh/direction/x.md`, then a commit that modifies `dev/a.md` and creates `rh/zzz/x.md`
- **THEN** both pushes are refused with a single line, `non-autorise`, on the path under `rh/`, without a `lecteurs-differents` line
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
- **THEN** the push is refused with the code `lecteurs-differents`, since the readers of `rh/` are not included in those of `rh/direction/`

#### Scenario: renames towards destinations with different readers
- **GIVEN** etienne, super-admin, can write everywhere
- **WHEN** he pushes a commit that only does two exact renames, `rh/a.md` to `rh/direction/a.md` and `rh/b.md` to `dev/b.md`
- **THEN** the push is refused with the code `lecteurs-differents`: each destination has readers included in those of its source, but the two destinations do not have the same readers, and the commit message would be visible to the readers of `dev/` who do not read `rh/direction/`

#### Scenario: rename accompanied by another change
- **WHEN** carole pushes a commit that does `git mv rh/notes-direction.md rh/direction/notes.md` and modifies `rh/politique-rh.md`
- **THEN** the push is refused with the code `lecteurs-differents`, since not all the changes of the commit are exact renames

### Requirement: Hidden content preserved
A push MUST NOT modify a path outside the person's view. Deleting all the visible content of a folder SHALL leave its hidden subfolders intact.

#### Scenario: deletion of a folder that contains a hidden subfolder (05)
- **GIVEN** a folder `rh/archives/`, without `.permissions`, contains `2025.md` and a subfolder `rh/archives/confidentiel/` with `inherit: false` that claire does not see
- **WHEN** claire, `write` on `rh/`, runs `git rm -r rh/archives` then pushes
- **THEN** the push is accepted and `rh/archives/2025.md` is deleted in the upstream repository
- **AND** `rh/archives/confidentiel/` and its content stay intact in the upstream repository

### Requirement: Upstream repository refusal
If the upstream repository or josh-proxy refuses the write (outage, GitHub rule), the gateway MUST refuse the push with the code `amont` and the fixed explanation `le dépôt amont a refusé l'écriture : réessayez après git pull --rebase` ("the upstream repository refused the write: try again after git pull --rebase"), without automatic retry. It MUST NOT relay the text of this refusal, which can contain the filter (hence hidden names) or branch names; the log only keeps its code. No partial commit MUST remain written.

#### Scenario: GitHub rule that refuses
- **GIVEN** a GitHub rule refuses writes on `main` during a maintenance
- **WHEN** bob pushes an authorized change of `dev/choix-tech.md`
- **THEN** `git push` fails with the code `amont` and the fixed explanation, without the text returned by GitHub or by josh-proxy, nor the service token
- **AND** the log contains the code `amont` and not this text

### Requirement: Push result read back from the upstream repository
A push that josh-proxy reports as failed may have been written (scenario 19). After each write attempt, the gateway MUST read back the head of `main` of the upstream repository and deduce from it the result announced to the client, never from josh's return code alone: succeeded if the pushed commit is in the person's view for that head; refused (code `amont`) if the head is still the base commit; otherwise refused with the code `amont` and an alert log.

#### Scenario: push written despite a failure reported by josh (19)
- **GIVEN** josh-proxy returns an error after having written bob's commit into the upstream repository
- **WHEN** the gateway reads back the head of `main`
- **THEN** bob's `git push` succeeds, and a `git fetch` by bob receives no new commit

#### Scenario: real failure
- **GIVEN** josh-proxy returns an error and the head of `main` is still the base commit
- **WHEN** the gateway reads back the head
- **THEN** bob's `git push` fails with the code `amont` and nothing is written

### Requirement: Messages without leak
No refusal, format error or unavailability message MUST name a path, a group or a file that the requester cannot read. The path cited in a push refusal is always a path that the person pushed themselves; a message that cites another file (for example `groupe « rh-directors » encore utilisé par rh/direction/.permissions`) is only possible for a super-admin, who reads everything.

#### Scenario: refusal of a push outside the view
- **WHEN** bob pushes `rh/direction/notes.md`
- **THEN** the message cites `rh/direction/notes.md` but does not say whether this folder exists nor who reads it

### Requirement: File size limited as on GitHub
A path for which a new commit of the push contains a version of more than 100 MiB (104,857,600 bytes), the threshold at which GitHub refuses a file, MUST be refused with the code `fichier-trop-gros` and the explanation `fichier de plus de 100 Mio, refusé par GitHub (Git LFS non pris en charge)` ("file of more than 100 MiB, refused by GitHub (Git LFS not supported)"), without writing anything. The gateway performs this check itself: it does not relay the text of an upstream refusal. A file of 100 MiB or less SHALL be accepted without warning.

#### Scenario: file just above the threshold
- **WHEN** bob pushes a commit that adds `dev/demo.mp4` of 104,857,601 bytes (100 MiB and 1 byte)
- **THEN** the push is refused with `remote: git-acl: refusé : dev/demo.mp4 : fichier-trop-gros : fichier de plus de 100 Mio, refusé par GitHub (Git LFS non pris en charge)`
- **AND** the upstream repository is not modified

#### Scenario: file at the threshold accepted
- **WHEN** bob pushes a commit that adds `dev/demo.mp4` of 104,857,600 bytes (exactly 100 MiB)
- **THEN** the push is accepted, without a warning message from the gateway

#### Scenario: big file added then deleted in the same push
- **WHEN** bob pushes two commits: the first adds `dev/demo.mp4` of 150 MiB, the second deletes it
- **THEN** the push is refused with the code `fichier-trop-gros` on `dev/demo.mp4`, since GitHub would refuse the file present in the first commit

#### Scenario: big file in a hidden folder
- **WHEN** claire, who does not see `rh/direction/`, pushes `rh/direction/x.bin` of 150 MiB
- **THEN** the push is refused with a single line, with the code `non-autorise` (requirement "A single reason per path")

### Requirement: Push size limited as on GitHub
A push whose received pack (compressed objects sent by `git`) exceeds 2 GiB (2,147,483,648 bytes), GitHub's limit for a push, MUST be refused with the code `push-trop-gros` and the explanation `push de plus de 2 Gio, refusé par GitHub : poussez en plusieurs fois` ("push of more than 2 GiB, refused by GitHub: push in several steps"), without writing anything into the upstream repository. The bytes received beyond this threshold MUST NOT be stored in the temporary repository. A pack of 2 GiB or less SHALL be checked normally.

#### Scenario: push just above the threshold
- **WHEN** bob pushes at once commits on `dev/` whose pack is 2 GiB and 1 MiB, each file being smaller than 100 MiB
- **THEN** the push is refused with the single line `remote: git-acl: refusé : refs/heads/main : push-trop-gros : push de plus de 2 Gio, refusé par GitHub : poussez en plusieurs fois`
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
The gateway SHALL forward the author and the committer of each commit as they are, without comparing them to the authenticated identity; the reliable record of who pushed is its log (`image-deployable` capability). A commit written outside the gateway, only possible if an administrator of the GitHub repository lifts the branch rule of `main` (`image-deployable` capability), escapes all the checks of this capability.

#### Scenario: declared author different
- **WHEN** bob pushes a commit whose declared author is "Carole Petit"
- **THEN** the push is processed according to bob's rights, the author "Carole Petit" is kept, and the log records `bob` as the author of the push


### Requirement: Format and priority of refusals
Each push refusal SHALL be written `remote: git-acl: refusé : <path> : <code> : <explanation>`, one line per reason. For the same path, the gateway MUST apply the strict priority `non-autorise` > `format` > `lecteurs-differents`: a path that the person cannot write never receives `format`; a push that contains at least one `non-autorise` refusal never receives `lecteurs-differents`. No refusal MUST reveal the existence, the name or the readers of a path, a group or a file that the person does not read (zero information leak). Decision: [ADR-002](../../../docs/adr/ADR-002-controle-push.md).

#### Scenario: non-admin who pushes a broken .permissions (M13)
- **WHEN** bob, `read` on `rh/`, pushes a `rh/.permissions` with broken YAML
- **THEN** the push is refused with the single line `remote: git-acl: refusé : rh/.permissions : non-autorise : écriture non autorisée sur ce chemin`, without a `format` line

#### Scenario: forbidden path and mixed commit (M07)
- **WHEN** bob pushes a commit that modifies `dev/notes.md` (`write`) and `rh/politique-rh.md` (`read`)
- **THEN** the push is refused with a single `non-autorise` line on `rh/politique-rh.md`, never `lecteurs-differents`

#### Scenario: same answer for a hidden folder and a non-existent folder (A11, A12)
- **WHEN** bob creates `rh/direction/x.md` (hidden), then `rh/nimportequoi/x.md` (non-existent), and pushes each
- **THEN** both refusals have exactly the same code and the same explanation, except for the path
