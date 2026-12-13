# onboarding-memory-bootstrap — canonical specification

> Canonical specification synced from `openspec/changes/add-onboarding-memory-bootstrap/` on December 13, 2026.

## Purpose

Define first-user onboarding for a GitFacet memory repository and safe access setup for an existing GitHub repository.

### Requirement: least-privilege repository creation

The onboarding UI MUST direct an administrator to GitHub's repository creation or template-generation page. It MUST use the existing App permissions, and MUST NOT require or request `administration: write`.

#### Scenario: organization repository URL

- **GIVEN** a connected organization account and a valid repository name
- **WHEN** the administrator selects Create empty memory
- **THEN** the UI opens the encoded GitHub organization repository form with private visibility

#### Scenario: template repository

- **GIVEN** a validated `owner/name` memory template
- **WHEN** the administrator starts creation
- **THEN** the UI opens that repository's `/generate` page

### Requirement: explicit bootstrap confirmation

When a repository has no existing directory (`empty_repo` or `needs_bootstrap`), the UI MUST show the exact proposed files and MUST require an explicit confirmation before any bootstrap commit. It MUST show the branch and offer an agent prompt.

#### Scenario: existing repository needs bootstrap

- **GIVEN** a non-empty repository has neither `.org/identities.yaml` nor `.org/users.yaml`
- **WHEN** the administrator confirms setup
- **THEN** GitFacet writes a canonical version 3 `.org/identities.yaml` directory and creates `.permissions` only when it is absent

### Requirement: directory safety

Generated and validated names MUST match `^[a-z0-9][a-z0-9._-]*$`, be at most 64 characters, and reserve `agent-` for `type: service`. Directory validation MUST reject duplicate lowercased emails, duplicate `(iss, sub)` pairs, unknown fields, control characters in `sub`/`email`/`iss`, invalid `owner` references, and conflicting `.org/identities.yaml` + `.org/users.yaml` files. Self-validation MUST verify the generated directory passes every rule before any preview or commit.

#### Scenario: unsafe email and collision helper

- **GIVEN** an email local part contains uppercase or punctuation and the base name is in a caller-supplied list
- **WHEN** onboarding derives a username
- **THEN** it returns a normalized valid name with a free numeric suffix

### Requirement: status inspection and directory isolation

Inspection MUST distinguish `ready`, `empty_repo`, `needs_bootstrap`, `needs_member`, and `invalid_directory`, recognizing canonical `.org/identities.yaml` (version 3) and legacy `.org/users.yaml` (version 2). Invalid YAML, schema violations, or simultaneous `.org/identities.yaml` and `.org/users.yaml` MUST return `invalid_directory` and MUST never be overwritten automatically. Before allowing direct bootstrap on a repository without a directory, existing `.permissions` (root and nested) and `.org/groups/*.ya?ml` files MUST be validated against `server/crates/acl/src/parse.rs` rules; ACL syntax/schema errors, unknown `@group` references, or grants/group memberships naming ANY individual principal MUST fail closed as `invalid_directory` (`422`), independent of the caller-chosen `username`.

Workspace `org:admin` roles MUST NEVER read, disclose, or mutate an existing repository directory. When an existing valid directory omits the signed-in caller (`needs_member`) or is malformed (`invalid_directory`), inspection MUST return `canDirectCommit: false`, `proposedFiles: []`, `hasRootPermissions: null`, and `directoryPath: null`, MUST derive the caller's username without consulting existing directory names (preventing a username-existence oracle), MUST NOT include existing directory data in any error or agent prompt, and `POST` MUST refuse direct commits (`403 forbidden` for `needs_member`, `422 invalid_directory` for `invalid_directory`).

#### Scenario: existing directory excludes workspace admin

- **GIVEN** a repository already contains a valid `.org/identities.yaml` or `.org/users.yaml` that does not list the signed-in workspace admin
- **WHEN** the workspace admin opens access setup or sends `POST /api/org/repos/[id]/bootstrap`
- **THEN** inspection returns `needs_member` with `canDirectCommit: false`, no proposed files, no disclosed member names, a caller-only agent prompt, and `POST` refuses with `403 forbidden`

#### Scenario: malformed or conflicting directory

- **GIVEN** `.org/identities.yaml` or `.org/users.yaml` has YAML or version/schema errors, or both files exist together
- **WHEN** the administrator opens access setup
- **THEN** the status is `invalid_directory` with `canDirectCommit: false` and the caller-only repair agent prompt is offered without leaking existing file contents

### Requirement: atomicity

For an uninitialized repository with commits, all proposed files MUST be committed atomically from the inspected head and branch movement MUST use compare-and-swap. A zero-commit repository MUST be seeded through Contents API writes.

#### Scenario: concurrent branch movement creates directory

- **GIVEN** another commit adds a directory after inspection while bootstrap prepares a commit
- **WHEN** bootstrap retries from the new head
- **THEN** it detects `needs_member` on the new head, refuses with `403 forbidden`, and never overwrites the concurrent commit

#### Scenario: existing ACL conflicts with single-user bootstrap

- **GIVEN** a repository without `.org/identities.yaml` or `.org/users.yaml` already contains a root or nested `.permissions` or `.org/groups/*.yaml` file with schema errors or any named individual principal (even matching the caller-requested `username`)
- **WHEN** the administrator opens access setup or sends `POST /api/org/repos/[id]/bootstrap`
- **THEN** inspection returns `invalid_directory` with `canDirectCommit: false` and `POST` refuses with `422 invalid_directory`

### Requirement: authorization and no secret leakage

Bootstrap routes MUST require an enabled workspace repository (`repo.enabled`, returning `404 not_found` when disabled). Mutating routes MUST enforce exact origin, current session, Clerk organization-admin re-verification, repository ownership, explicit confirmation, and repository-directory isolation. Installation tokens MUST be least privilege and MUST NOT be logged or returned.

#### Scenario: protected branch

- **GIVEN** GitHub refuses the direct branch update because the branch is protected
- **WHEN** the administrator confirms setup
- **THEN** no branch is overwritten and the UI highlights the copy-pasteable agent prompt with pull-request guidance
