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

When a repository has no existing directory (`empty_repo` or `needs_bootstrap`), the UI MUST show the exact proposed files and MUST require an explicit confirmation before any bootstrap commit. It MUST show the branch.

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
- **AND** the base name is the one the gateway derives from the same email (`asauvage2+qa@gmail.com` → `asauvage2-qa`), with the shared rule of `server/crates/core/src/person_id_vectors.json`

### Requirement: status inspection and directory isolation

Inspection MUST distinguish `ready`, `empty_repo`, `needs_bootstrap`, `needs_member`, and `invalid_directory`, recognizing canonical `.org/identities.yaml` (version 3) and legacy `.org/users.yaml` (version 2). Invalid YAML, schema violations, or simultaneous `.org/identities.yaml` and `.org/users.yaml` MUST return `invalid_directory` and MUST never be overwritten automatically. Before allowing direct bootstrap on a repository without a directory, existing `.permissions` (root and nested) and `.org/groups/*.ya?ml` files MUST be validated against `server/crates/acl/src/parse.rs` rules; ACL syntax/schema errors, unknown `@group` references, or grants/group memberships naming ANY individual principal MUST fail closed as `invalid_directory` (`422`), independent of the caller-chosen `username`.

Workspace `org:admin` roles alone MUST NEVER read, disclose, or mutate an existing repository directory; only a caller with a proof of their own GitHub write access may add themselves (see "verified self-onboarding"). Without that proof, when an existing valid directory omits the signed-in caller (`needs_member`) or is malformed (`invalid_directory`), inspection MUST return `canDirectCommit: false`, `proposedFiles: []`, `hasRootPermissions: null`, and `directoryPath: null`, MUST derive the caller's username without consulting existing directory names (preventing a username-existence oracle), MUST NOT include existing directory data in any error, and `POST` MUST refuse direct commits (`403 unverified` without a proof, `403 forbidden` for `needs_member` when the caller did not review joining, `422 invalid_directory` for `invalid_directory`).

#### Scenario: existing directory excludes workspace admin

- **GIVEN** a repository already contains a valid `.org/identities.yaml` or `.org/users.yaml` that does not list the signed-in workspace admin, who has no proof of GitHub write access
- **WHEN** the workspace admin opens access setup or sends `POST /api/org/repos/[id]/bootstrap`
- **THEN** inspection returns `needs_member` with `canDirectCommit: false`, no proposed files, no disclosed member names, and `POST` refuses with `403 unverified`

#### Scenario: malformed or conflicting directory

- **GIVEN** `.org/identities.yaml` or `.org/users.yaml` has YAML or version/schema errors, or both files exist together
- **WHEN** the administrator opens access setup
- **THEN** the status is `invalid_directory` with `canDirectCommit: false` and an error asks to fix the directory in Git, without leaking existing file contents

### Requirement: verified self-onboarding

Every bootstrap commit, in a new or an existing directory, MUST require proof that the signed-in person can write to the repository with their own GitHub account. The proof MUST come from GitHub, asked with that person's user token, and never from the GitHub App's installation or from a workspace role. It MUST be bound to the person, the workspace and the repository, MUST expire after at most ten minutes, and MUST be cancelled by a later refusal. Connecting a GitHub account already proves, with the same kind of user token, that the person administers that account: for thirty minutes this MUST count as proof for the repositories of that installation, for that person and workspace only, so they are not sent to GitHub twice. The user token MUST be revoked after the check and never stored. When the served branch is protected against direct pushes, only a GitHub admin of the repository passes, because the App may be allowed to bypass that protection.

With that proof, a person missing from a valid directory MAY add themselves: an entry without `admin`, and an `admin` grant in the root `.permissions`, which makes them a repository admin (ADR-019; they could already change `.org/` on GitHub). Every existing entry, grant and comment is kept. The preview is a Git diff in a pop-up, and committing it is the explicit confirmation. For an existing directory it MUST show only the lines about the caller, and MUST say how many other lines the commit rewrites without showing them. The commit MUST carry the digest given with that preview, which covers every line written, hidden ones included; without it the commit is refused (`422`), and if the result would differ nothing is written (`409 changed`). The digest MUST be keyed, so that it can't be used to check guesses about hidden lines. A name already in the directory or in the root grants MUST be refused. In a new directory the caller is repository admin and has an `admin` grant in the root `.permissions` when that file is created.

#### Scenario: a verified writer joins

- **GIVEN** a valid directory without the caller, and a proof that the caller can push to the repository
- **WHEN** the caller confirms the preview
- **THEN** one commit adds their entry, without `admin`, and their root `admin` grant, and changes nothing else

#### Scenario: GitHub was just connected

- **GIVEN** the caller connected the GitHub account a few minutes ago and enabled one of its repositories
- **WHEN** they open access setup
- **THEN** they review the diff directly, without another trip to GitHub

#### Scenario: setup skipped during onboarding

- **GIVEN** a workspace admin who is in no directory entry of an enabled repository, because they skipped setup or the repository is empty
- **WHEN** they open the repository, its reader, or the Team page
- **THEN** they are offered to add themselves, and prove their GitHub write access at that point
- **AND** GitHub sends them back to that same page, where the diff opens or the refusal is shown, never to onboarding

#### Scenario: only the App can write

- **GIVEN** the App's installation can write to the repository but the caller's own GitHub account cannot
- **WHEN** the caller verifies their access or sends `POST /api/org/repos/[id]/bootstrap`
- **THEN** no proof is issued and nothing is written

#### Scenario: directory changes after the preview

- **GIVEN** the caller reviewed creating a directory, and one appears before the commit (or the reverse), or any line of the files to commit changes
- **WHEN** the commit is attempted
- **THEN** it is refused, and the caller reviews the new changes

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

### Requirement: bootstrap-only direct GitHub writes

The onboarding bootstrap route is the sole web write path that may use a GitHub installation token
to create the first directory. It is allowed only while the repository has no canonical
`.org/identities.yaml` (or legacy `.org/users.yaml`) and MUST apply the same folder-name and
reserved-name validation before its direct commit. Once the directory exists, identity and
permission mutations MUST use the authenticated GitFacet gateway with the calling user's minted
identity token, so the gateway performs the caller ACL, folder-name, push-policy and audit checks.

#### Scenario: post-bootstrap mutation uses the gateway

- **GIVEN** `.org/identities.yaml` exists on the served branch
- **WHEN** a caller changes identities or folder permissions from the web app
- **THEN** the web app pushes through the GitFacet gateway as that caller and never writes the
  repository through the GitHub installation API

#### Scenario: bootstrap is the direct-write exception

- **GIVEN** the repository has no canonical directory
- **WHEN** the verified onboarding confirmation is committed
- **THEN** only the bootstrap route may use the GitHub installation token, after validating the
  proposed directory and existing ACL files

### Requirement: authorization and no secret leakage

Bootstrap routes MUST require an enabled workspace repository (`repo.enabled`, returning `404 not_found` when disabled). Mutating routes MUST enforce exact origin, current session, Clerk organization-admin re-verification, repository ownership, the caller's own GitHub write access, explicit confirmation, and repository-directory isolation. Installation tokens MUST be least privilege and MUST NOT be logged or returned.

#### Scenario: protected branch

- **GIVEN** GitHub refuses the direct branch update because the branch is protected
- **WHEN** the administrator confirms setup
- **THEN** no branch is overwritten and the UI says why GitHub refused the commit

### Requirement: managed auto-provisioning uses the separate Storage App

Managed workspace creation MUST auto-provision a private repository through the separate
`gitfacet-storage` GitHub App installed only on the storage organization (`gitfacet-repos` or a
configured storage pool). The managed path MUST NOT use customer GitHub OAuth or the customer BYO
GitHub App. Customer-org BYO GitHub MUST remain least privilege and MUST NOT require or receive
`administration: write`.

#### Scenario: managed workspace does not require customer GitHub

- **GIVEN** a user creates a workspace without connecting a customer GitHub account
- **WHEN** managed provisioning runs
- **THEN** the Storage App creates the isolated private repository
- **AND** no customer-org token is requested

#### Scenario: BYO App stays least privilege

- **GIVEN** a customer connects an optional BYO GitHub App
- **WHEN** the app is configured for a customer organization
- **THEN** its permissions exclude `administration: write`
- **AND** it is not used to provision managed storage

### Requirement: managed onboarding has three steps

Managed onboarding MUST cut over to exactly `Workspace`, `Team`, and `Done`. Workspace creation
starts provisioning, Team handles member invitations, and Done shows the stable public clone URL
and a “Start from an existing repository” section using `git remote set-url origin` followed by pull and push. Optional BYO GitHub
MUST be offered in Workspace Settings as a Phase 2 backup origin, not as an onboarding prerequisite.

#### Scenario: onboarding finishes without repository selection

- **GIVEN** a managed workspace has reached `ready`
- **WHEN** its owner completes the Team step
- **THEN** Done displays the public clone URL and a “Start from an existing repository” section with checkout instructions
- **AND** the flow has not required a customer repository or GitHub OAuth connection

#### Scenario: provisioning remains pending

- **GIVEN** managed provisioning is pending or failed
- **WHEN** the owner reaches Done
- **THEN** the UI shows a retryable pending or failed state
- **AND** it does not show storage organization, installation, or opaque repository details

### Requirement: customer bootstrap rules remain scoped

The existing explicit bootstrap, verified self-onboarding, directory isolation, and least-privilege
rules MUST continue to apply to customer-owned repositories. They MUST NOT be used to grant a
customer App access to managed storage. Once a managed repository has its initial atomic directory
commit, ordinary identity and permission changes MUST use the authenticated GitFacet gateway.

#### Scenario: managed initial state is atomic

- **GIVEN** a managed repository has been created with `auto_init: false`
- **WHEN** provisioning completes its first commit
- **THEN** `.org/identities.yaml` and `.permissions` are written atomically
- **AND** subsequent mutations use the gateway rather than a customer GitHub App
