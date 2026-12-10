## Purpose

Define the single algorithm that gives the effective role of an identity (person or agent) on a path of the repository, in a given permissions state, as well as the rules specific to the `.org/` folder, to the `.permissions` files and to the set of readers of a path. Reading (`vue-filtree` capability) and writing (`controle-push` capability) both use this algorithm.

Terms: a "role" is `none`, `read` (read), `write` (read and modify) or `admin` (read, modify and change permissions). A "super-admin" is an identifier listed in `.org/admins.yaml`. "Inherit" means that a folder receives the permissions of its parent folders. The "permissions state" of a commit is the content of all its permission files (`.org/` and the `.permissions`). A "Git operation" is a complete `git clone`, `git fetch` (or `git pull`) or `git push`, which `git` performs in several HTTP requests (for example the reference advertisement, then the request or the sending of the objects). The "base commit" of a push is the head of `main` of the upstream repository (the GitHub repository that is authoritative) read at the start of the request that receives the pushed commits.

Reference set of the scenarios: `brain/` migrated to the MVP format, fully described in `design.md` (section "File format: complete examples"). In short: super-admins `antoine` and `etienne`; groups `dev` = {alice, bob}, `rh` = {carole, claire}, `rh-directors` = {carole}, `managers` = {alice, julien}; agent `agent-brain`; `/.permissions` gives `@all: read`; `company-brain/` gives `@dev: write` and `agent-brain: read`; `dev/` gives `@dev: write` and `alice: admin`; `rh/` gives `@all: read`, `@rh: write`, `@rh-directors: admin`; `rh/direction/` (which contains `grille-salaires.md`) has `inherit: false` and gives `@rh-directors: admin`. Zoé (`zoe`) is an employee of the domain who appears in no file.

## ADDED Requirements

### Requirement: Resolution algorithm
The role of identity U on path P in a permissions state SHALL be computed as follows: if U is a super-admin, `admin`; otherwise, with D = P if P is a folder, or the folder that contains P, start from `none` and walk each folder from the root down to D: if it contains a `.permissions`, reset to `none` when `inherit` is `false`, then keep the maximum with the `grants` entries that designate U.

#### Scenario: roles of the brain people on the folders
- **GIVEN** `brain/` migrated, at the head of `main`
- **WHEN** the gateway computes the roles
- **THEN** it obtains: bob → `read` on `rh/politique-rh.md`, `write` on `dev/choix-tech.md`, `none` on `rh/direction/grille-salaires.md`
- **AND** claire → `write` on `rh/`, `none` on `rh/direction/`; carole → `admin` on `rh/` and on `rh/direction/`
- **AND** alice → `admin` on `dev/`, `write` on `company-brain/`, `read` on `rh/`; julien and zoé → `read` everywhere except `none` on `rh/direction/`

#### Scenario: path of a folder that does not exist yet
- **GIVEN** the folder `dev/notes/` does not exist
- **WHEN** the gateway computes bob's role on `dev/notes/idee.md`
- **THEN** it obtains `write`, inherited from `dev/.permissions`

### Requirement: Role order and strongest role
Roles SHALL be ordered `none` < `read` < `write` < `admin`, each role including the rights of the lower roles. When several entries designate the same identity, at the same level or at different levels, the strongest role MUST win. A deeper level can never reduce a role, except through `inherit: false`.

#### Scenario: several entries at the same level
- **GIVEN** `rh/.permissions` gives `@all: read` and `@rh: write`
- **WHEN** the gateway computes the role of claire, member of `rh`, on `rh/politique-rh.md`
- **THEN** it obtains `write`

#### Scenario: a deeper read does not remove a write
- **GIVEN** a file `dev/archives/.permissions` that gives `bob: read`, without `inherit: false`
- **WHEN** the gateway computes bob's role on `dev/archives/2025.md`
- **THEN** it obtains `write`, inherited from `dev/.permissions`

### Requirement: No access by default
An identity that no `grants` entry designates and that is not a super-admin MUST have the role `none`. A repository without any `.permissions` therefore only gives access to the super-admins and, for humans, to `.org/`.

#### Scenario: agent without rights
- **GIVEN** an agent `agent-ci` declared in `.org/agents.yaml` and cited in no `grants`
- **WHEN** the gateway computes its role on `company-brain/SKILL.md`
- **THEN** it obtains `none`

### Requirement: Inheritance cut
When a `.permissions` contains `inherit: false`, the roles inherited from parent folders MUST be ignored for that folder and its subfolders; only its own `grants`, those of its subfolders and the super-admins apply. Modifying a parent's `.permissions` never lifts this cut.

#### Scenario: HR management folder
- **GIVEN** `rh/direction/.permissions` contains `inherit: false` and `"@rh-directors": admin`
- **WHEN** the gateway computes the role of claire, member of `rh` (`write` on `rh/`), on `rh/direction/grille-salaires.md`
- **THEN** it obtains `none`

#### Scenario: widening the parent has no effect
- **GIVEN** Carole adds `"@managers": write` in `rh/.permissions`
- **WHEN** the gateway then computes julien's role on `rh/direction/grille-salaires.md`
- **THEN** it still obtains `none`

### Requirement: Group membership
An `@g` entry SHALL designate exactly the identifiers listed in `members` of `.org/groups/g.yaml`. `@all` SHALL designate any authenticated human person (`identite` capability), never an agent. An agent is a member of no group and receives its rights through its identifier. The comparison of identifiers MUST be exact.

#### Scenario: agent never covered by @all
- **GIVEN** `/.permissions` gives `@all: read`
- **WHEN** the gateway computes the role of `agent-brain` on `dev/choix-tech.md`
- **THEN** it obtains `none`
- **AND** on `company-brain/SKILL.md` it obtains `read`, granted by name

### Requirement: Super-admins
An identifier listed in `.org/admins.yaml` SHALL have the role `admin` on any path outside `.org/`, including under a folder with `inherit: false`, and all rights on `.org/`. Only a human person can be a super-admin.

#### Scenario: super-admin in a cut folder
- **GIVEN** antoine is in `.org/admins.yaml` and is cited in no `.permissions`
- **WHEN** the gateway computes his role on `rh/direction/grille-salaires.md`
- **THEN** it obtains `admin`

### Requirement: Rights on .permissions files
A `D/.permissions` file SHALL be readable by any identity that has at least `read` on D, and by it alone. Creating, modifying or deleting it MUST require the `admin` role on D, computed in the permissions state of the base commit.

#### Scenario: who sees which .permissions
- **GIVEN** `brain/` migrated
- **WHEN** bob and claire clone
- **THEN** their views contain `/.permissions`, `rh/.permissions` and `dev/.permissions`
- **AND** neither contains `rh/direction/.permissions`, which carole, antoine and etienne see

### Requirement: Rights on .org
The `grants` of the `.permissions` MUST NOT apply to `.org/`. In any valid permissions state, `.org/` SHALL be readable by any authenticated human person, and never by an agent; in the view, it therefore appears from the first valid permissions state of the history, not before (`vue-filtree` capability). Only super-admins MUST be able to create, modify or delete a file under `.org/`.

#### Scenario: member who modifies their own group
- **WHEN** the gateway computes carole's rights on `.org/groups/rh.yaml`
- **THEN** she can read it but not modify it, although she is a member

#### Scenario: agent without access to .org
- **WHEN** `agent-brain` clones
- **THEN** its view does not contain `.org/`

#### Scenario: employee without a group
- **WHEN** zoé clones
- **THEN** her view contains `.org/admins.yaml`, `.org/agents.yaml` and all the `.org/groups/*.yaml` files

### Requirement: Folder without a local admin
A folder for which no `.permissions` gives `admin` to anyone SHALL be accepted, including with `inherit: false`: the super-admins administer it. The presence of at least one super-admin MUST remain guaranteed by the format of `.org/admins.yaml`.

#### Scenario: document administered by the super-admins only
- **GIVEN** a `juridique/.permissions` containing `inherit: false` and `"@managers": read`, without any `admin`
- **WHEN** Étienne pushes it
- **THEN** the push is accepted
- **AND** only antoine and etienne can then modify `juridique/.permissions`

### Requirement: Set of readers of a path
The set of readers of a path P in a permissions state SHALL be the pair (A, S): A is true if `@all` gives at least `read` on P through the effective inheritance chain; S is the set of identifiers that have at least `read` on P (members of the cited groups, cited identifiers, super-admins), reduced to the agents only when A is true. Two paths MUST have the same readers if and only if their pairs are equal. For `.org/`, A is true and S is empty.

#### Scenario: readers of the brain folders
- **GIVEN** `brain/` migrated
- **WHEN** the gateway computes the set of readers
- **THEN** `dev/choix-tech.md`, `rh/politique-rh.md` and `.org/groups/rh.yaml` all have (true, {})
- **AND** `company-brain/SKILL.md` has (true, {agent-brain}) and `rh/direction/grille-salaires.md` has (false, {antoine, carole, etienne})

### Requirement: Readers included in those of another path
With (A_P, S_P) and (A_Q, S_Q) the sets of readers of paths P and Q in the same permissions state, the readers of Q SHALL be included in those of P if and only if: A_Q true implies A_P true, and each identifier of S_Q is in S_P or, when A_P is true, is a human person (identifier without the `agent-` prefix). Thus any identity that reads Q also reads P. Two paths with the same readers each have readers included in those of the other.

#### Scenario: inclusions in brain
- **GIVEN** `brain/` migrated
- **WHEN** the gateway compares the readers
- **THEN** those of `rh/direction/grille-salaires.md` (false, {antoine, carole, etienne}) are included in those of `rh/politique-rh.md` (true, {})
- **AND** those of `rh/politique-rh.md` (true, {}) are included in those of `company-brain/SKILL.md` (true, {agent-brain}), but not the reverse, since `agent-brain` does not read `rh/`

### Requirement: A single reference state per request
Each HTTP request of a Git operation MUST read the head of `main` of the upstream repository and make all its permission decisions on that state: on read, it closes the history of permission states; for the request that receives a push, it is the base commit, valid for all the pushed commits. The gateway keeps nothing between two requests: if the head changed between two requests of the same operation, the request that no longer matches MUST be refused, and the client starts again.

#### Scenario: head changed between two requests of a clone
- **GIVEN** the first request of bob's clone (reference advertisement) read the head H1 and advertised the head of his view of H1
- **WHEN** a commit H2 that modifies `dev/` arrives on `main`, then the next request (object request) reads H2 and receives a request for the view head of H1
- **THEN** this request is refused and the clone fails without writing anything on bob's side
- **AND** a new `git clone` by bob succeeds on H2

#### Scenario: revocation effective at the next operation
- **GIVEN** a super-admin removes carole from `.org/groups/rh-directors.yaml` through a push via the gateway
- **WHEN** carole runs `git fetch` one second later
- **THEN** the gateway reads the new head, computes the permissions on that state, and `rh/direction/` is no longer in her view

#### Scenario: one cannot grant oneself a right to use it in the same push
- **GIVEN** claire has `write` on `rh/` at the base commit
- **WHEN** she pushes a first commit that adds `"claire": admin` in `rh/.permissions` and a second that creates `rh/notes.md`
- **THEN** the whole push is refused, since her role is computed on the base commit for all the commits of the push
- **AND** `git push` displays `remote: git-acl: refusé : rh/.permissions : non-autorise : écriture non autorisée sur ce chemin`

### Requirement: Permissions cache indexed by the head
A permissions cache indexed by the identifier of the head commit read by the request SHALL be allowed, because it cannot be stale; no other permissions cache MUST exist. On a very active repository, a clone can occasionally fail when the head changes between its requests; the frequency of these failures is to be measured.

#### Scenario: cache reused for the same head
- **GIVEN** the gateway has computed bob's permissions on head H1
- **WHEN** a new request from bob still reads H1
- **THEN** it can reuse that computation; if it reads H2, it recomputes on H2
