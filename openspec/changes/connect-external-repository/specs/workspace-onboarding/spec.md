# Spec Delta

## ADDED Requirements

### Requirement: hosting choice at repository creation

Creating a repository (in onboarding or later) MUST ask where it lives: `GitFacet hosts your repository` (default, managed storage) or `Use your existing GitHub or GitLab repository` (`external-repository` capability). The choice MUST be stored on the repository record and MUST NOT change afterwards. Both options MUST expose the same public clone URL form.

#### Scenario: default choice is managed

- **WHEN** an owner creates a workspace without changing the hosting choice
- **THEN** a managed repository is provisioned exactly as before this change

#### Scenario: owner connects an existing GitHub repository

- **WHEN** an owner chooses the existing-repository option, selects `acme-inc/brain` from their GitFacet GitHub App installation, sets the repository name `brain`, acknowledges direct access and completes any bootstrap
- **THEN** the clone URL shown in `Done` is `https://git.gitfacet.com/<workspace_slug>/brain.git`
- **AND** no repository is created in `gitfacet-repos`

#### Scenario: hosting choice cannot be switched

- **GIVEN** a repository created as managed
- **WHEN** an owner looks for a way to point it at an existing GitHub repository
- **THEN** Settings offers no such switch and states that moving a repository between hosting options is not supported

### Requirement: optional external setup steps during onboarding

For an external GitHub repository, onboarding SHALL offer two optional steps after the connection: importing collaborators (in `Team`) and turning on the permissions check on pull requests. Each MUST have a skip action, MUST NOT block `Done`, and MUST say it can be done later in repository Settings. For GitLab, only the permissions check is offered.

#### Scenario: owner sets up both

- **WHEN** the owner imports collaborators in `Team` and turns on the permissions check
- **THEN** `Done` lists both as set up, with the link to make the check required on GitHub

#### Scenario: owner skips both

- **WHEN** the owner skips both steps
- **THEN** `Done` shows the clone URL and a line saying collaborators and the permissions check can be set up later in repository Settings

### Requirement: external repository readiness during onboarding

For an external repository, `Done` MUST be reached only once the connection is acknowledged and valid permission files are at the external head; optional setup steps MUST NOT be required. Until then onboarding MUST show what is missing (installation, repository selection, credential, acknowledgment, bootstrap) and MUST NOT expose a clone URL.

#### Scenario: bootstrap pending

- **GIVEN** the owner selected an external repository without `.org/identities.yaml`
- **WHEN** they reach the end of the `Workspace` step
- **THEN** onboarding shows the proposed bootstrap files and does not move to `Team` until they are written or the owner goes back

#### Scenario: optional steps do not block Done

- **GIVEN** the connection is acknowledged and valid permission files are at the head
- **WHEN** the owner skips both collaborator import and the permissions check
- **THEN** onboarding reaches `Done`, and both remain available in repository Settings

#### Scenario: member accepts an invitation before the external repository is served

- **GIVEN** an invited non-admin member accepts while the external connection is incomplete
- **WHEN** they open the workspace
- **THEN** they see the neutral *workspace repository is still being set up* state, with no upstream host, path or error

## MODIFIED Requirements

### Requirement: user-chosen organization handle and repository name

During onboarding, the workspace creator MUST be allowed to choose both the public organization handle (`<workspace_slug>`) and the initial repository name (`<repo_slug>`, defaulting to `workspace`) without forcing a random suffix on the public handle. Both identifiers MUST be validated strictly before persistence:

- `<workspace_slug>` MUST be 2 to 39 characters long, match `^[a-z0-9-]+$` with no leading hyphen, trailing hyphen, or consecutive `--`, and MUST NOT collide with reserved application or gateway routes (`RESERVED_WORKSPACE_SLUGS`). Since `slugProblem` is strictly narrower than `workspaces_slug_check` and the gateway's `is_workspace_slug` (which both allow trailing or consecutive hyphens), application validation is authoritative and MUST run before persistence.
- `<repo_slug>` MUST be 1 to 100 characters long, match `^[a-z0-9][a-z0-9._-]{0,99}$`, MUST NOT contain `..` or end with `.git`, and MUST NOT collide with reserved workspace section segments (`settings`, `integrations`, `gh`, `mcp`).
- For a managed repository, the backing private repository in `gitfacet-repos` MUST remain generated and opaque (`^r-[0-9a-hjkmnp-tv-z]{26}$`), stored internally in `workspace_repos` and resolved via I4 `upstream_repo`, and MUST NOT be disclosed to browsers, Git clients, or MCP outputs.
- For an external repository, `<repo_slug>` defaults to the external repository's name, normalized to the rule above. The external host and path are shown only to workspace admins in Settings, and MUST NOT appear in Git remotes, member pages, or MCP outputs.

#### Scenario: workspace creator picks custom handle and repository name

- **GIVEN** an authenticated enrolled user creating a workspace named `OVRSEA`
- **WHEN** they set the organization handle to `ovrsea` and the repository name to `second-brain`
- **THEN** the public workspace dashboard lives at `/ovrsea` and the clone URL is `https://git.gitfacet.com/ovrsea/second-brain.git`
- **AND** the underlying GitHub storage repository created in `gitfacet-repos` keeps an opaque `r-<ULID>` name mapped internally without ever surfacing in the UI or Git remotes

#### Scenario: invalid or reserved handle or repository name is rejected

- **WHEN** a creator submits a handle containing uppercase, `--`, or a reserved route (such as `settings` or `api`), or a repository name containing `..`, `.git`, or a reserved section
- **THEN** workspace or repository creation is rejected with a validation error before modifying persistent state

#### Scenario: external repository name proposed as repository slug

- **GIVEN** an owner connects the GitLab project `acme/Company_Brain`
- **WHEN** the repository name step is shown
- **THEN** it proposes `company_brain`, the clone URL uses that slug, and the GitLab path is not part of it
