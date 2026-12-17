# Spec Delta

## ADDED Requirements

### Requirement: managed repository resolution includes a private upstream mapping

The existing I4 request and authentication rules remain in force. For a managed repository,
`POST /api/internal/repo-token` MUST return `repo` exactly equal to the requested normalized
`<workspace_slug>/<repo_slug>` and MAY return `upstream_repo` as
`<storage_org>/<storage_repo_name>`. `upstream_repo` MUST be returned only to the authenticated
SaaS gateway, MUST be validated against the workspace row, and MUST be used for upstream fetch and
push operations. It MUST NOT be exposed by Git Smart HTTP, browser APIs, web pages, commit URLs, or
MCP output. For customer-owned repositories, the field MUST be omitted.

#### Scenario: managed response preserves the public repository

- **GIVEN** a signed request for `acme/workspace`
- **WHEN** the control plane resolves a ready managed row
- **THEN** its response contains `repo: acme/workspace`
- **AND** the trusted gateway receives the private `upstream_repo` mapping

#### Scenario: invalid upstream mapping fails closed

- **GIVEN** I4 returns an upstream organization or opaque name that does not match the row
- **WHEN** `tenant-saas` validates the response
- **THEN** it rejects the response as unavailable
- **AND** it does not fetch or push any upstream repository

### Requirement: managed public-name routes resolve to the workspace repository

The gateway MUST normalize and authorize the public two-segment `<workspace_slug>/<repo_slug>`
name using the existing membership and isolation rules. It MUST route managed upstream operations
through `upstream_repo`, while keeping token caches keyed by the workspace and public repository.
The existing 45-minute token cache, five-minute expiry safety margin, membership-before-token rule,
401/403 refresh behavior, and identical 404 isolation responses remain unchanged.

#### Scenario: public route does not reveal storage identity

- **GIVEN** a ready managed repository with an opaque storage name
- **WHEN** a member fetches the public repository
- **THEN** the gateway fetches the mapped upstream repository
- **AND** Git responses contain only the public repository contract
