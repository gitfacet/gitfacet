## MODIFIED Requirements

### Requirement: A single default-branch reference state per request
All branch rights, directory entries and history boundaries MUST come from one fresh verified main snapshot. Side policy files never change it.

#### Scenario: non-default branch is refused
- **WHEN** a client fetches or pushes `feat/x`
- **THEN** the ref is not advertised or accepted, and a push receives the `Code::Branch` main-only rebase hint

#### Scenario: revocation effective at the next operation (X14)
- **GIVEN** antoine removes carole from `.org/groups/rh-directors.yaml` through a push on `main`
- **WHEN** carole runs `git fetch` one second later
- **THEN** the gateway reads the new default head and computes permissions on that state

#### Scenario: one cannot grant oneself a right to use it in the same push (M11)
- **GIVEN** claire has `write` on `rh/` at the base commit
- **WHEN** she pushes a first commit that adds `"claire": admin` in `rh/.permissions` and a second that creates `rh/prive/.permissions`
- **THEN** the whole push is refused with `remote: git-acl: denied: rh/.permissions: unauthorized: write not allowed on that path`

#### Scenario: current main policy wins over a side branch
- **GIVEN** `main` removes bob from `.org/identities.yaml` while `feature/x` still contains bob
- **WHEN** bob reads or pushes `feature/x`
- **THEN** the request is refused under the current main snapshot with no branch-local fallback

#### Scenario: non-default policy edit is rejected
- **GIVEN** bob has write access to visible content on `feature/x`
- **WHEN** he pushes a change to `feature/x/.permissions` or `feature/x/.org/groups/team.yaml`
- **THEN** the complete push is refused with the fixed policy-path refusal and no side policy takes effect

### Requirement: Permissions cache indexed by the head
Caches MUST include repository, main policy snapshot, principal and branch head. Stale entries cannot authorize operations.

#### Scenario: cache reused for the same head
- **GIVEN** the gateway has computed bob's permissions on head H1
- **WHEN** a new request from bob still reads H1
- **THEN** it can reuse that computation; if it reads H2, it recomputes on H2

#### Scenario: old main cache cannot survive a revoke
- **GIVEN** a branch facet is cached under main head H1 and `main` advances to H2 with a revoke
- **WHEN** the branch is requested
- **THEN** H1's entry is fenced and H2 is used or the branch is refused

