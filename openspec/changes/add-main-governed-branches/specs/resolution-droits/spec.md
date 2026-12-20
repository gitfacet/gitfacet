# Spec Delta

## REMOVED Requirements

### Requirement: A single default-branch reference state per request

**Reason**: Main remains the sole policy authority while visible branch content is now supported.
**Migration**: Resolve every branch against the fresh verified main policy snapshot.

## ADDED Requirements

### Requirement: A single main-policy reference state per request
Every Git request MUST resolve one fresh `main` policy snapshot and use it for all branches. Hidden, suspended and unauthorized branches MUST remain opaque.

#### Scenario: preserved canonical contract
- **GIVEN** the operation is evaluated under this requirement
- **WHEN** the implementation applies the contract
- **THEN** the following canonical clauses remain normative

> Each HTTP request of a Git operation MUST resolve the configured default branch head (normally `refs/heads/main`) and make all identity-directory, group, and permission decisions strictly on that commit. No permission, group, or directory entry may be borrowed from another branch. Every visible branch is served and writable only under that same main snapshot. A hidden-only or suspended branch is not served. If the main head changes between requests of the same operation and alters effective rights, the request that no longer matches MUST be refused (`503 git-acl: view changed, retry the command` on upload-pack, or `fetch first` on receive-pack).

#### Scenario: visible non-default branch uses main policy
- **GIVEN** bob has read and write rights under `main` and `feature/x` contains visible content
- **WHEN** bob fetches or pushes `feature/x`
- **THEN** the branch is evaluated under the fresh `main` snapshot and no branch-local policy is consulted

#### Scenario: revocation effective at the next operation (X14)
- **GIVEN** antoine removes carole from `.org/groups/rh-directors.yaml` through a push on `main`
- **WHEN** carole runs `git fetch` one second later for `feature/x`
- **THEN** the gateway reads the new default head and computes permissions on that state before serving the branch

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
- **WHEN** he pushes a commit on `feature/x` modifying `.permissions` or `.org/groups/team.yaml`
- **THEN** the complete push is refused with the fixed policy-path refusal and no side policy takes effect

## MODIFIED Requirements

### Requirement: Permissions cache indexed by the head
A permissions cache indexed by the identifier of the head commit read by the request SHALL be allowed, because it cannot be stale. The cache key MUST include the repository, the verified `main` policy snapshot, the principal and the requested branch head. No other permissions cache MUST exist (no lifetime, no per-user cache independent of the commit).

#### Scenario: cache reused for the same head
- **GIVEN** the gateway has computed bob's permissions on `main` head H1 and branch head B1
- **WHEN** a new request from bob still reads H1 and B1
- **THEN** it can reuse that computation; if either head changes, it recomputes

#### Scenario: old main cache cannot survive a revoke
- **GIVEN** a branch facet is cached under main head H1 and `main` advances to H2 with a revoke
- **WHEN** the branch is requested
- **THEN** H1's entry is fenced and H2 is used or the branch is refused
