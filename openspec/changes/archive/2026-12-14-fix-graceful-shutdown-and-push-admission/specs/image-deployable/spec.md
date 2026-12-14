## MODIFIED Requirements

### Requirement: Readiness check endpoint
`GET /ready` SHALL answer HTTP 200 only if: josh-proxy answers locally with the three hardened settings, with `oidc`, the issuer's discovery and keys are loaded, and the upstream repository answers with the upstream token and contains `main`. Otherwise HTTP 503. The details go into the log, without secrets. With a fixed repository, these checks MAY date from the last successful one, for at most 60 s; without one (multi-tenant), each normal answer comes from a check made for it. The saturated public-probe fallback MAY reuse a tip-less successful control-plane check only while it is younger than `READY_TTL` (5 s).

#### Scenario: upstream token revoked
- **GIVEN** the upstream token has been revoked on GitHub
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body, and the log says `dépôt amont : refusé (401)` ("upstream repository: refused (401)")

#### Scenario: instance ready
- **WHEN** all the checks succeed
- **THEN** `/ready` answers HTTP 200 without details, and the log says `josh-proxy r26.08.28`, with `oidc` the issuer, and `dépôt amont : ok` ("upstream repository: ok")
- **AND** with `dev`, the startup log also contains a JSON line that carries `fournisseur` set to `dev` and the full warning of the `dev` provider (`identite` capability)

## ADDED Requirements

### Requirement: Public probe endpoints
The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. At most 16 `/ready` probes SHALL wait for a refresh at once. Beyond that, a probe MUST be answered from the last known state without waiting; when no fresh successful state exists, it gets HTTP 503 at once.

#### Scenario: probe without credentials
- **WHEN** the platform calls `/ready` or `/healthz` without credentials
- **THEN** the response carries the status code, and neither the version, nor the issuer, nor the state of the upstream repository

#### Scenario: probe flood
- **GIVEN** 16 `/ready` probes in progress
- **WHEN** another probe arrives
- **THEN** it gets the last known status at once, without waiting for a refresh
- **AND** if no fresh successful state exists, that status is HTTP 503 with an empty body. In multi-tenant mode, a tip-less success is fresh for this fallback only for `READY_TTL` (5 s).

### Requirement: Readiness answered from memory
With a fixed repository, the checks of `GET /ready` that need the network SHALL run in a single background refresh, started when the last one is older than 5 s, failed, or checked another tip than the one requests see. A probe MUST NOT wait for it more than 0.4 s when a successful tip read less than 60 s old is known, 5 s otherwise. `/ready` MUST answer 503 when the last refresh failed, when no successful tip read is less than 60 s old, or when the rules at the tip seen by requests are invalid.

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
- **THEN** the normal call waits for a refresh (a success is never reused without a fixed repository) and answers HTTP 503

### Requirement: Readiness refresh time limit
A background refresh of `/ready` MUST end within 30 s: past that delay it SHALL be cancelled and recorded as failed, and the next probe starts a new one.

#### Scenario: hung check
- **GIVEN** a refresh whose network call never answers
- **WHEN** 30 s have passed
- **THEN** `/ready` answers HTTP 503 and the next probe starts a new refresh

### Requirement: Graceful shutdown
On SIGTERM or SIGINT, the instance MUST refuse new connections at once and SHALL let the requests in flight finish for at most `GITACL_DRAIN_SECS` seconds (default 30, from 1 to 30; any other value stops the startup), then exit with code 0. In the all-in-one image, josh-proxy MUST be stopped only after the gateway has exited.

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
