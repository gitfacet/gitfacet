## MODIFIED Requirements

> This delta applies to the canonical [`vue-filtree`](../../../../specs/vue-filtree/spec.md) after #90's reference-repository behavior. The exact canonical requirement titles are retained. The default branch preserves the existing fail-closed rules, while branch heads are evaluated independently.

### Requirement: main branch only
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

### Requirement: View impossible to compute or to serve
If a view cannot be computed or served for a technical reason such as a filter that is too long, a Josh error, `ViewError::Period`, or `ViewError::NonLinear`, the gateway MUST answer HTTP 503 for the affected branch or request with the generic unavailable message and MUST NOT serve a wider view. A deterministic failure on `default_branch` also makes `/ready` answer 503, as in the canonical fail-closed behavior. A deterministic failure on a non-default branch MUST omit only that branch and leave healthy branches available. Transient `RulesError::Unavailable` and `UpstreamDenied` remain request-level 503 or 502 outcomes.

#### Scenario: non-default failure does not DoS main
- **GIVEN** `feat/broken` has a non-linear permissions history and `main` is healthy
- **WHEN** bob fetches
- **THEN** `main` remains available, `feat/broken` is absent, and a receive-pack request explicitly targeting `feat/broken` gets a generic 503 rules-unavailable response

## ADDED Requirements

### Requirement: Branch-independent pinned view cache
The gateway SHALL cache `PinnedView { tip, caps }` by `(RepoKey, head, filter_sha256)` and render branch names dynamically from the caller's visible set. An advertisement cache hit MUST NOT disclose the branch names or identity used to populate another caller's response.

### Requirement: Announcement and arrival authorization
`POST git-upload-pack` SHALL key recent announcements by `(RepoKey, issuer, external_subject, view_tip)` and retain the authorizing branches. Each want MUST match at least one currently authorized branch view, or return 403 `git-acl: unadvertised object`. If a previously announced want loses all branch authorization because permissions changed, return 503 with `Retry-After: 1` and `git-acl: view changed, retry the command`.

### Requirement: Multi-want isolation
A request with one distinct `(H, F)` pair SHALL use the direct pinned Josh fast path. A request with two or more distinct pairs SHALL use an ephemeral `0700` bare repository under `state_dir/uploads/`, no alternates, hardened upload-pack configuration, `protocol.version=0`, and `--stateless-rpc`; the directory is removed when the response stream's `HoldSession` drops.
