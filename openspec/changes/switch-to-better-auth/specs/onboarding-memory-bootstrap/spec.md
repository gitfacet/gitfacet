## MODIFIED Requirements

### Requirement: authorization and no secret leakage

Bootstrap routes MUST require an enabled workspace repository (`repo.enabled`, returning `404 not_found` when disabled). Mutating routes MUST enforce exact origin, current session, re-verification that the caller is an owner or admin of the workspace's organization, repository ownership, explicit confirmation, and repository-directory isolation. Installation tokens MUST be least privilege and MUST NOT be logged or returned.

#### Scenario: protected branch

- **GIVEN** GitHub refuses the direct branch update because the branch is protected
- **WHEN** the administrator confirms setup
- **THEN** no branch is overwritten and the UI highlights the copy-pasteable agent prompt with pull-request guidance
