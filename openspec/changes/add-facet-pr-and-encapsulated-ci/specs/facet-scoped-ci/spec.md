# Spec Delta

## ADDED Requirements

### Requirement: one isolated technical repository per CI scope

GitFacet MUST map each normalized CI scope path to one private technical GitHub repository keyed by
`(workspace, repository, scope)`. The repository MUST contain only the scope's service-account
facet, its allowed workflow definitions and generated provenance. It MUST NOT be a customer-facing
clone route, source-repository member, or cross-scope object source.

#### Scenario: scope export is isolated

- **GIVEN** `build/` and `crm/` are configured scopes
- **WHEN** GitFacet exports both scopes
- **THEN** it creates two opaque private technical repositories
- **AND** the `build/` repository cannot resolve a `crm/` object, ref or workflow

### Requirement: jobs use dedicated service accounts

Every job, scheduled run and manual dispatch MUST use the scope's dedicated ADR-015 `agent-*`
service account. The PR author, reviewer and browser session MUST NOT determine the job facet or
job credentials.

#### Scenario: narrow author triggers a build

- **GIVEN** a user may write `build/` but cannot read `crm/`
- **WHEN** the user triggers `ci.yml`
- **THEN** the job runs with the `build/` service-account facet
- **AND** it cannot read or export `crm/`

### Requirement: managed and BYO providers are separated

Managed GitHub Actions MUST use a GitFacet-managed organization with tenant quotas and caps. BYO
GitHub Actions MUST use a customer GitHub App installation and direct customer billing. Tokens,
installation IDs, technical repositories and webhook credentials MUST never cross provider modes.

#### Scenario: managed quota is exhausted

- **GIVEN** a tenant has reached its concurrent-run quota
- **WHEN** another scope job is requested
- **THEN** GitFacet returns a bounded retryable response
- **AND** it does not run the job in another tenant's repository or organization

### Requirement: workflow policy is admin-only

A workflow policy file such as `scope/.github/workflows/.permissions` MUST support `inherit: false`
and an explicit admin-only write grant. Server routes and the gateway MUST reject non-admin
workflow edits after resolving the caller against current `main`.

#### Scenario: workflow tampering is refused

- **GIVEN** a user has `write` on `build/` but is not an admin of the workflow policy path
- **WHEN** the user adds a step that references a secret or changes workflow permissions
- **THEN** the proposal or push is refused
- **AND** no technical repository ref or GitHub run is updated

### Requirement: Actions features are encapsulated

GitFacet MUST support `pull_request`, `push` on `main`, `schedule`, `workflow_dispatch` inputs,
`concurrency`, protected environment deployments, live status badges, logs and artifacts through
its filtered control plane. Technical repository tokens MUST never be returned to callers.

#### Scenario: scheduled and manual jobs share policy

- **GIVEN** a scope has a cron workflow and a schema with `mode` input
- **WHEN** GitHub starts the cron or a writer dispatches `mode=full`
- **THEN** both runs use the scope service account and environment policy
- **AND** the manual request cannot cancel or inspect another scope's concurrency group
