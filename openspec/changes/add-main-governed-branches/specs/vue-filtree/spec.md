# Spec Delta

## MODIFIED Requirements

### Requirement: Branch refs only (refs/heads/*)
The gateway SHALL advertise only caller-visible head facets under `refs/heads/*`. Tags, metadata and hidden-only branches MUST remain invisible.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> The gateway SHALL build its reference list from caller-visible `refs/heads/<branch>` facets evaluated under the configured default `refs/heads/<default_branch>` policy authority. It SHALL emit `HEAD` with `symref=HEAD:refs/heads/<default_branch>` only when the default branch is visible, followed by each visible branch line. Tags, metadata and every non-head reference MUST remain invisible and impossible to request. A hidden-only or suspended branch name MUST be indistinguishable from a missing branch.

#### Scenario: visible branch advertisement
- **GIVEN** the upstream contains `main`, visible `feat/x`, hidden-only `secret`, and tag `v1`
- **WHEN** bob runs `git ls-remote https://git.acme.test/company-brain.git`
- **THEN** the output contains `main` and `feat/x` only when their projected views contain visible content, `HEAD` only when `main` is visible, and no tag

#### Scenario: hidden branch name is not advertised
- **GIVEN** `secret` exists upstream but bob has no listed identity or read view at its head
- **WHEN** bob runs `git ls-remote`
- **THEN** `secret` is absent and no response reveals its OID or history

### Requirement: Visibility rule
Every branch SHALL use the fresh `main` policy snapshot. ACL identity resolution and all policy-file evaluation MUST occur at that head before compiling the view.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> A path SHALL be visible in a commit of an identity's view of any branch if and only if it has the right to read it in the commit's effective `main` permission state (assigned by Foundation 1 DAG reachability against the `main` policy timeline) and in all following valid `main` states up to the fresh `main` policy head, and it is not masked as the old path of a moved file. The gateway MUST evaluate `.org/identities.yaml` v3 or the `.org/users.yaml` v2 fallback, `.org/groups/*.yaml`, and every `**/.permissions` file at the configured default branch head. `acl.resolve_person(claimed)` SHALL be performed at that head before any branch view is compiled. If resolution is `Unlisted` or `NameTaken`, the gateway returns `403 ACCESS_DENIED`. If the caller is listed but the requested branch view computes empty (`None`), it returns `403 git-acl: no access to this repository`. Every branch uses this single `main` policy snapshot. A side branch's `.org/**` or `**/.permissions` files are ordinary content and cannot widen visibility. A hidden-only branch is absent from advertisements and direct reads with the same opaque result as a missing branch.

#### Scenario: carole becomes HR director (06)
- **GIVEN** carole is added to `.org/groups/rh-directors.yaml` at commit G on `main`, while `rh/direction/grille-salaires.md` already has three versions on `main` and `feature/x`
- **WHEN** carole clones either visible branch
- **THEN** `git log -- rh/direction` starts at commit G and only shows the version present at G
- **AND** no local object contains the two earlier versions, nor the message of a commit that only touched `rh/direction/` before G

#### Scenario: closed folder deleted
- **GIVEN** `rh/direction/` (with `inherit: false`) had three versions of `grille-salaires.md`, then carole deletes the whole folder at commit S on `main`
- **WHEN** claire, who reads `rh/` but never read `rh/direction/`, clones a visible branch
- **THEN** no object of her clone contains a version of `grille-salaires.md` nor the name `direction` under `rh/`

#### Scenario: .permissions of a closed folder deleted
- **GIVEN** carole only deletes `rh/direction/.permissions` at commit S on `main`, which opens `rh/direction/` to `@all` by inheritance from `rh/`
- **WHEN** claire clones a visible branch
- **THEN** `rh/direction/` appears from commit S, in its state at S
- **AND** no version of its content prior to S, nor any message of an earlier commit that only touched this folder, is present

#### Scenario: closed folder renamed
- **GIVEN** carole renames `rh/direction/` to `rh/comite/` at commit S on `main`, `.permissions` included
- **WHEN** claire clones a visible branch
- **THEN** neither `rh/direction/` nor `rh/comite/` appear in any commit of her view

#### Scenario: closed folder opened
- **GIVEN** carole replaces `inherit: false` with `inherit: true` in `rh/direction/.permissions` at commit O on `main`
- **WHEN** claire clones a visible branch
- **THEN** `rh/direction/` appears from commit O only, in its state at O

#### Scenario: grant, revocation then new grant (13)
- **GIVEN** carole reads `rh/direction/` from commit G1 on `main`, is removed from it at commit R, then is put back at commit G2
- **WHEN** carole clones a visible branch
- **THEN** `rh/direction/` appears at commit G2, in its state at G2
- **AND** no commit of `rh/direction/` prior to G2 is present: neither content of the period G1 to R, nor the message of a commit from G1 to G2; a file written between R and G2 and still present at G2 only appears in its state at G2

#### Scenario: revocation applies to every branch
- **GIVEN** alice can read `feature/x` and an administrator removes her identity or right on `main`
- **WHEN** alice performs the next read, fetch or push on `feature/x`
- **THEN** the main-policy freshness fence blocks the old facet before any branch object is sent

#### Scenario: side policy cannot widen a branch
- **GIVEN** a side branch adds `.permissions` or `.org/**` granting alice access to a hidden path
- **WHEN** alice requests that branch
- **THEN** the side files do not affect resolution and the hidden path remains absent

### Requirement: Served view consistent with the permissions computation
Git, web and MCP MUST serve the exact branch view computed for the same caller and `main` snapshot. A branch without a visible common anchor MUST be suspended.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Git, web and MCP views MUST use the same caller and the same verified `main` policy snapshot for every requested branch. The served view MUST be the view of the exact branch head whose rules, periods and mappings were computed. The gateway SHALL open the native `FacetEngine` namespace only after the Freshness Gate validates that main snapshot, branch head and facet metadata. The default branch or requested branch may advance after advertisement, but a pack request MUST revalidate its wants against the fresh main and branch heads and either serve the still-authorized pinned view or return HTTP 503 `git-acl: view changed, retry the command`. It MUST NOT serve a newer branch head with periods computed at an older main snapshot. A branch without a visible common ancestor with the current projected main timeline is suspended, hidden, and never served with a synthetic base.

#### Scenario: view pinned to one default-branch head
- **GIVEN** bob receives the default branch at `H1` and a commit `H2` lands on the default branch before the pack request
- **WHEN** the arrival check finds that permissions changed and the old view is no longer authorized
- **THEN** the pack request returns 503 with `Retry-After: 1` and sends no newly hidden object

#### Scenario: view pinned on the head of the computation (18)
- **GIVEN** a request by bob read the default-branch head `H1` and computed bob's facet on `H1`
- **WHEN** a commit `H2` arrives during this request, before the view is served
- **THEN** bob receives the view of `H1`, with the same head identifier as a clone made when the default branch was `H1`, and nothing of `H2`

#### Scenario: right removed during a clone
- **GIVEN** the gateway computed carole's `feature/x` facet on branch head `B1` under main head `H1`, where she reads `rh/direction/`
- **WHEN** a commit `H2` that removes her from `rh-directors` arrives on the default branch before the view is served
- **THEN** carole receives the view of `B1` under `H1`, or a refusal if her object request arrives after the gateway has read `H2`
- **AND** she never receives content of `rh/direction/` modified after the pinned branch head or hidden by `H2`

#### Scenario: branch loses its common anchor after a revoke rewrite
- **GIVEN** a branch and `main` shared history before a revoke rewrite, and no visible common ancestor remains afterwards
- **WHEN** the branch is requested
- **THEN** it is suspended and hidden with the same opaque result as an unavailable branch
- **AND** its private objects are retained for explicit reconciliation

### Requirement: Pinned default-branch view cache
The advertisement cache key SHALL include `main_head`, the complete visible branch tips digest and `filter_sha256`, and branch tip changes MUST invalidate it.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> The gateway SHALL cache `PinnedView { tip, caps }` by `(RepoKey, main_head, visible_branches_digest, filter_sha256)` for the configured default policy snapshot. The `visible_branches_digest` MUST cover the complete caller-visible set of branch names and branch tips. An advertisement cache hit MUST NOT disclose another caller's identity or view. Any feature-branch tip update, deletion, suspension or visibility change MUST immediately invalidate the cached advertisement for affected callers, consistent with the Freshness Gate.

#### Scenario: shared pinned view does not leak other caller branches
- **GIVEN** alice reads `docs/` and `hr/` so her visible branches at `main_head` are `main` and `feat/hr` (which modifies only `hr/`), while bob reads `docs/` only so his visible branch set is `main` only
- **WHEN** alice populates the advertisement cache with `git ls-remote` and bob then runs `git ls-remote` at the same `main_head`
- **THEN** bob's `visible_branches_digest` differs from alice's so bob does not hit alice's cache entry, and bob receives only `main` with no disclosure of `feat/hr` or alice's identity

#### Scenario: feature tip update invalidates advertisement
- **GIVEN** bob's cached advertisement includes `feature/x` at tip B1
- **WHEN** `feature/x` advances to B2 or is deleted
- **THEN** the digest changes, the cached advertisement is invalidated immediately, and bob receives B2 or no `feature/x` line after a fresh visibility check

### Requirement: Announcement and arrival authorization
Upload wants MUST be exact announced or freshly authorized tips for the same caller and visible branch. Deleted or suspended branches cannot authorize wants.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> `POST git-upload-pack` SHALL key recent announcements by `(RepoKey, issuer, external_subject, visible_branch, view_tip)`. Every requested want `W` MUST equal an exact authorized facet tip for the same caller and visible branch, never merely an ancestor or reachable object, by satisfying at least one condition at the arrival heads: (1) `W` was recently announced for this tuple at main and branch heads `H,B`, and both remain current; (2) `W` was recently announced at `H,B`, `!permissions_changed(H,H')`, the branch remains visible, and the pinned view remains valid; or (3) the caller's fresh recomputed view tip for that branch at the fresh main and branch heads equals `W`. Deleted or suspended branches cannot authorize wants. If `W` was recently announced for this caller and none of those conditions holds because main permissions changed or the branch was deleted or suspended, return 503 with `Retry-After: 1` and `git-acl: view changed, retry the command`. If `W` was not recently announced and does not equal the current authorized facet tip, including non-tip ancestors, unadvertised commits, or non-default-ref objects, return 403 `git-acl: unadvertised object`.

#### Scenario: permissions changed between advertise and upload
- **GIVEN** `W` was announced to bob at default-branch head `H1` and commit `H2` changes permissions before `POST git-upload-pack`
- **WHEN** bob sends `POST git-upload-pack`
- **THEN** the gateway returns `503` with `Retry-After: 1` and `git-acl: view changed, retry the command`

#### Scenario: unadvertised ancestor or non-default ref rejected
- **GIVEN** bob requests a non-tip ancestor or non-default-ref OID not recently announced and not equal to the current authorized facet tip
- **WHEN** bob sends `POST git-upload-pack`
- **THEN** the gateway returns `403 git-acl: unadvertised object`

#### Scenario: branch changes between advertisement and upload
- **GIVEN** alice receives a `feature/x` advertisement and the branch is deleted or loses its visible anchor
- **WHEN** she posts the old want
- **THEN** the gateway returns the fixed changed-view or unadvertised-object response and sends no object

