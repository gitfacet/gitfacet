# resolution-droits — specification

> **Canonical specification** (source of truth). Derived from `openspec/changes/mvp-phase-1/specs/resolution-droits/spec.md`, consolidated on December 16, 2026 with the decisions in [`docs/adr/`](../../../docs/adr/README.md) (ADR-001) and the role matrix of [`tests/e2e/SCENARIOS.md`](../../../tests/e2e/SCENARIOS.md), section 2.3. Implementation status: algorithm in place in `server/crates/acl` (`resolve.rs`); `@all` is implemented as a built-in group and includes humans and service accounts.

## Purpose

Define the single algorithm that gives the effective role of an identity on a path of the repository, in a given permissions state, as well as the rules specific to the `.org/` folder, to the `.permissions` files and to the set of readers of a path. Reading (`vue-filtree` capability) and writing (`controle-push` capability) both use this algorithm.

Terms: a "role" is `none`, `read` (read), `write` (read and modify) or `admin` (read, modify and change permissions). A "repository admin" is a person granted `admin` in the branch-local root `.permissions`, by name, through a group or through `@all`; a service account never is one (ADR-019). "Inherit" means that a folder receives the permissions of its parent folders. The "permissions state" of a commit is the content of all its permission files (`.org/` and the `.permissions`). A "Git operation" is a complete `git clone`, `git fetch` (or `git pull`) or `git push`, which `git` performs in several HTTP requests. The "base commit" of a push is the head of its target branch in the upstream repository read at the start of the request that receives the pushed commits.

Reference set: the one in `tests/e2e/SCENARIOS.md`, section 2. In short: repository admins `antoine` and `etienne` (granted `admin` in `/.permissions`); built-in `@all`; groups `dev` = {alice, bob, prestataire}, `rh` = {carole, claire}, `rh-directors` = {carole}, `managers` = {alice, julien}; `/.permissions` gives `@all: read`, `antoine: admin` and `etienne: admin`; `company-brain/` gives `@dev: write`; `dev/` gives `@dev: write` and `alice: admin`; `dev/archives/` gives `bob: read`; `rh/` gives `@all: read`, `@rh: write`, `@rh-directors: admin`; `rh/direction/` has `inherit: false` and gives `@rh-directors: admin`; `rh/direction/annonce-publique/` has `inherit: false` and gives `@managers: read`, `@rh-directors: admin`; `rh/archives/confidentiel/` has `inherit: false` and gives `@rh-directors: admin`; `users/<name>/` has `inherit: false` and gives `<name>: admin`; `juridique/` has `inherit: false` and gives `@managers: read`. `zoe` is authenticated and appears in no file.

## Requirements

### Requirement: Resolution algorithm
The role of identity U on path P in a permissions state SHALL be computed as follows, for every identity alike, repository admins included: with D = P if P is a folder, or the folder that contains P, start from `none` and walk each folder from the root down to D: if it contains a `.permissions`, reset to `none` when `inherit` is `false`, then keep the maximum with the `grants` entries that designate U. On read only, a historical `files:` entry (`format-permissions` capability, read compatibility) then applies to the file it names.

#### Scenario: reference matrix (SCENARIOS §2.3)
- **GIVEN** the reference set at the head of `main`
- **WHEN** the gateway computes the roles
- **THEN** it obtains exactly the matrix of `tests/e2e/SCENARIOS.md`, section 2.3; for example: bob → `read` on `rh/`, `write` on `dev/`, `none` on `rh/direction/`; claire → `write` on `rh/` and `rh/archives/`, `none` on `rh/direction/` and `rh/archives/confidentiel/`; alice → `admin` on `dev/` and `users/alice/`, `read` on `rh/direction/annonce-publique/` and `juridique/`

#### Scenario: path of a folder that does not exist yet (A03)
- **WHEN** the gateway computes bob's role on `dev/sprint-1/plan.md`, an absent folder
- **THEN** it obtains `write`, inherited from `dev/.permissions`

### Requirement: Role order and strongest role
Roles SHALL be ordered `none` < `read` < `write` < `admin`, each role including the rights of the lower roles. When several entries designate the same identity, at the same level or at different levels, the strongest role MUST win. A deeper level can never reduce a role, except through `inherit: false`.

#### Scenario: several entries at the same level
- **WHEN** the gateway computes the role of claire, member of `rh`, on `rh/politique-rh.md` (`@all: read` and `@rh: write`)
- **THEN** it obtains `write`

#### Scenario: a deeper read does not remove a write (A04)
- **WHEN** the gateway computes bob's role on `dev/archives/2025.md` (`dev/archives/.permissions` gives `bob: read`, without `inherit: false`)
- **THEN** it obtains `write`, inherited from `dev/.permissions`

### Requirement: No access by default
An identity that no `grants` entry designates MUST have the role `none`, even a repository admin.

#### Scenario: identity without a group, without @all at the root (L03)
- **GIVEN** the variant without `@all` at the root (`/.permissions` with `grants: {}`)
- **WHEN** the gateway computes the role of `fantome`, member of no group, on any path
- **THEN** it obtains `none`

### Requirement: Inheritance cut
When a `.permissions` contains `inherit: false`, the roles inherited from parent folders MUST be ignored for that folder and its subfolders; only its own `grants`, those of its subfolders and the repository admins apply. Modifying a parent's `.permissions` never lifts this cut.

#### Scenario: HR management folder
- **WHEN** the gateway computes the role of claire (`write` on `rh/`) on `rh/direction/grille-salaires.md`
- **THEN** it obtains `none`

#### Scenario: re-inclusion in a closed folder
- **WHEN** the gateway computes julien's role on `rh/direction/annonce-publique/communique.md`
- **THEN** it obtains `read`, although he has nothing on `rh/direction/`

#### Scenario: widening the parent has no effect
- **GIVEN** carole adds `"@managers": write` in `rh/.permissions`
- **WHEN** the gateway then computes julien's role on `rh/direction/grille-salaires.md`
- **THEN** it still obtains `none`

### Requirement: Group membership
An `@g` entry SHALL designate exactly the identifiers listed in `members` of `.org/groups/g.yaml`, including service accounts. `@all` SHALL designate every authenticated directory identity, including service accounts, without a file (`format-permissions` capability, "Built-in @all group"). The comparison of identifiers MUST be exact.

#### Scenario: identity without a group covered by @all (L09)
- **WHEN** the gateway computes zoe's role on `rh/politique-rh.md`
- **THEN** it obtains `read`, granted by `@all` in `rh/.permissions`

### Requirement: Repository admins
The repository admins SHALL be the people granted `admin` in the root `.permissions`. They have the role the resolution algorithm gives them, like everyone (`admin` from the root down, until a folder with `inherit: false` that doesn't grant them), and all rights on `.org/`. An `admin: true` in the directory is accepted and grants nothing.

#### Scenario: repository admin in a cut folder (A08)
- **GIVEN** antoine has `admin` on `/` and is cited in no other `.permissions`
- **WHEN** the gateway computes his role on `juridique/statuts.md` (`juridique/` has `inherit: false`)
- **THEN** it obtains `none`

#### Scenario: legacy flag only
- **GIVEN** zoe has `admin: true` in the directory and no grant in any `.permissions`
- **WHEN** the gateway computes her rights
- **THEN** she is not a repository admin and her role on `dev/` is the one `@all` gives

### Requirement: Rights on .permissions files
A `D/.permissions` file SHALL be readable by any identity that has at least `read` on D, and by it alone. Creating, modifying or deleting it MUST require the `admin` role on D, computed in the permissions state of the base commit.

#### Scenario: who sees which .permissions (L10)
- **WHEN** claire, carole and bob clone
- **THEN** claire sees `rh/.permissions` but never `rh/direction/.permissions`; bob sees `users/bob/.permissions` but never `users/alice/.permissions`

#### Scenario: deletion of a .permissions (S08)
- **WHEN** bob (`write` on `dev/`) pushes `git rm dev/.permissions`, then carole (`admin` on `rh/direction/`) pushes `git rm rh/direction/.permissions`
- **THEN** the first push is refused (`non-autorise`), the second accepted

### Requirement: Rights on .org
The `grants` of the `.permissions` MUST NOT apply to `.org/`. `.org/` SHALL be readable by an identity if and only if it has at least `read` on the root `/`; it MUST NOT be served to an identity whose view is empty (HTTP 403, `vue-filtree` capability). In the view, it appears from the first valid permissions state of the history. Only repository admins MUST be able to create, modify or delete a file under `.org/`.

#### Scenario: member who modifies their own group (M14a)
- **WHEN** carole adds `julien` in `.org/groups/rh.yaml` and pushes
- **THEN** the push is refused (`non-autorise`), although she is a member

#### Scenario: identity without access to the root (L08)
- **GIVEN** the variant without `@all` at the root
- **WHEN** `prestataire` clones
- **THEN** their view contains `company-brain/` and `dev/`, but not `.org/`

#### Scenario: identity without a group (L09)
- **WHEN** zoe clones the main set
- **THEN** her view contains `.org/users.yaml` and all the `.org/groups/*.yaml` files

### Requirement: Who administers a folder
A folder that inherits SHALL be administered by whoever has `admin` on it through the chain, repository admins included. A folder with `inherit: false` is administered only by the principals its own `.permissions` (or a deeper one) grants `admin`; a pushed `.permissions` with `inherit: false` and no `admin` grant is refused (`format-permissions`). Every push that changes the root `.permissions` or `.org/` MUST leave at least one repository admin (code `format`, message `the root .permissions must grant admin to at least one person (the repository admins)`).

#### Scenario: closed folder needs its own admin
- **WHEN** antoine pushes a `juridique/.permissions` with `inherit: false` and only `"@managers": read`
- **THEN** the push is refused with the `format` code

#### Scenario: closed folder kept by its own admin
- **GIVEN** `juridique/.permissions` contains `inherit: false`, `"@managers": read` and `julien: admin`
- **WHEN** julien modifies `juridique/.permissions`, then antoine
- **THEN** julien is accepted, antoine is refused (`non-autorise`)

### Requirement: Set of readers of a path
The set of readers of a path P in a permissions state SHALL be the pair (A, S): A is true if `@all` gives at least `read` on P through the effective inheritance chain; S is the set of identifiers that have at least `read` on P (members of the cited groups, cited identifiers, repository admins), and S is empty when A is true (everyone already reads). Two paths MUST have the same readers if and only if their pairs are equal. The readers of `.org/` are those of the root `/`, and a service account with root read access can read `.org/`.

#### Scenario: readers of the reference set
- **WHEN** the gateway computes the set of readers
- **THEN** `dev/choix-tech.md` and `rh/politique-rh.md` both have (true, {})
- **AND** `rh/direction/grille-salaires.md` has (false, {antoine, carole, etienne}) and `users/alice/notes.md` has (false, {alice, antoine, etienne})

### Requirement: Readers included in those of another path
With (A_P, S_P) and (A_Q, S_Q) the sets of readers of paths P and Q in the same permissions state, the readers of Q SHALL be included in those of P if and only if: A_P is true, or A_Q is false and S_Q is included in S_P. Thus any identity that reads Q also reads P.

#### Scenario: inclusions of the reference set (X04, X06)
- **WHEN** the gateway compares the readers
- **THEN** those of `rh/direction/note-interne.md` (false, {antoine, carole, etienne}) are included in those of `rh/note-interne.md` (true, {}), but not the reverse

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

### Requirement: Permissions cache indexed by the head
A permissions cache indexed by the identifier of the head commit read by the request SHALL be allowed, because it cannot be stale; no other permissions cache MUST exist (no lifetime, no per-user cache independent of the commit).

#### Scenario: cache reused for the same head
- **GIVEN** the gateway has computed bob's permissions on head H1
- **WHEN** a new request from bob still reads H1
- **THEN** it can reuse that computation; if it reads H2, it recomputes on H2
