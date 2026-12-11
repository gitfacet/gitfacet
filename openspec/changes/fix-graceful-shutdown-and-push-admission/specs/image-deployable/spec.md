## ADDED Requirements

### Requirement: Readiness answered from memory
The checks of `GET /ready` that need the network SHALL run in a single background refresh, started when the last one is older than 5 s, failed, or checked another tip than the one requests see. A probe MUST NOT wait for it more than 0.4 s when a successful tip read less than 60 s old is known, 5 s otherwise. `/ready` MUST answer 503 when the last refresh failed, when no successful tip read is less than 60 s old, or when the rules at the tip seen by requests are invalid.

#### Scenario: readiness while every push permit is taken (D1)
- **GIVEN** a ready instance whose only push permit is held by a push whose upstream write takes 30 s, and josh-proxy slowed down by reads
- **WHEN** the platform probes `/ready` every 0.5 s for 15 s
- **THEN** every probe answers HTTP 200 in less than 1 s

#### Scenario: invalid rules then fix
- **GIVEN** a commit with an invalid permission file at the head of `main`
- **WHEN** a request has seen it and `/ready` is called, then a fixing commit is pushed upstream and `/ready` is called once
- **THEN** the first call answers HTTP 503 and the second HTTP 200

#### Scenario: control plane stopped (multi-tenant, M12)
- **GIVEN** the SaaS image, without a fixed repository, answering `/ready` HTTP 200
- **WHEN** the control plane stops and `/ready` is called once
- **THEN** the call waits for a refresh (a success is never reused without a fixed repository) and answers HTTP 503

### Requirement: Graceful shutdown
On SIGTERM or SIGINT, the instance MUST refuse new connections at once and SHALL let the requests in flight finish for at most `GITACL_DRAIN_SECS` seconds (default 30, from 1 to 3600; any other value stops the startup), then exit with code 0. In the all-in-one image, josh-proxy MUST be stopped only after the gateway has exited.

#### Scenario: read in flight during a restart (G1)
- **GIVEN** a read in progress that needs about 12 s
- **WHEN** the container receives SIGTERM 2 s after its start
- **THEN** the read succeeds, a new request 0.5 s after the signal is refused, and the container exits with code 0

#### Scenario: request that never ends
- **GIVEN** `GITACL_DRAIN_SECS=30` and a request in flight that does not end
- **WHEN** the instance receives SIGTERM
- **THEN** the gateway exits with code 0 about 30 s later, then josh-proxy is stopped

### Requirement: Host stop delay
The deployment MUST give the instance at least `GITACL_DRAIN_SECS` plus a few seconds between the stop signal and a forced kill. The provided Railway template SHALL set `drainingSeconds = 40` and the provided Compose file `stop_grace_period: 40s`.

#### Scenario: Railway template
- **WHEN** an instance is deployed from `dist/railway/railway.toml` with the default drain
- **THEN** Railway waits 40 s after SIGTERM before killing it, more than the 30 s drain
