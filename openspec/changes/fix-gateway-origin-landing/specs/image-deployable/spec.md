# Spec Delta

## MODIFIED Requirements

### Requirement: Served addresses
With any provider, the gateway SHALL serve `GET /` and `HEAD /` with a public, repository-neutral
landing response, `GET /healthz`, `GET /ready` and, for the repository,
`GET /<repository>.git/info/refs?service=git-upload-pack` or `?service=git-receive-pack`,
`POST /<repository>.git/git-upload-pack` and `POST /<repository>.git/git-receive-pack`. With
`oidc` only, it SHALL also serve `GET /.well-known/oauth-protected-resource` (discovery for the
CLI, `identite` capability). No web sign-in page is served: sign-in goes through the `gfct` CLI.
Any other address MUST receive HTTP 404 (under `/<repository>.git`, after authentication).

#### Scenario: unknown address
- **WHEN** one calls `GET /admin` without credentials
- **THEN** the response is HTTP 404

#### Scenario: gateway origin landing response
- **WHEN** one calls `GET /` without credentials
- **THEN** the response is HTTP 200 with a repository-neutral GitFacet gateway message
- **AND** no tenant, repository, identity or upstream detail is included

#### Scenario: gateway origin HEAD probe
- **WHEN** one calls `HEAD /` without credentials
- **THEN** the response is HTTP 200 with the same headers as the landing response and no response body
- **AND** no tenant, repository, identity or upstream detail is accessed

#### Scenario: no discovery with dev
- **GIVEN** the `dev` provider is active
- **WHEN** one calls `GET /.well-known/oauth-protected-resource`
- **THEN** the response is HTTP 404
- **AND** `GET /ready` behaves as with `oidc`
