## MODIFIED Requirements

### Requirement: No durable state
The instance MUST NOT use a database, a persistent volume or an external cache. It SHALL only write into the temporary folder, whose loss at restart has no functional consequence, and several instances SHALL be able to serve at the same time. The reference repository and josh-proxy's cache live there and are rebuilt from the upstream at each start. A push SHALL be confirmed only once the upstream accepted it.

#### Scenario: operations spread over two instances
- **GIVEN** two new instances behind the same address
- **WHEN** bob clones on the first one then runs `git fetch` on the second one
- **THEN** the fetch receives no commit and `origin/main` keeps the same identifier

#### Scenario: first clone after starting from scratch (11)
- **GIVEN** an instance that has just started with an empty temporary folder
- **WHEN** alice clones
- **THEN** the clone succeeds without any other action

#### Scenario: restart right after an accepted push
- **GIVEN** bob's push was accepted
- **WHEN** the instance restarts and loses its temporary folder
- **THEN** bob's commit is on `main` of the upstream repository and in the next clone

### Requirement: Readiness check endpoint
`GET /ready` SHALL answer HTTP 200, from memory or through one shared head check ("Readiness conditions"), only if every condition of "Readiness conditions" holds; otherwise HTTP 503. The host's probes do not send credentials: `/ready` and `/healthz` are therefore public and MUST only return the response code, without a version, issuer or upstream repository state. The details go into the log, without secrets.

#### Scenario: upstream token revoked
- **GIVEN** the upstream token has been revoked on GitHub
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body, and the log says `dépôt amont : refusé (401)` ("upstream repository: refused (401)")

#### Scenario: instance ready
- **WHEN** all the checks succeed
- **THEN** `/ready` answers HTTP 200 without details, and the log says `josh-proxy r26.08.28`, with `oidc` the issuer, and `dépôt amont : ok` ("upstream repository: ok")
- **AND** with `dev`, the startup log also contains a JSON line that carries `fournisseur` set to `dev` and the full warning of the `dev` provider (`identite` capability)

#### Scenario: ready under push load
- **GIVEN** the instance processes as many pushes as allowed and other pushes are being refused
- **WHEN** the platform calls `/ready` every 0.5 s
- **THEN** each answer comes in less than 1 s

### Requirement: Confined upstream token
The upstream token MUST only be used between the gateway and the upstream repository: never returned to a client, never written in the log, an error message or a `/ready` response, and never given to josh-proxy, whose upstream is the gateway's internal service (`reference-repository` capability). The credentials sent by a client MUST NOT be forwarded to the upstream repository.

#### Scenario: upstream repository error
- **GIVEN** the upstream repository refuses a push by bob
- **WHEN** the gateway relays the refusal
- **THEN** neither the response to bob nor the log contain the upstream token, and the upstream repository only saw the upstream token

#### Scenario: josh-proxy without the token
- **WHEN** one reads the environment and the incoming request headers of josh-proxy in a running instance
- **THEN** the upstream token appears in neither

### Requirement: Repacking never concurrent with a push
The maintenance of the reference repository (repack, pruning of unreachable objects) and the write of a push MUST exclude each other on an instance, through the per-repository write lock: a maintenance waits for the end of the write in progress, and a write waits for the end of the maintenance. Pushes are no longer forwarded to josh-proxy; the repack of josh-proxy's internal repository only runs alongside reads (scenario 19).

#### Scenario: push arrived during a repack
- **GIVEN** the gateway has started a maintenance of the reference repository
- **WHEN** bob's authorized push is ready to be written
- **THEN** the write waits for the end of the maintenance, then the push succeeds

#### Scenario: simultaneous pushes around a repack
- **GIVEN** a maintenance of the reference repository is due
- **WHEN** ten people push authorized changes on mutually invisible folders at the same time
- **THEN** no push fails because of the maintenance: each one is accepted

## ADDED Requirements

### Requirement: Readiness conditions
The conditions of `/ready` SHALL be: josh-proxy answers locally with the three hardened settings; with `oidc`, the issuer's discovery and keys are loaded; the reference repository is filled and the served head has its rules loaded; the upstream repository answers with the upstream token and contains `main`, as found by the last head check of an action if it is less than 10 s old, otherwise by one head check shared with actions, bounded by 2 s.

#### Scenario: main missing upstream
- **GIVEN** the upstream repository answers with the upstream token but no longer contains `main`
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body, from the last head check if it is less than 10 s old, otherwise from a new shared check

#### Scenario: josh-proxy not hardened
- **GIVEN** josh-proxy answers locally without one of its three hardened settings
- **WHEN** the platform calls `/ready`
- **THEN** the response is HTTP 503 with an empty body
