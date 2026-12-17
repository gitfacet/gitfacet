# Spec Delta

## ADDED Requirements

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
