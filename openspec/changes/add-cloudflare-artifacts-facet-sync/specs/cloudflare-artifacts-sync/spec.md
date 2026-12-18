## Purpose

Publish only the GitFacet history visible to one bound service account into a
native, outbound-only Cloudflare Artifacts repository.

## ADDED Requirements

### Requirement: Explicit isolated projection

The gateway MUST resolve the bound machine at the current main head and export
only the reachable graph of its exact namespaced main ref. The transport SHALL
use a fresh bare repository without alternates or metadata refs.

#### Scenario: An alternate contains hidden commits

- **GIVEN** a facet repository borrowing the source object database and containing metadata refs
- **WHEN** a signed request exports the machine's facet
- **THEN** the isolated object database contains the visible history and no hidden-only commits or blobs
- **AND** only the filtered main ref is published

#### Scenario: An invalid request attempts to select a source

- **GIVEN** a missing, invalid, replayed or cross-path signature
- **WHEN** the caller requests inspection or push
- **THEN** the gateway rejects it before any projection or transport

### Requirement: Fast-forward publication

For an unchanged filter the worker SHALL skip identical tips and use only
fast-forward pushes for visible advances. The gateway MUST reject a stale snapshot.

#### Scenario: A visible commit advances the branch

- **GIVEN** the same filter hash and an ancestor tip on the active generation
- **WHEN** main advances visibly
- **THEN** the worker pushes only main without force and records the new tip on success

#### Scenario: Only a hidden path changes

- **GIVEN** identical filter and facet tip
- **WHEN** the source head advances
- **THEN** the worker updates its checkpoint without minting a write token

### Requirement: Revocation through generation rotation

The worker MUST revoke old active tokens, publish changed filters only to fresh
generations and atomically switch the active pointer with the successful snapshot.
It MUST retry incomplete retirement and SHALL never rely on orphan collection.

#### Scenario: Grants change while the visible tip stays equal

- **GIVEN** an active generation with a different filter hash
- **WHEN** the worker reconciles the machine
- **THEN** it revokes old access and pushes to a new generation
- **AND** after activation it revokes any remaining old tokens and requests asynchronous deletion

#### Scenario: The machine loses all access

- **GIVEN** a missing binding or empty authorized projection
- **WHEN** the worker reconciles the target
- **THEN** it revokes tokens and retires the repositories without another push

### Requirement: Guardrails and secret handling

V1 MUST refuse exports above 64 MiB, 50,000 objects or a 32 MiB blob before
transport. The account token MUST be encrypted at rest. The worker SHALL mint
only bounded write credentials and MUST suppress secrets in errors and logs.

#### Scenario: An oversized graph is encountered

- **GIVEN** any one configured threshold is exceeded
- **WHEN** export runs
- **THEN** no push occurs and the replacement generation is never activated

#### Scenario: Git rejects a push

- **GIVEN** a short-lived token issued for the target
- **WHEN** a remote returns an error containing that credential
- **THEN** the error is sanitized and the worker attempts token revocation

### Requirement: Caller authorization

Every list, configure, delete and manual sync operation MUST verify the caller's
own server-side repository root admin rights before target access. Configuration
MUST bind a registered service identity in the same workspace and repository.

#### Scenario: A member owns an agent but lacks root administration

- **GIVEN** an authenticated member without the root admin grant
- **WHEN** they list, configure, delete or manually run a target
- **THEN** each operation returns 403 or 404 without reading, modifying or scheduling any target

### Requirement: Lease and retry safety

Workers SHALL claim due work with an exclusive expiring lease, fence stale
updates and use bounded exponential backoff on failures.

#### Scenario: A worker crashes during rotation

- **GIVEN** a staged replacement and an expired lease
- **WHEN** another worker claims the target
- **THEN** the stale worker cannot publish its checkpoint
- **AND** the new worker retries only the matching staged generation or retires it

#### Scenario: The provider is unavailable

- **GIVEN** a failed publication
- **WHEN** the worker releases its lease
- **THEN** the prior successful checkpoint remains intact and automatic retry waits for the backoff deadline
