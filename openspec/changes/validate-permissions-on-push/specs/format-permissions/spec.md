# format-permissions changes

### Requirement: Closed folders retain a human administrator
A permission file with `inherit: false` SHALL have at least one effective declared human with the `admin` role. Empty groups and service identities do not satisfy this requirement.

#### Scenario: empty admin group
- **GIVEN** a closed folder grants `admin` only to an empty group
- **WHEN** the policy is validated
- **THEN** validation reports a format issue on that folder's `.permissions`

#### Scenario: service-only administrator
- **GIVEN** a closed folder grants `admin` only to a service identity
- **WHEN** the policy is validated
- **THEN** validation reports a format issue without treating the service as a human administrator

### Requirement: Policy files are bounded and readable at head
Recognized policy files SHALL be valid UTF-8 and no larger than 65,536 bytes. An invalid head SHALL produce `RulesError::Invalid`. An invalid historical state SHALL be treated as absent under rule D12.

#### Scenario: oversized or unreadable head policy
- **GIVEN** a head contains an oversized or non-UTF-8 permission file
- **WHEN** rules are loaded
- **THEN** loading returns `RulesError::Invalid` with the path and reason

#### Scenario: invalid historical policy
- **GIVEN** an earlier commit contains an oversized or non-UTF-8 policy file and the current head is valid
- **WHEN** history is viewed
- **THEN** the invalid historical state is cached as absent and the view does not fail with a service-unavailable error
