# Spec Delta

## ADDED Requirements

### Requirement: environments are scoped to repository and CI path

Variables, secrets, approvals and deployment records MUST be keyed by `(repository, ci_scope_path,
environment)`. They MUST NOT be repository-global or independently faceted per variable.

#### Scenario: same environment name remains isolated

- **GIVEN** `build/staging` and `crm/staging` both exist
- **WHEN** a caller lists staging variables for `build/`
- **THEN** only `build/staging` names and statuses are returned
- **AND** no `crm/` value, log or deployment is disclosed

### Requirement: access follows current main permissions

The server MUST resolve environment access from current `main` `.permissions` at the scope path.
`admin` may manage values, workflow definitions and protected deployment approvals. `write` may
open proposals, trigger non-protected `ci` and `staging`, and view names, statuses, logs and
artifacts. `read` may view statuses, logs and artifacts. No grant MUST receive the same response as
a missing scope.

#### Scenario: writer cannot approve production

- **GIVEN** a caller has `write` on `build/`
- **WHEN** the caller requests a `production` approval
- **THEN** the server returns the no-access response
- **AND** no deployment, environment name or secret value is disclosed

### Requirement: secret values are write-only and encrypted

`gfct secret set` and the UI MUST encrypt secret values client-side with the GitHub Environments
API LibSodium public key before submission. GitFacet MUST never store or return plaintext values,
including during `.env` import, rotation, logs, artifacts and audit events. Secret names and
rotation metadata MAY be visible to permitted writers.

#### Scenario: secret rotation leaves no plaintext

- **GIVEN** an admin imports a `.env` file for `build/staging`
- **WHEN** GitFacet updates GitHub Environment secrets
- **THEN** only encrypted payloads and metadata are retained
- **AND** a later API read returns the name and timestamp but not the value

### Requirement: protected deployments require fresh approval

Production environments MUST be protected. Approval MUST resolve the caller's current admin grant
immediately before the GitHub deployment approval and MUST be invalidated by a new commit,
permission revocation or workflow policy change.

#### Scenario: revoked approval cannot deploy

- **GIVEN** an admin approved a deployment
- **WHEN** the admin loses `build/` access or the commit changes
- **THEN** the approval is invalidated before deployment
- **AND** GitFacet does not approve the GitHub Environment

### Requirement: logs and artifacts are permission-filtered

Status badges, check details, logs, artifacts and short-lived download URLs MUST be filtered by the
caller's current scope rights. Secret-looking values MUST be redacted at the proxy boundary. An
unknown or hidden artifact MUST return the same response.

#### Scenario: hidden artifact is not enumerable

- **GIVEN** a caller has `read` on `build/` only
- **WHEN** the caller requests a `crm/` artifact URL
- **THEN** the server returns the missing-artifact response
- **AND** it does not reveal the workflow, path, run ID, branch or artifact size
