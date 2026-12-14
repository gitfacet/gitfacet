## ADDED Requirements

### Requirement: Sign-in to the web app
The web app SHALL sign people in with email and password, with Google, or with a one-time code sent by email, through Better Auth running in the web app on its own database. Every page and route outside the public list SHALL require a session checked on the server.

#### Scenario: signed-out visitor
- **WHEN** a visitor without a session opens a workspace page
- **THEN** they are redirected to `/sign-in` and no workspace content is returned

#### Scenario: one-time code
- **WHEN** a person asks for a code for a verified email and enters it within its lifetime
- **THEN** they are signed in

### Requirement: Workspaces are organizations
Each workspace SHALL be bound to exactly one Better Auth organization (`org_…`). Membership and the roles `owner`, `admin` and `member` SHALL come from that organization; invitations SHALL be organization invitations sent by email.

#### Scenario: member of another workspace
- **WHEN** a signed-in person who is not a member of the workspace's organization opens it
- **THEN** they get the same answer as for a missing workspace

### Requirement: OIDC issuer for the gateway and gfct
The web app SHALL act as the OIDC issuer at `<app>/api/auth`: discovery document, JWKS with RS256 keys, authorization code with PKCE S256, rotating refresh tokens and device authorization. ID tokens SHALL carry `email` and `email_verified`, have the `gfct` client id as their only audience, and live at most 3600 seconds.

#### Scenario: gfct sign-in
- **WHEN** `gfct auth login` completes the authorization code flow against the issuer
- **THEN** it receives an RS256 ID token with `email`, `email_verified: true` and `aud` equal to the `gfct` client id, which the gateway accepts

#### Scenario: refresh reuse
- **WHEN** a refresh token that was already used is presented again
- **THEN** the issuer refuses it with `invalid_grant`, and the newest refresh token of the family keeps working

### Requirement: Service account tokens signed by the issuer
Tokens for service accounts SHALL be signed with the issuer's keys, with `sub` equal to the service account's `mch_…` id, and SHALL live at most 3600 seconds. No third party holds a key that can mint them.

#### Scenario: client credentials exchange
- **WHEN** a valid client ID and secret are exchanged
- **THEN** the token is verifiable with the issuer's JWKS and its `sub` is the service account's `mch_…` id

### Requirement: MCP clients
MCP clients SHALL register dynamically and obtain tokens from the issuer. The MCP route SHALL verify bearer tokens locally against the issuer's keys, for its own resource, before resolving the caller's rights.

#### Scenario: token for another resource
- **WHEN** a bearer token whose audience is another workspace's MCP resource is presented
- **THEN** the request is refused with 401
