## Purpose

Define the `web/` control plane of the GitFacet SaaS: linking GitHub repositories to Clerk organizations through the `GitFacet` GitHub App, and issuing to the gateway a token limited to one repository. Terms: a **Clerk organization** is a company's workspace; an **installation** is the GitHub App installed on a GitHub account; an **installation token** is a short-lived GitHub token issued on behalf of the application.

## ADDED Requirements

### Requirement: Internal token interface
`POST /api/internal/repo-token` SHALL only accept `Authorization: Bearer <INTERNAL_API_SECRET>` (or `<INTERNAL_API_SECRET_PREVIOUS>`), compared by SHA-256 digests in constant time. A secret shorter than 32 characters MUST disable the route (401). The body MUST be JSON (`Content-Type: application/json`) of 4 KiB at most. The 200 answer MUST contain exactly `workspace_id`, `workspace_slug`, `repo`, `branch`, `token`, `expires_at`. All answers MUST carry `Cache-Control: no-store`.

#### Scenario: access granted
- **GIVEN** `user_alice` is a member of the Clerk organization that linked `acme/docs`, an enabled repository of an active installation
- **WHEN** the gateway requests `{"user_id":"user_alice","repo":"acme/docs"}`
- **THEN** the answer is 200 with the six fields and a token limited to `acme/docs`

#### Scenario: indistinguishable refusals
- **WHEN** the repository is unknown, disabled, belongs to a suspended installation, or the user is not a member
- **THEN** the answer is `403 {"error":"forbidden"}` in all four cases
- **AND** Clerk and Postgres are called the same number of times in all four cases

#### Scenario: dependency down
- **WHEN** Clerk, Postgres or GitHub does not answer
- **THEN** the answer is `503 {"error":"unavailable"}`

### Requirement: Installation tokens limited to one repository
The token handed to the gateway SHALL be requested with exactly `{"repositories":["<name>"],"permissions":{"contents":"write","metadata":"read"}}`. It MUST stay in memory only, 50 minutes at most and never within 10 minutes of its expiry; `refresh: true` MUST force a new token.

#### Scenario: simultaneous requests
- **WHEN** two requests for the same repository arrive at the same time
- **THEN** GitHub only receives one token request

### Requirement: Linking an installation
The installation callback SHALL check the signed `state` (signature, expiry, cookie, user), re-check the `org:admin` role in Clerk, prove that the installation is among the user's installations on GitHub and that they administer the GitHub account, before any write. An installation already linked to another organization MUST be refused. A webhook MUST NOT link an installation.

#### Scenario: someone else's installation identifier
- **WHEN** the received `installation_id` is not in the user's list
- **THEN** they are redirected to `/?github_error=not_admin` and nothing is written

### Requirement: Signed webhook
`POST /api/github/webhook` SHALL verify `X-Hub-Signature-256` (HMAC-SHA256 of the raw body, constant time) before any reading of the content, and MUST process an `X-GitHub-Delivery` delivery only once.

#### Scenario: modified body
- **WHEN** one byte of the body is modified after signing
- **THEN** the answer is 401 and nothing is processed

### Requirement: Interface per organization
The dashboard SHALL only show the installations and repositories of the active Clerk organization. Only `org:admin` MUST be able to modify, and every modification MUST come from the `APP_URL` origin. The page of an exposed repository SHALL display `gfct auth login --url <gateway>/<owner>/<repo>.git` and `git clone <gateway>/<owner>/<repo>.git`.

#### Scenario: administrator of another organization
- **WHEN** the administrator of organization B tries to modify a repository of organization A
- **THEN** the answer is 404 and nothing is modified

### Requirement: Health and image
`GET /api/health` SHALL answer `200 {"ok":true}` if Postgres answers `SELECT 1`, 503 otherwise. The production image MUST run under a non-root user and apply the migrations at startup unless `GITFACET_MIGRATE_ON_START=0`.

#### Scenario: Postgres stopped
- **WHEN** Postgres no longer answers
- **THEN** `/api/health` answers 503
