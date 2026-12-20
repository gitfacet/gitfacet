# Spec Delta

## MODIFIED Requirements

### Requirement: Rules of a new head that cannot be loaded

The gateway SHALL fetch a new default head and load required policy within `GITACL_RULES_FAIL_SECS=30` in total. Invalid head rules, invalid
periods, unprovable main boundaries or timeout MUST fail closed with generic HTTP 503 or
failed sideband status after keepalive, `/ready` at 503 and `ALERT rules unavailable`
without paths. Transient failures remain request-level 503/502 outcomes. A merge alone
MUST NOT fail. Never fall back to the old head.

#### Scenario: invalid permission file written directly on GitHub
- **GIVEN** a new main head with broken policy
- **WHEN** a caller fetches
- **THEN** the gateway and readiness return 503 and the alert omits the file name

#### Scenario: slow rules load
- **GIVEN** a main revocation whose policy load takes 35 seconds
- **WHEN** the caller fetches under the default rules deadline
- **THEN** the request fails after 30 seconds and the old view is never served

#### Scenario: fix written on GitHub
- **GIVEN** the previous head failed deterministic policy loading
- **WHEN** a valid merge fixes it and the timeline is proven
- **THEN** reads, pushes and readiness recover without a restart
