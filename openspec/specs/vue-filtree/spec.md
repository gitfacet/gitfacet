# vue-filtree — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/vue-filtree/spec.md`, consolidated on December 9, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) and the scenarios of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md). Implementation status: filtered read in place in `server/` with branch-local heads, pinned views and first-parent cut-in-time checks; scenarios `L01`–`L14`, `X13`, `X14`.

## Purpose

Define what an identity receives when it reads the repository with `git clone`, `git fetch` or `git pull` through the gateway: which branch references, which files, which commits, which objects, since when, and what happens when a right is granted or removed. Also state what the product cannot guarantee on the person's workstation.

Terms: a "move" is, in a commit on branch `B`, a file whose path changes without its content changing (exact rename, `git mv` without modification); a moved folder counts as one move per file. A Git "object" is an element stored in a repository (file content, listing of a folder, commit); its "identifier" is a 40-character fingerprint computed on its content. The "view" of an identity is the filtered repository it receives; its commits have identifiers specific to the view and may differ from the identifiers in every other view. FacetEngine is the software placed behind the gateway that computes the views; a "filter" is the expression that tells it what to keep. The "permissions state" of a commit is the content of its permission files (`.org/` and the `.permissions`); the permissions states of branch `B` are read by following the first parent of each commit, from the root of that branch's history to its head. A "folder with its own permissions" is a folder that carries a `.permissions` in at least one permissions state of this history, even if it no longer carries one at the head. A "period" of an identity's filter starts at each commit where a new path becomes visible to it. A "closed folder" is a folder whose `.permissions` contains `inherit: false`. "Fast-forward": the new version extends the history already received without rewriting it. "Forced update": the received history is replaced. A "Git operation" is a complete `clone`, `fetch` or `push` (`resolution-droits` capability). HTTP codes cited: 403 forbidden, 404 not found, 503 service unavailable.

The numbers in parentheses refer to `tests/phase0/scenarios/NN-…`. Reference set: the one in `tests/e2e/SCENARIOS.md`, section 2 (repository admins `antoine` and `etienne`; built-in `@all`; groups `dev`, `rh`, `rh-directors`, `managers`; folders `company-brain/`, `dev/`, `rh/`, `rh/direction/` closed, `rh/archives/confidentiel/` closed, `users/<name>/`, `juridique/`), also described in the `resolution-droits` capability. Repository address in the examples: `https://git.acme.test/company-brain.git`.

## Requirements

### Requirement: Single repository address
The gateway SHALL serve the repository at the single address `/<repository>.git`, where `<repository>` is the value of `GITACL_REPO` (for example `/acme/company-brain.git`). Any address that starts with `/<repository>.git` without being one of the three Git addresses of the requirement "Served addresses" (`image-deployable` capability), including a legacy filter syntax (`:/`, `::`, `:[`) and Git LFS (`/<repository>.git/info/lfs/…`), MUST receive HTTP 404 after authentication (HTTP 401 without a valid token).

#### Scenario: filter chosen in the address (10)
- **WHEN** alice runs `git clone https://git.acme.test/company-brain.git:/.git` with a valid token
- **THEN** the gateway answers HTTP 404 and `git` displays `repository not found`

### Requirement: Git LFS is unavailable in V1
The gateway MUST NOT implement Git LFS in V1. Requests below `/<repository>.git/info/lfs/` MUST receive HTTP 404. A Git LFS pointer committed through ordinary Git is treated as a normal text file and follows the same visibility and history rules as every other file.

#### Scenario: LFS endpoint refused
- **WHEN** bob requests `/<repository>.git/info/lfs/objects/batch` with a valid token
- **THEN** the gateway answers HTTP 404 and does not contact an object store

### Requirement: Branch refs only (refs/heads/*)
The gateway SHALL build its reference list from authorized `refs/heads/*` heads rather than exposing the upstream namespace. It SHALL emit `HEAD` with `symref=HEAD:refs/heads/<default_branch>` only when the default branch is visible, followed by lexicographically sorted visible `refs/heads/<B>` lines. Tags and every non-head reference MUST remain invisible and impossible to request. The default branch remains `main` unless tenant configuration supplies another validated default.

#### Scenario: visible branch advertisement
- **GIVEN** the upstream contains `main`, `feat/x`, hidden `secret`, and tag `v1`
- **WHEN** bob runs `git ls-remote https://git.acme.test/company-brain.git`
- **THEN** the output contains only the visible head lines, `HEAD` only when `main` is visible, and no tag

#### Scenario: hidden branch name is not advertised
- **GIVEN** `secret` exists upstream but bob has no listed identity or read view at its head
- **WHEN** bob runs `git ls-remote`
- **THEN** `secret` is absent and no response reveals its OID or history

### Requirement: Visibility rule
A path SHALL be visible in a commit of an identity's branch view if and only if it has the right to read it in that branch's permission state and all following valid states up to that branch head, and it is not masked as the old path of a moved file. The gateway MUST evaluate `.org/identities.yaml` v3 or the `.org/users.yaml` v2 fallback, `.org/groups/*.yaml`, and every `**/.permissions` file at that branch's current head `H_B`; no directory or permission state may be borrowed from `main` or another branch. `acl.resolve_person(claimed)` SHALL be performed at `H_B` before the view is compiled.

If resolution is `Unlisted` or `NameTaken` on branch `B`, `B` MUST be omitted without revealing the branch. If every served branch rejects the caller this way, the gateway returns `403 ACCESS_DENIED`. If the caller is listed on at least one branch but every listed branch computes an empty view (`None`), it returns `403 git-acl: no access to this repository`. `NameTaken` on one branch does not fail a branch that resolves cleanly elsewhere.

#### Scenario: permissions carried by a feature branch
- **GIVEN** `main` removes alice from `.org/identities.yaml` but `feat/x` still lists alice and carries a readable folder
- **WHEN** alice fetches
- **THEN** `feat/x` may be advertised and served according to its own head, while `main` is omitted

#### Scenario: directory failure on one branch
- **GIVEN** `feat/broken` has deterministic invalid rules and `main` is valid and visible
- **WHEN** bob runs `git ls-remote`
- **THEN** `feat/broken` is omitted, `main` is advertised, and the log contains `ALERT branch rules unavailable` without paths or identities

#### Scenario: carole becomes HR director (06)
- **GIVEN** carole is added to `.org/groups/rh-directors.yaml` at commit G, while `rh/direction/grille-salaires.md` already has three versions
- **WHEN** carole clones
- **THEN** `git log -- rh/direction` starts at commit G and only shows the version present at G
- **AND** no local object contains the two earlier versions, nor the message of a commit that only touched `rh/direction/` before G

#### Scenario: closed folder deleted
- **GIVEN** `rh/direction/` (with `inherit: false`) had three versions of `grille-salaires.md`, then carole deletes the whole folder at commit S
- **WHEN** claire, who reads `rh/` but never read `rh/direction/`, clones
- **THEN** no object of her clone contains a version of `grille-salaires.md` nor the name `direction` under `rh/`

#### Scenario: .permissions of a closed folder deleted
- **GIVEN** carole only deletes `rh/direction/.permissions` at commit S, which opens `rh/direction/` to `@all` by inheritance from `rh/`
- **WHEN** claire clones
- **THEN** `rh/direction/` appears from commit S, in its state at S
- **AND** no version of its content prior to S, nor any message of an earlier commit that only touched this folder, is present

#### Scenario: closed folder renamed
- **GIVEN** carole renames `rh/direction/` to `rh/comite/` at commit S, `.permissions` included
- **WHEN** claire clones
- **THEN** neither `rh/direction/` nor `rh/comite/` appear in any commit of her view

#### Scenario: closed folder opened
- **GIVEN** carole replaces `inherit: false` with `inherit: true` in `rh/direction/.permissions` at commit O
- **WHEN** claire clones
- **THEN** `rh/direction/` appears from commit O only, in its state at O

#### Scenario: grant, revocation then new grant (13)
- **GIVEN** carole reads `rh/direction/` from commit G1, is removed from it at commit R, then is put back at commit G2
- **WHEN** carole clones
- **THEN** `rh/direction/` appears at commit G2, in its state at G2
- **AND** no commit of `rh/direction/` prior to G2 is present: neither content of the period G1 to R, nor the message of a commit from G1 to G2; a file written between R and G2 and still present at G2 only appears in its state at G2

### Requirement: Content of the view
The view SHALL contain the paths visible according to the visibility rule, at their real paths, plus `.org/` if the identity reads the root `/` (`resolution-droits` capability), in each commit from the first valid permissions state of the history (`resolution-droits` capability). It MUST NOT contain any object of a non-visible path: neither content, nor file or folder name, nor the message of a commit that only touches non-visible paths.

#### Scenario: claire's view (01, 02)
- **WHEN** claire clones
- **THEN** her clone contains `/.permissions`, `.org/…`, `company-brain/…`, `dev/…`, `rh/.permissions` and `rh/politique-rh.md`
- **AND** the list of all the objects of her clone (`git rev-list --all --objects`) contains no path under `rh/direction/`, and no local object contains the text of `grille-salaires.md`

#### Scenario: entirely hidden commit (03)
- **GIVEN** carole made a commit that only modifies `rh/direction/grille-salaires.md`
- **WHEN** bob runs `git log`
- **THEN** this commit and its message do not appear

### Requirement: Mixed commit visible in full
A commit that modifies at least one visible path SHALL appear, reduced to its visible changes, with its original message, author and date. The product MUST NOT promise that such a message reveals nothing: `controle-push` only compares the readers of the moment, so an accepted commit becomes mixed after a later restriction or move; outside the gateway, the branch rule prevents creating them, unless lifted by an administrator of the repository. When an identity's filter has no temporal access bound crossed by the merge commit, an upstream emergency merge commit is treated as a mixed commit and is filtered by the paths visible in the resulting view; when a merge commit is later than the oldest bound of an identity's filter, the gateway fails closed with HTTP 503 per `"Linear history required for the cut"`. A neutral message may therefore remain visible when the same commit also changes a visible path; V1 does not promise that a hidden folder name can never appear in a historical commit message.

#### Scenario: mixed commit made outside the gateway, residual case (03)
- **GIVEN** an administrator of the GitHub repository lifted the branch rule of `main`, then a repository admin made directly on GitHub a commit "révision salaires et ADR" ("salary revision and ADR") that modifies `rh/direction/grille-salaires.md` and `dev/choix-tech.md`
- **WHEN** bob runs `git log -p`
- **THEN** he sees the message "révision salaires et ADR", the author, the date, and only the change of `dev/choix-tech.md`

#### Scenario: accepted commit that became mixed after a move (21)
- **GIVEN** a commit "secret v3 et autre" ("secret v3 and other"), accepted at push time because `dev/secret.md` and `dev/autre.md` had the same readers, then the move of `dev/secret.md` to `rh/direction/` at commit C
- **WHEN** bob, who does not read `rh/direction/`, runs `git log -p`
- **THEN** he sees this commit with its message "secret v3 et autre", reduced to the change of `dev/autre.md`

#### Scenario: upstream emergency merge is mixed
- **GIVEN** an administrator temporarily bypasses the upstream branch rule and creates a merge commit that changes one visible file and one hidden file, and `bob` has no temporal access bound crossed by that merge commit
- **WHEN** bob reads the resulting view
- **THEN** the merge commit remains as a mixed commit with its original message and metadata, and only the visible change is present

### Requirement: Served view consistent with the permissions computation
The view served by a request MUST be the view of the exact branch head `H_B` whose rules and periods were computed for that branch. The gateway SHALL open `facets.git` with `GIT_NAMESPACE=facets/<filter_hash>` only after the Freshness Gate validates H_B and the facet metadata. A branch may advance after its advertisement, but a pack request MUST revalidate its wants against the fresh branch snapshot and either serve the still-authorized namespace or return HTTP 503 `git-acl: view changed, retry the command`. It MUST NOT serve a newer branch head with periods computed at an older head.

#### Scenario: view pinned to one branch head
- **GIVEN** bob receives `feat/x` at `H1` and a commit `H2` lands on `feat/x` before the pack request
- **WHEN** the arrival check finds that the permissions changed and the old view is no longer authorized
- **THEN** the pack request returns 503 with `Retry-After: 1` and sends no newly hidden object

#### Scenario: independent branch advance
- **GIVEN** `main` advances without changing permissions and bob fetches `feat/x`
- **WHEN** `feat/x` remains at `H1`
- **THEN** the pinned `feat/x` view is served and no `main` object is included

#### Scenario: view pinned on the head of the computation (18)
- **GIVEN** a request by bob read the head H1 and computed bob's filter on H1
- **WHEN** a commit H2 arrives on `main` during this request, before the view is served
- **THEN** bob receives the view of H1, with the same head identifier as a clone made when `main` was H1, and nothing of H2

#### Scenario: right removed during a clone
- **GIVEN** the gateway computed carole's filter on the head H1, where she reads `rh/direction/`
- **WHEN** a commit H2 that removes her from `rh-directors` arrives on `main` before the view is served to her
- **THEN** carole receives the view of H1, or a refusal if her object request arrives after the gateway has read H2
- **AND** she never receives content of `rh/direction/` modified after H1

### Requirement: No object obtained by its identifier
An object request (`POST git-upload-pack` want) MUST equal an exact authorized view tip advertised or recomputed for a visible `refs/heads/<B>` branch per `"Announcement and arrival authorization"`, never a non-tip ancestor, an arbitrary reachable commit, or an object from a hidden branch. Any other identifier MUST be refused (`403 git-acl: unadvertised object`), even if the requester knows the identifier of a hidden object or an upstream commit.

#### Scenario: direct request for a hidden object (12)
- **GIVEN** bob knows the identifier of an old content of `rh/direction/grille-salaires.md` and that of a commit of the upstream repository
- **WHEN** he runs `git fetch origin <identifier>` for each
- **THEN** both requests fail (`not our ref` or `unadvertised object`) and no object is received

#### Scenario: direct request for a non-tip ancestor or hidden-branch tip
- **GIVEN** `feat/x` is visible to bob at view tip `V_feat` (with parent commit `P_feat`), and hidden branch `secret` is at view tip `V_secret`
- **WHEN** bob sends `POST git-upload-pack` requesting `P_feat` or `V_secret`
- **THEN** the gateway refuses the request with HTTP 403 `git-acl: unadvertised object` and sends no object

### Requirement: Invalid permissions states in the history
For the visibility rule, in an invalid permissions state (refused by the `format-permissions` capability) that is not the head, an identity SHALL read a path if and only if it reads it in the previous valid state **and** in the next valid state; without a previous valid state, it reads nothing. This is a second-line defense: such a state can only arise outside the gateway, if the branch rule of the upstream repository is lifted. An invalid head falls under the `format-permissions` capability.

#### Scenario: mistake fixed on GitHub while the rule is lifted
- **GIVEN** bob reads `dev/` since the first commit; an administrator of the GitHub repository lifts the branch rule, a repository admin pushes on GitHub an invalid `dev/.permissions` at commit X, then fixes it at commit Y
- **WHEN** bob clones after Y
- **THEN** his view of `dev/` starts at the first commit and contains the commits X and Y, without a cut

#### Scenario: old history in an unsupported format
- **GIVEN** old commits of a repository contain unreadable permission files (broken YAML, unknown key)
- **WHEN** the gateway computes the views
- **THEN** these states give no right, and each view starts at the earliest at the first valid state
- **AND** `.org/` too only appears from that state
- **AND** a state in the historical v2 format (`files:`, `push_mode`, `history_on_grant`, `owners`) is not invalid on read: it falls under read compatibility (`format-permissions` capability)

#### Scenario: already used repository put into service
- **GIVEN** an existing repository of 300 commits, without any permission file, receives at commit M the migration commit that adds `.org/` and the `.permissions`
- **WHEN** bob clones through the gateway
- **THEN** his view starts at commit M: none of the 300 earlier commits, nor their messages, appear in it

#### Scenario: already used repository with a rename and a merge before the migration
- **GIVEN** an existing repository whose history prior to the migration commit M contains an exact rename of `dev/a.md` to `rh/a.md`, then a merge commit
- **WHEN** bob, who reads `dev/` but not `rh/` from M, clones through the gateway
- **THEN** the rename is not retained (no right before M), his filter has no bound prior to M, and his view is served without a 503 refusal
- **AND** his view starts at commit M

### Requirement: Fast-forward on grant
When an identity receives a right on a path it was not reading, an existing clone SHALL advance by fast-forward: the commits already received keep their identifiers and `git pull --ff-only` succeeds, including after several successive grants.

#### Scenario: clone prior to the grant (06)
- **GIVEN** zoé cloned before receiving `read` on `rh/direction/` at commit G
- **WHEN** she runs `git pull --ff-only`
- **THEN** the command succeeds, the old head of her clone becomes the parent of commit G of her view, and her clone has the same head as a fresh clone

### Requirement: Revocation
When a read right is removed, including by the person themselves in a push, the path MUST disappear from the view in the whole history, including history reachable through Git-tracked renames and moves; the commits prior to their former access period keep their identifiers. An existing clone SHALL receive a forced update of `origin/main` (`git pull --ff-only` fails there); a fresh clone contains no object of the removed path. Restricting a folder open to `@all` therefore rewrites the history for each of its readers. Git cannot prove continuity across a disjoint delete followed by a later recreate, which is the physical limit of the rename guarantee.

#### Scenario: carole leaves HR management (08)
- **GIVEN** carole has a clone that contains `rh/direction/`
- **WHEN** etienne removes her from `rh-directors` then carole runs `git fetch`
- **THEN** `git fetch` displays `(forced update)` for `origin/main` and `git pull --ff-only` fails
- **AND** a fresh clone by carole contains no path under `rh/direction/`

#### Scenario: folder open to everyone restricted
- **GIVEN** `rh/` is readable by `@all` and zoé has a clone of it
- **WHEN** an admin of `rh/` sets `inherit: false` there then zoé runs `git fetch`
- **THEN** `git fetch` displays `(forced update)` for `origin/main`, as for anyone who read `rh/`

#### Scenario: closing an @all folder requires a new fetch
- **GIVEN** `rh/` is readable through `@all` and bob has already cloned it
- **WHEN** an administrator closes `rh/` by setting `inherit: false`
- **THEN** bob's next fetch reports a forced update and he must re-fetch and realign or re-clone before using the rewritten history

#### Scenario: volume received when the restricted folder existed from the start (22)
- **GIVEN** a repository of 47 MiB (about 50 MB) and 250 commits in which a folder present since the first commit carries about 10% of the content, and an existing copy of the full view
- **WHEN** this folder becomes hidden for the person then they run `git fetch`
- **THEN** all the commits of their view change identifier and they receive about as much as a fresh clone of their new view (43 MiB, about 45 MB), for lack of a commit in common with the old copy

### Requirement: Realignment of a copy after a rewrite
The documentation SHALL give, for a copy whose history was rewritten (revocation, restriction of a folder, file moved to an invisible path), the commands that realign it without losing local work: without a local commit, `git fetch` then `git reset --hard origin/main`; with local commits on files that stayed visible, `git pull --rebase`; otherwise, the sequence `git format-patch` then `git apply --exclude`. It MUST also give the disk cleanup command.

#### Scenario: copy without a local commit (22)
- **GIVEN** zoé has no local commit and her view has just been rewritten
- **WHEN** she runs `git fetch` then `git reset --hard origin/main`
- **THEN** her copy is aligned on her new view, without any modified file

#### Scenario: local commit on a file that stayed visible (22)
- **GIVEN** zoé has an unsent local commit that modifies `company-brain/SKILL.md`, which stayed visible, and her view has just been rewritten
- **WHEN** she runs `git pull --rebase` then `git push`
- **THEN** her commit is replayed on the new view and the push is accepted
- **AND** with the `pull.rebase true` setting, recommended for long-lived workstations, `git pull` without options succeeds in the same way
- **AND** without this setting, `git pull` without options fails ("Need to specify how to reconcile divergent branches"), and `git pull --no-rebase` always fails ("refusing to merge unrelated histories"): the documentation says so

#### Scenario: local commit that touches the folder that became hidden (22)
- **GIVEN** zoé has a local commit that modifies `petit/f1.bin`, which became hidden, and `notes/zoe.md`, which stayed visible
- **WHEN** she runs `git pull --rebase`
- **THEN** the rebase stops on a modify/delete conflict on `petit/f1.bin`
- **AND** the documented sequence succeeds: `git rebase --abort`, `git format-patch --binary -1 -o <folder>`, `git reset --hard origin/main`, `git apply --index --exclude='petit/*' <file>`, commit and push, which only writes `notes/zoe.md`

#### Scenario: disk cleanup after a rewrite (22)
- **GIVEN** zoé's copy, aligned by `git reset --hard origin/main`, still takes 91 MiB (about 95 MB) including the old content
- **WHEN** she runs `git reflog expire --expire=now --all && git gc --prune=now`
- **THEN** the copy no longer contains any object of the old content and takes about the size of her new view (43 MiB, about 45 MB)

### Requirement: New grant after a revocation
After a new grant, a clone made during an earlier access period SHALL NOT be able to fast-forward, since that period is no longer shown. The documentation MUST say what to do: make a new clone, or reset one's clone (`git fetch` then `git reset --hard origin/main`).

#### Scenario: clone of an earlier period after a new grant (13)
- **GIVEN** carole cloned during a first access period to `rh/direction/`, was removed, then put back
- **WHEN** she runs `git pull --ff-only`
- **THEN** the command fails ("Diverging branches"), and a fresh clone succeeds

#### Scenario: moving out of and back into a closed folder does not restore history
- **GIVEN** a file is visible at `dev/note.md`, is moved into closed `rh/private/`, and is later moved back to `dev/note.md`
- **WHEN** bob reads the view after the final move
- **THEN** the final file is visible from the return move, but the history from before the closure is not restored and the earlier hidden period remains absent

### Requirement: View-specific commit identifiers
For the same upstream state, commit identifiers are computed from the filtered tree and are therefore specific to each view. The gateway MUST NOT promise that two identities, or two views of the same identity across different permission histories, receive the same commit SHA.

#### Scenario: different views have different commit identifiers
- **GIVEN** alice can read a folder that bob cannot read at the same upstream head
- **WHEN** both fetch the branch
- **THEN** their filtered commits may have different SHAs, even when the visible file content of a later commit is identical

### Requirement: Limit of revocation on the client workstation
The product MUST NOT claim to erase content already received: after revocation, this content stays on the workstation as long as the person does not purge it themselves, and the server can neither force them to nor check it. The documentation SHALL give the purge command.

#### Scenario: content still present after revocation (08)
- **GIVEN** carole has just received the forced update
- **WHEN** she searches for the text of `grille-salaires.md` in the objects of her clone
- **THEN** it is still present
- **AND** it is no longer present after `git reset --hard origin/main`, `git reflog expire --expire=now --all` and `git gc --prune=now`

### Requirement: File moved to an invisible path
A move from P to Q at commit C of `main` (exact rename) is retained for an identity if Q is not visible at commit C in its view and if P would be visible to it, by the permissions rule alone, in at least one period prior to C. Then P MUST NOT be visible in any commit of its view prior to C. A move that is not retained SHALL add neither a bound nor an excluded path. The rule applies file by file and in chains.

#### Scenario: simple move into a closed folder (21)
- **GIVEN** `dev/secret.md` had three versions, then commit C moves it with `git mv` to `rh/direction/secret.md` without modifying it; bob reads everything except `rh/direction/`
- **WHEN** bob clones
- **THEN** no object of his clone contains a version of `dev/secret.md`, and `dev/secret.md` appears in no commit of his view
- **AND** commit C and the commits that only modified `dev/secret.md` are absent from his view, messages included
- **AND** a commit that also modified `dev/autre.md` stays, with its original message, reduced to the change of `dev/autre.md`

#### Scenario: move pushed through a view (21)
- **GIVEN** bob reads everything except `rh/private/` and runs `git mv dev/autre.md rh/direction/autre.md`, without any other change
- **WHEN** he pushes this commit
- **THEN** the push is accepted and the upstream repository receives a single commit, an exact rename of `dev/autre.md` to `rh/direction/autre.md`, which the detection command finds
- **AND** `rh/private/` is intact and the upstream history does not diverge

#### Scenario: reader of the destination (21)
- **GIVEN** the same move; carole reads `dev/` and `rh/direction/`
- **WHEN** carole runs `git log --follow -- rh/direction/secret.md`
- **THEN** she sees the whole history of the file, versions prior to C included

#### Scenario: file recreated later at the old path (21)
- **GIVEN** after the move C, a commit R creates a new file `dev/secret.md`, unrelated to the old one
- **WHEN** bob clones
- **THEN** he sees this new file from R, and it is the only content named `dev/secret.md` in his whole clone

#### Scenario: over-masking of an earlier file with the same name
- **GIVEN** an unrelated file `dev/secret.md` existed then was deleted well before another file, created later at the same path, is moved to `rh/direction/` at commit C
- **WHEN** bob clones
- **THEN** neither of the two files appears in the commits of his view prior to C

#### Scenario: chained moves
- **GIVEN** commit C1 moves `dev/plan.md` to `rh/plan.md`, readable by bob, then commit C2 moves `rh/plan.md` to `rh/direction/plan.md`
- **WHEN** bob clones
- **THEN** neither `dev/plan.md` nor `rh/plan.md` appear in any commit of his view prior to C2

#### Scenario: folder moved, file by file (21)
- **GIVEN** `dev/projet-x/` contained `x1.md`, `sous/x2.md` and `ancien.md`; `ancien.md` was deleted, then commit C moves the folder to `rh/direction/projet-x/`
- **WHEN** the gateway computes bob's filter from the output of the detection command, then bob clones
- **THEN** the filter excludes `dev/projet-x/x1.md` and `dev/projet-x/sous/x2.md` one by one, without excluding the whole folder
- **AND** no version of these two files appears in his view
- **AND** the versions of `dev/projet-x/ancien.md`, which was not moved, stay visible before its deletion, as for any deleted file

#### Scenario: destination folder closed after the move
- **GIVEN** commit C moves `dev/note.md` to `rh/comite/note.md`, which bob reads at that time; later, commit F closes `rh/comite/` to bob
- **WHEN** bob clones after F
- **THEN** neither `rh/comite/note.md` nor `dev/note.md` appear in any commit of his view prior to F

#### Scenario: move combined with another grant (21)
- **GIVEN** the move C of `dev/secret.md` to `rh/direction/`, and the grant of `rh/private/` to bob at commit G, before or after C
- **WHEN** bob clones
- **THEN** his view contains neither a version of `dev/secret.md` prior to C, nor content of `rh/private/` prior to G
- **AND** the bounds C and G are written in history order, each period accumulating its restrictions

#### Scenario: two files moved in two commits (21)
- **GIVEN** `dev/a.md` is moved to `rh/direction/` at commit Ca, then `dev/b.md` at commit Cb
- **WHEN** bob clones
- **THEN** his view contains no version of `dev/a.md` prior to Ca, nor of `dev/b.md` prior to Cb

#### Scenario: internal reorganization of an unread folder (21)
- **GIVEN** bob does not read `rh/direction/`, and commit CI renames `rh/direction/a.md` to `rh/direction/archives-a.md`
- **WHEN** the gateway computes bob's filter
- **THEN** this move is not retained: the filter has neither a bound at CI nor an exclusion of `rh/direction/a.md`
- **AND** a filter that contained them would give the same head identifier: bob's view is unchanged

#### Scenario: existing copy made before the move (21)
- **GIVEN** bob cloned before commit C
- **WHEN** he runs `git fetch` after C
- **THEN** `git fetch` displays `(forced update)`: his history is rewritten from the first commit that touched `dev/secret.md`
- **AND** the old versions stay in his copy until `git reset --hard origin/main`, `git reflog expire --expire=now --all` and `git gc --prune=now`, after which they are no longer there

### Requirement: Undetected move
Only an exact rename is a move in the sense of the requirement "File moved to an invisible path". A rename with modification in the same commit, a deletion then an addition of the same content in two commits, or a copy then the deletion of the original SHALL be treated as a deletion and a creation: the old path keeps its visible history. The documentation MUST give the safe action: rename alone (`git mv`), then modify in a following commit.

#### Scenario: deletion then addition in two commits (21)
- **GIVEN** `rh/notes-direction.md`, readable by `@all`, is deleted at commit M, then the same content is added under `rh/direction/notes.md` in the following commit
- **WHEN** julien clones
- **THEN** his view still contains the versions of `rh/notes-direction.md` prior to M, and nothing of `rh/direction/`

#### Scenario: copy then deletion of the original (21)
- **GIVEN** `rh/notes-direction.md` is copied under `rh/direction/notes.md` at commit K, then deleted in the following commit
- **WHEN** julien clones
- **THEN** his view still contains the versions of `rh/notes-direction.md` prior to its deletion

### Requirement: Linear history required for the cut
If target branch `B` contains a merge commit later than the oldest bound of an identity's filter at `H_B` (start of a period or retained move), the gateway SHALL fail closed (`ViewError::NonLinear`): for `default_branch`, it answers HTTP 503 (and `/ready` answers 503) without serving any object; for a non-default branch `B`, it isolates the failure per `"View impossible to compute or to serve"` by omitting `B` from advertisement and refusing direct push targets on `B` with HTTP 503 while leaving healthy branches available.

#### Scenario: branch merged after a grant (06)
- **GIVEN** while the branch rule was lifted (residual case), a branch started before `rh/direction/` was granted to carole was merged on GitHub after this grant
- **WHEN** carole runs `git fetch`
- **THEN** the gateway answers HTTP 503 with this message and carole receives no object
- **AND** bob, whose view has no cut after the merge, reads normally

#### Scenario: merge prior to the migration commit
- **GIVEN** an already used repository whose history contains a merge commit prior to the migration commit M
- **WHEN** bob clones
- **THEN** the oldest bound of his filter is at the earliest M, the merge is not later than it, and the read is served

#### Scenario: merge after a grant on a feature branch
- **GIVEN** feature branch `feat/x` has a merge commit after a permission grant to carole, while `main` is clean and linear
- **WHEN** carole fetches
- **THEN** `feat/x` is omitted from her advertisement (not widened) while `main` continues to be served cleanly

### Requirement: Stable commit identifiers
For the same state of the upstream repository, an identity's view SHALL have the same commit identifiers at each operation, whatever the container instance and including after a restart from scratch.

#### Scenario: container restart (09)
- **GIVEN** bob cloned, then the container was stopped and restarted without any data
- **WHEN** bob runs `git fetch`
- **THEN** the command receives no commit and `origin/main` keeps the same identifier

### Requirement: Empty view
When an authenticated identity has no visible branch to advertise across the repository's served branches (without querying FacetEngine to serve an empty repository), the gateway MUST answer HTTP 403 using the shipped English refusal messages in `server/crates/gateway/src/proxy.rs`:
- If `acl.resolve_person(claimed)` returns `Err(DirectoryError::{Unlisted, NameTaken})` on every served branch, the gateway answers HTTP 403 with `ACCESS_DENIED` (`git-acl: access denied: account not authorized for this repository`).
- If the identity is listed on at least one served branch, but every listed branch computes an empty view (`None` — `.org/` MUST NOT be served alone and does not count as a visible path), the gateway answers HTTP 403 with `git-acl: no access to this repository`.
- If at least one served branch computes a non-empty visible view, any empty or unlisted branch is omitted and only the non-empty visible branches are advertised.

#### Scenario: identity without any right (L03)
- **GIVEN** the variant without `@all` at the root of `tests/e2e/SCENARIOS.md` (`/.permissions` with `grants: {}`) where `fantome` is listed in the branch directory with no group or grants
- **WHEN** `fantome`, authenticated and member of no group, runs `git clone`
- **THEN** the gateway answers HTTP 403 with `git-acl: no access to this repository`
- **AND** no empty repository is served and `.org/` is not exposed

#### Scenario: identity unlisted on every served branch
- **GIVEN** an authenticated identity returns `Unlisted` or `NameTaken` across every served branch in `BranchSnapshot`
- **WHEN** the identity runs `git clone` or `git ls-remote`
- **THEN** the gateway answers HTTP 403 with `git-acl: access denied: account not authorized for this repository`

### Requirement: View impossible to compute or to serve
If a view cannot be computed or served for a technical reason such as a filter that is too long, a native projection error, `ViewError::Period`, or `ViewError::NonLinear`, the gateway MUST answer HTTP 503 for the affected branch or request with the generic unavailable message and MUST NOT serve a wider view. A deterministic failure on `default_branch` also makes `/ready` answer 503, as in the canonical fail-closed behavior. A deterministic failure on a non-default branch MUST omit only that branch and leave healthy branches available. Transient `RulesError::Unavailable` and `UpstreamDenied` remain request-level 503 or 502 outcomes.

#### Scenario: non-default failure does not DoS main
- **GIVEN** `feat/broken` has a non-linear permissions history and `main` is healthy
- **WHEN** bob fetches
- **THEN** `main` remains available, `feat/broken` is absent, and a receive-pack request explicitly targeting `feat/broken` gets a generic 503 rules-unavailable response

#### Scenario: native period budget exceeded
- **GIVEN** the filter of zoé, who received rights on many folders in different commits, is refused by FacetEngine because it is too long
- **WHEN** she clones
- **THEN** the gateway answers HTTP 503 with this message and zoé receives no object
- **AND** the other identities read normally
- **AND** the log gives the cause, the two numbers and the length of the filter, without the filter or any path

#### Scenario: no fallback to a wider view
- **GIVEN** FacetEngine fails to compute carole's view cut in time
- **WHEN** carole runs `git fetch`
- **THEN** the gateway answers HTTP 503 and does not retry with a filter without a cut nor with another identity's filter

#### Scenario: no fixed cap on periods or folders
- **GIVEN** zoé received, one by one, rights on 51 folders in 51 different commits, and FacetEngine accepts her filter
- **WHEN** she clones
- **THEN** she receives her view normally

### Requirement: Branch-independent pinned view cache
The gateway SHALL cache `PinnedView { tip, caps }` by `(RepoKey, head, filter_sha256)` and render branch names dynamically from the caller's visible set. An advertisement cache hit MUST NOT disclose the branch names or identity used to populate another caller's response.

#### Scenario: shared pinned view does not leak other caller branches
- **GIVEN** alice sees `main` and `feat/x` while bob shares the same `(RepoKey, head, filter_sha256)` on `main` only
- **WHEN** alice populates the cache and bob runs `git ls-remote`
- **THEN** bob receives his `main` view from cache with no disclosure of `feat/x` or alice's identity

### Requirement: Announcement and arrival authorization
`POST git-upload-pack` SHALL key recent announcements by `(RepoKey, issuer, external_subject, view_tip)` and retain the authorizing branches. Every requested want `W` MUST equal an exact authorized view tip OID — never merely an ancestor or reachable object — by satisfying at least one condition for an existing branch `B` in the current `BranchSnapshot` at arrival head `H_B'`: (1) `W` was recently announced for `(RepoKey, issuer, external_subject, W)` on `B` at head `H_B` and `H_B' == H_B`; (2) `W` was recently announced on `B` at `H_B`, `!permissions_changed(H_B, H_B')`, and the pinned view at `H_B` remains valid; or (3) the caller's fresh recomputed view tip `V_B'` of `B` at `H_B'` equals `W` (`W == V_B'`). If `W` was recently announced for this caller and none of those conditions holds because authorizing branches changed permissions or vanished, return 503 with `Retry-After: 1` and `git-acl: view changed, retry the command`. If `W` was not recently announced and does not equal any currently visible branch's view tip `V_B'` (including non-tip ancestors, unadvertised commits, or hidden-branch objects), return 403 `git-acl: unadvertised object`.

#### Scenario: permissions changed between advertise and upload
- **GIVEN** `W` was announced to bob for `feat/x` at `H1` and commit `H2` changes permissions before `POST git-upload-pack`
- **WHEN** bob sends `POST git-upload-pack` requesting `W`
- **THEN** the gateway returns `503` with `Retry-After: 1` and `git-acl: view changed, retry the command`

#### Scenario: unadvertised ancestor or hidden branch rejected
- **GIVEN** bob requests a non-tip ancestor or hidden-branch OID not recently announced and not equal to any visible `V_B'`
- **WHEN** bob sends `POST git-upload-pack`
- **THEN** the gateway returns `403 git-acl: unadvertised object`

### Requirement: Multi-want isolation
A request with one distinct `(H, F)` pair SHALL use the direct pinned native facet fast path. A request with two or more distinct pairs SHALL use an ephemeral `0700` bare repository under `state_dir/uploads/`, no alternates, hardened upload-pack configuration, `protocol.version=0`, and `--stateless-rpc`; the directory is removed by the upload supervisor when the stream ends, times out, or when `HoldSession`/`ChildUploadStream` drops, and staging exceeding the disk limit aborts with HTTP 413.

#### Scenario: multi-want staging enforces disk limit and cleanup
- **GIVEN** a `POST git-upload-pack` requests two distinct `(H, F)` pairs
- **WHEN** the isolated `state_dir/uploads/` staging completes or exceeds the staging disk limit
- **THEN** normal completion cleans up the staging directory via the upload supervisor and exceeding the limit aborts with HTTP `413` and cleans up

### Requirement: Native materialized facet serving

The gateway SHALL serve reads from the native `FacetEngine` namespace and SHALL run the Freshness
Gate before exposing any facet ref. It MUST use the namespace barrier, hardened upload-pack barrier
and exact gateway want barrier. Runtime Josh, pinned legacy URLs and legacy environment-variable configuration MUST NOT
be part of production reads. Josh MAY be used only by the oracle test suite.

#### Scenario: native read after a revoke
- **GIVEN** a caller's facet was built before a revoke
- **WHEN** the caller requests a pack after the latest head check
- **THEN** the stale namespace is blocked or rebuilt and no revoked object is sent
