# Spec Delta

## ADDED Requirements

### Requirement: one use per customer GitHub connection

A customer GitHub connection in Workspace Settings MAY serve as the outbound backup destination of a managed repository, or as the source of truth of an external repository (`external-repository` capability). One repository MUST NOT have both uses.

#### Scenario: external repository offers no backup

- **GIVEN** an external repository connected to `acme-inc/brain`
- **WHEN** a workspace admin opens its Settings
- **THEN** no outbound backup option is offered, and Settings states that the external repository is the source of truth


## MODIFIED Requirements

### Requirement: simplified managed onboarding

Workspace creation MUST let the user choose the public organization handle and initial repository
name while starting private managed-repository provisioning automatically. Onboarding MUST have
exactly `Workspace`, `Team`, and `Done` steps. `Done` MUST show the stable clone URL and only the
commands to clone it (`gfct auth login --url` followed by `git clone`). A customer GitHub
connection MUST NOT be required for managed onboarding.

#### Scenario: managed workspace completes onboarding

- **GIVEN** a new workspace and successful provisioning
- **WHEN** the owner completes `Workspace` and `Team`
- **THEN** `Done` shows the public clone URL and the commands to clone it, and nothing else to copy
- **AND** it does not show the storage organization or opaque storage name

#### Scenario: provisioning is pending

- **GIVEN** provisioning has not completed
- **WHEN** the owner reaches `Done`
- **THEN** the UI shows a retryable pending state
- **AND** it does not disclose upstream details or treat the state as a cross-tenant 404

