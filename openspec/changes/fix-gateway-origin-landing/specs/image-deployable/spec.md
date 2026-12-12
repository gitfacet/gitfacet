# Spec Delta

## ADDED Requirements

### Requirement: Gateway origin landing
With any provider, the gateway SHALL serve `GET /` and `HEAD /` with a public,
repository-neutral `GitFacet Git gateway` response. The exact root route MUST NOT resolve a tenant,
authenticate an identity, call Josh, or access the upstream repository. A `HEAD /` response SHALL
have HTTP 200 and no response body on the wire.

#### Scenario: gateway origin landing response
- **WHEN** one calls `GET /` without credentials
- **THEN** the response is HTTP 200 with the repository-neutral GitFacet gateway message
- **AND** no tenant, repository, identity or upstream detail is included

#### Scenario: gateway origin HEAD probe
- **WHEN** one calls `HEAD /` without credentials
- **THEN** the response is HTTP 200 with the landing response headers and no response body
- **AND** no tenant, repository, identity or upstream detail is accessed

## MODIFIED Requirements

### Requirement: Served addresses
Git clone and push URLs SHALL continue to use an explicit `/<repository>.git` path. A bare-origin
Git request that asks for `/info/refs` is not a landing request and keeps the normal Git route
behavior.
