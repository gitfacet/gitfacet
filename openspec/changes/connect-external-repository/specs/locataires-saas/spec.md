# Spec Delta

## ADDED Requirements

### Requirement: external repository resolution includes an external upstream

For an external repository, I4 MUST return `repo` equal to the requested `<workspace_slug>/<repo_slug>` and an `external_upstream` object (`provider` `github` or `gitlab`, `host`, `path`) with a credential for that one repository. The gateway MUST check the provider and host against the allowed pairs and use only that upstream. `external_upstream` and `upstream_repo` MUST NOT both be present.

#### Scenario: GitLab repository resolved

- **GIVEN** `acme/brain` is connected to the GitLab project `acme/company-brain`
- **WHEN** the gateway resolves `acme/brain`
- **THEN** I4 returns `repo: acme/brain` and `external_upstream` with `provider: gitlab`, `host: gitlab.com`, `path: acme/company-brain`
- **AND** the gateway fetches and pushes only `https://gitlab.com/acme/company-brain.git`

#### Scenario: unexpected host fails closed

- **WHEN** I4 returns `external_upstream` with `provider: gitlab` and `host: evil.example`
- **THEN** `tenant-saas` treats the response as unavailable (503) and makes no upstream request

#### Scenario: both mappings present

- **WHEN** I4 returns both `upstream_repo` and `external_upstream`
- **THEN** the gateway treats the response as unavailable (503) and logs an `ALERT` line without the credential

#### Scenario: unacknowledged repository

- **GIVEN** an external repository whose acknowledgment is missing
- **WHEN** the gateway resolves it
- **THEN** I4 answers 403 and the gateway serves it as an unknown repository
