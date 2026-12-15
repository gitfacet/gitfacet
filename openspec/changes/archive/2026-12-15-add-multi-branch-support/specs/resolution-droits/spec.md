## MODIFIED Requirements

> This delta applies to the canonical [`resolution-droits`](../../../../../specs/resolution-droits/spec.md) specification. Multi-branch support replaces the single `main` assumption in `"A single reference state per request"` with per-branch head evaluation at `H_B`, while keeping every branch-local ACL, cache, and no-self-elevation invariant intact.

### Requirement: A single reference state per request
Each HTTP request of a Git operation MUST resolve the target branch's head commit `H_B` from the upstream branch snapshot (`main` is the default-branch specialization) and make all identity-directory, group, and permission decisions for branch `B` strictly on `H_B`: on read, `H_B` closes the first-parent history of permission states for branch `B`; on push to branch `B`, `H_B` is the base commit valid for all pushed commits. No permission, group, or directory entry may be borrowed from `main` or another branch. If `H_B` changes between two requests of the same operation and alters effective rights, the request that no longer matches MUST be refused (`503 git-acl: view changed, retry the command` on upload-pack, or `fetch first` on receive-pack) rather than serving or writing against stale permissions.

#### Scenario: branch-local reference state
- **GIVEN** branch `feat/x` at `H_feat` grants `bob` write access in `dev/.permissions` and lists `bob` in `.org/identities.yaml`, while `main` at `H_main` does not list `bob`
- **WHEN** `bob` fetches or pushes to `feat/x`
- **THEN** the gateway evaluates `feat/x` strictly at `H_feat` and never borrows permissions or membership from `main`

#### Scenario: revocation effective at the next operation (X14)
- **GIVEN** antoine removes carole from `.org/groups/rh-directors.yaml` through a push via the gateway
- **WHEN** carole runs `git fetch` one second later
- **THEN** the gateway reads the new head, computes the permissions on that state, and `rh/direction/` is no longer in her view

#### Scenario: one cannot grant oneself a right to use it in the same push (M11)
- **GIVEN** claire has `write` on `rh/` at the base commit
- **WHEN** she pushes a first commit that adds `"claire": admin` in `rh/.permissions` and a second that creates `rh/prive/.permissions`
- **THEN** the whole push is refused with `remote: git-acl: denied: rh/.permissions: unauthorized: write not allowed on this path`
