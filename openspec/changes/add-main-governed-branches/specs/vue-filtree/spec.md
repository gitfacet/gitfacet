## MODIFIED Requirements

### Requirement: Branch refs only (refs/heads/*)
The gateway MUST advertise only caller-visible head facets. Tags, metadata and hidden-only branch names are absent.

#### Scenario: visible branch advertisement
- **GIVEN** the upstream contains `main`, `feat/x`, hidden `secret`, and tag `v1`
- **WHEN** bob runs `git ls-remote https://git.acme.test/company-brain.git`
- **THEN** the output contains only the visible head lines, `HEAD` only when `main` is visible, and no tag

#### Scenario: hidden branch name is not advertised
- **GIVEN** `secret` exists upstream but bob has no listed identity or read view at its head
- **WHEN** bob runs `git ls-remote`
- **THEN** `secret` is absent and no response reveals its OID or history

### Requirement: Visibility rule
Every branch MUST use the fresh main policy snapshot. Side policy files are ordinary content. Mixed branches are visible only to readers of visible paths.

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

#### Scenario: revocation applies to every branch
- **GIVEN** alice can read `feature/x` and an administrator removes her identity or right on `main`
- **WHEN** alice performs the next read, fetch or push on `feature/x`
- **THEN** the main-policy freshness fence blocks the old facet before any branch object is sent

#### Scenario: side policy cannot widen a branch
- **GIVEN** a side branch adds `.permissions` or `.org/**` granting alice access to a hidden path
- **WHEN** alice requests that branch
- **THEN** the side files do not affect resolution and the hidden path remains absent

### Requirement: Served view consistent with the permissions computation
Git, web and MCP views MUST use the same caller and main snapshot. A branch without a visible common ancestor is suspended.

#### Scenario: view pinned to one default-branch head
- **GIVEN** bob receives the default branch at `H1` and a commit `H2` lands on the default branch before the pack request
- **WHEN** the arrival check finds that permissions changed and the old view is no longer authorized
- **THEN** the pack request returns 503 with `Retry-After: 1` and sends no newly hidden object

#### Scenario: view pinned on the head of the computation (18)
- **GIVEN** a request by bob read the default-branch head `H1` and computed bob's facet on `H1`
- **WHEN** a commit `H2` arrives during this request, before the view is served
- **THEN** bob receives the view of `H1`, with the same head identifier as a clone made when the default branch was `H1`, and nothing of `H2`

#### Scenario: right removed during a clone
- **GIVEN** the gateway computed carole's facet on head `H1`, where she reads `rh/direction/`
- **WHEN** a commit `H2` that removes her from `rh-directors` arrives on the default branch before the view is served
- **THEN** carole receives the view of `H1`, or a refusal if her object request arrives after the gateway has read `H2`
- **AND** she never receives content of `rh/direction/` modified after `H1`

#### Scenario: branch loses its common anchor after a revoke rewrite
- **GIVEN** a branch and `main` shared history before a revoke rewrite, and no visible common ancestor remains afterwards
- **WHEN** the branch is requested
- **THEN** it is hidden with the same opaque result as an unavailable branch
- **AND** its private objects are retained for explicit reconciliation

### Requirement: Announcement and arrival authorization
A want MUST be an exact current or announced tip for the same caller and visible branch. Deleted or suspended branches cannot authorize wants.

#### Scenario: permissions changed between advertise and upload
- **GIVEN** `W` was announced to bob at default-branch head `H1` and commit `H2` changes permissions before `POST git-upload-pack`
- **WHEN** bob sends `POST git-upload-pack` requesting `W`
- **THEN** the gateway returns `503` with `Retry-After: 1` and `git-acl: view changed, retry the command`

#### Scenario: unadvertised ancestor or non-default ref rejected
- **GIVEN** bob requests a non-tip ancestor or non-default-ref OID not recently announced and not equal to the current default-branch view tip
- **WHEN** bob sends `POST git-upload-pack`
- **THEN** the gateway returns `403 git-acl: unadvertised object`

#### Scenario: branch changes between advertisement and upload
- **GIVEN** alice receives a `feature/x` advertisement and the branch is deleted or loses its visible anchor
- **WHEN** she posts the old want
- **THEN** the gateway returns the fixed changed-view or unadvertised-object response and sends no object

