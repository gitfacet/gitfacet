# Delta: load-robustness

## Purpose

Measure load, restart and propagation budgets on native repositories and V1 write fan-out.

### Requirement: Native fan-out benchmark

The load suite MUST measure K=1, 10, 100 and 500 impacted facets, bounded single-flight queues,
native repack, recovery and hidden-object attempts. All existing latency, memory, isolation,
shutdown, keepalive and propagation guarantees remain. V1 SHALL update all impacted facets and MUST
not retain a silent Josh or 32-pack fallback.

#### Scenario: 500 impacted facets
- **WHEN** a deterministic grant affects 500 facets
- **THEN** the run records p50/p95/p99, CPU, RSS, bytes, queue depth and launch SLO outcome
