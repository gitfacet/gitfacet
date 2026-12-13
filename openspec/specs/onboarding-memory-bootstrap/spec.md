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

The UI MUST show the exact proposed files and MUST require an explicit confirmation before any bootstrap commit. It MUST show the branch and offer an agent prompt.

#### Scenario: existing repository needs bootstrap

- **GIVEN** a repository has no `.org/users.yaml`
- **WHEN** the administrator confirms setup
- **THEN** GitFacet writes a version 2 directory and creates `.permissions` only when it is absent

### Requirement: directory safety

Generated names MUST match `^[a-z0-9][a-z0-9._-]*$`, be at most 64 characters, and never start with `agent-`. Existing names MUST be avoided with `-2`, `-3`, and so on. Invalid or duplicate names MUST be rejected.

#### Scenario: unsafe email and collision

- **GIVEN** an email local part contains uppercase or punctuation and the base name is already present
- **WHEN** onboarding derives a username
- **THEN** it returns a normalized valid name with a free numeric suffix

### Requirement: status inspection

Inspection MUST distinguish `ready`, `empty_repo`, `needs_bootstrap`, `needs_member`, and `invalid_directory`. Invalid YAML or schema MUST never be overwritten automatically.

#### Scenario: malformed directory

- **GIVEN** `.org/users.yaml` exists with YAML or version/schema errors
- **WHEN** the administrator opens access setup
- **THEN** the status is `invalid_directory` and the agent prompt is offered

### Requirement: preservation and atomicity

For a valid directory missing the signed-in administrator, the implementation MUST preserve comments and every existing user while inserting only that administrator. For a repository with commits, all proposed files MUST be committed atomically from the inspected head and branch movement MUST use compare-and-swap. A zero-commit repository MUST be seeded through Contents API writes.

#### Scenario: concurrent branch movement

- **GIVEN** another commit moves the branch after inspection
- **WHEN** bootstrap tries to swap the branch
- **THEN** it retries from the new head and never overwrites the concurrent commit

### Requirement: authorization and no secret leakage

Mutating routes MUST enforce exact origin, current session, Clerk organization-admin re-verification, repository ownership, and explicit confirmation. Installation tokens MUST be least privilege and MUST NOT be logged or returned.

#### Scenario: protected branch

- **GIVEN** GitHub refuses the direct branch update because the branch is protected
- **WHEN** the administrator confirms setup
- **THEN** no branch is overwritten and the UI surfaces the copy-pasteable agent prompt with pull-request guidance
