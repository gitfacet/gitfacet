## MODIFIED Requirements

> This delta applies to the canonical [`vue-filtree`](../../../../../specs/vue-filtree/spec.md) after #90's reference-repository behavior. The exact canonical requirement titles are retained. The default branch preserves the existing fail-closed rules, while branch heads are evaluated independently.

### Requirement: main branch only
The gateway SHALL build its reference list from authorized `refs/heads/*` heads rather than exposing the upstream namespace. It SHALL emit `HEAD` with `symref=HEAD:refs/heads/<default_branch>` only when the default branch is visible, followed by lexicographically sorted visible `refs/heads/<B>` lines. Tags and every non-head reference MUST remain invisible and impossible to request. The default branch remains `main` unless tenant configuration supplies another validated default. (This replaces the canonical single-branch-only scenarios `advertised references (16)` and `unmerged branch and cut in time (16)`, while preserving tag and hidden-branch non-disclosure.)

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

### Requirement: Served view consistent with the permissions computation
The view served by a request MUST be the view of the exact branch head `H_B` whose rules and filter were computed for that branch. The gateway SHALL request it through the pinned Josh address `<repository>.git@<H_B in 40 characters><filter>.git`. A branch may advance after its advertisement, but a pack request MUST revalidate its wants against the fresh branch snapshot and either serve the still-authorized pinned view or return HTTP 503 `git-acl: view changed, retry the command`. It MUST NOT serve a newer branch head with a filter computed at an older head.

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

### Requirement: Empty view
When an authenticated identity has no visible branch to advertise across the repository's served branches (without querying josh-proxy to serve an empty repository), the gateway MUST answer HTTP 403 using the shipped English refusal messages in `server/crates/gateway/src/proxy.rs` (superseding the legacy French canonical wording `aucun droit de lecture sur ce dépôt`):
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
If a view cannot be computed or served for a technical reason such as a filter that is too long, a Josh error, `ViewError::Period`, or `ViewError::NonLinear`, the gateway MUST answer HTTP 503 for the affected branch or request with the generic unavailable message and MUST NOT serve a wider view. A deterministic failure on `default_branch` also makes `/ready` answer 503, as in the canonical fail-closed behavior. A deterministic failure on a non-default branch MUST omit only that branch and leave healthy branches available. Transient `RulesError::Unavailable` and `UpstreamDenied` remain request-level 503 or 502 outcomes.

#### Scenario: non-default failure does not DoS main
- **GIVEN** `feat/broken` has a non-linear permissions history and `main` is healthy
- **WHEN** bob fetches
- **THEN** `main` remains available, `feat/broken` is absent, and a receive-pack request explicitly targeting `feat/broken` gets a generic 503 rules-unavailable response

#### Scenario: filter refused by josh
- **GIVEN** the filter of zoé, who received rights on many folders in different commits, is refused by josh-proxy because it is too long
- **WHEN** she clones
- **THEN** the gateway answers HTTP 503 with this message and zoé receives no object
- **AND** the other identities read normally
- **AND** the log gives the cause, the two numbers and the length of the filter, without the filter or any path

#### Scenario: no fallback to a wider view
- **GIVEN** josh-proxy fails to compute carole's view cut in time
- **WHEN** carole runs `git fetch`
- **THEN** the gateway answers HTTP 503 and does not retry with a filter without a cut nor with another identity's filter

#### Scenario: no fixed cap on periods or folders
- **GIVEN** zoé received, one by one, rights on 51 folders in 51 different commits, and josh-proxy accepts her filter
- **WHEN** she clones
- **THEN** she receives her view normally

## ADDED Requirements

### Requirement: Branch-independent pinned view cache
The gateway SHALL cache `PinnedView { tip, caps }` by `(RepoKey, head, filter_sha256)` and render branch names dynamically from the caller's visible set. An advertisement cache hit MUST NOT disclose the branch names or identity used to populate another caller's response.

### Requirement: Announcement and arrival authorization
`POST git-upload-pack` SHALL key recent announcements by `(RepoKey, issuer, external_subject, view_tip)` and retain the authorizing branches. Every requested want `W` MUST equal an exact authorized view tip OID — never merely an ancestor or reachable object — by satisfying at least one condition for an existing branch `B` in the current `BranchSnapshot` at arrival head `H_B'`: (1) `W` was recently announced for `(RepoKey, issuer, external_subject, W)` on `B` at head `H_B` and `H_B' == H_B`; (2) `W` was recently announced on `B` at `H_B`, `!permissions_changed(H_B, H_B')`, and the pinned view at `H_B` remains valid; or (3) the caller's fresh recomputed view tip `V_B'` of `B` at `H_B'` equals `W` (`W == V_B'`). If `W` was recently announced for this caller and none of those conditions holds because authorizing branches changed permissions or vanished, return 503 with `Retry-After: 1` and `git-acl: view changed, retry the command`. If `W` was not recently announced and does not equal any currently visible branch's view tip `V_B'` (including non-tip ancestors, unadvertised commits, or hidden-branch objects), return 403 `git-acl: unadvertised object`.

### Requirement: Multi-want isolation
A request with one distinct `(H, F)` pair SHALL use the direct pinned Josh fast path. A request with two or more distinct pairs SHALL use an ephemeral `0700` bare repository under `state_dir/uploads/`, no alternates, hardened upload-pack configuration, `protocol.version=0`, and `--stateless-rpc`; the directory is removed when the response stream's `HoldSession` drops.
