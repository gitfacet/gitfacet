# Delta: pool-josh retirement

## Purpose

Retire the production `pool-josh` capability as part of the pre-launch clean break.

### Requirement: No runtime Josh pool

The production gateway MUST NOT launch, lease, monitor or maintain `josh-proxy` or `josh-pool`.
Josh binaries, pool environment variables, pinned URLs, process health checks and the 32-pack
ceiling MUST be removed from production code and images. Josh MAY remain only in the oracle test
process under `tests/`.

#### Scenario: pool capability retired
- **WHEN** a production image starts
- **THEN** no Josh process is launched, no pool slot is allocated and native FacetEngine storage
  serves Git requests
