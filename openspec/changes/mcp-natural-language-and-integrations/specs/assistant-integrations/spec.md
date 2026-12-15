# Spec Delta

## Purpose

Lets every workspace member discover the workspace's read-only MCP connector and connect it to their own AI assistant (Claude, ChatGPT or another MCP client) without help from an admin or a developer.

## ADDED Requirements

### Requirement: Integrations page for every member
The web app SHALL serve an integrations page at `/<workspace>/integrations` to every member of the workspace, whatever their workspace role. A signed-out visitor SHALL be sent to sign-in. A person who is not a member SHALL get the same answer as for an unknown workspace.

#### Scenario: a member opens the page
- **GIVEN** alice is a member (not an admin) of the Acme workspace
- **WHEN** she opens `/acme/integrations`
- **THEN** the integrations page is shown

#### Scenario: someone outside the workspace
- **GIVEN** dave is signed in but not a member of Acme
- **WHEN** he opens `/acme/integrations`
- **THEN** he gets the same "not found" page as for `/does-not-exist/integrations`

### Requirement: Connector address shown ready to copy
The page SHALL show the workspace's exact connector URL (`<web origin>/<workspace>/mcp`, with the deployment's public origin and the workspace's current slug) and SHALL offer a control that copies it.

#### Scenario: copying the address
- **GIVEN** the app is served at `https://gitfacet.com` and the workspace slug is `acme`
- **WHEN** alice uses the copy control
- **THEN** `https://gitfacet.com/acme/mcp` is put on her clipboard

### Requirement: Instructions per assistant
The page SHALL give step-by-step instructions for adding the connector in Claude, in ChatGPT, and in any other MCP client. The other-client instructions SHALL state the transport (Streamable HTTP), the authentication (OAuth with dynamic client registration) and the protected-resource metadata URL. Where a client has plan or admin requirements, the page SHALL name them.

#### Scenario: choosing ChatGPT
- **WHEN** alice selects the ChatGPT instructions
- **THEN** she sees the steps to add the connector in ChatGPT, including the setting that must be turned on first and which plans offer it

#### Scenario: another MCP client
- **WHEN** a developer selects the generic instructions
- **THEN** they see the connector URL, the transport, the OAuth discovery URL, and a sample configuration for a command-line client

### Requirement: What the assistant can see
The page SHALL explain, in plain language, that the assistant sees only what the person can read in GitFacet, only the latest version of each document, and cannot change anything. It SHALL say how to disconnect the assistant.

#### Scenario: reading the explanation
- **WHEN** alice reads the page
- **THEN** it states that her assistant sees the same documents she sees in GitFacet, read-only, at their latest version, and how to remove the connection from her assistant

### Requirement: Page when the connector is off
When the connector is disabled on the deployment, the page SHALL say the integration is not available yet and SHALL NOT show a connector URL.

#### Scenario: connector disabled
- **GIVEN** the deployment runs with the connector disabled
- **WHEN** alice opens `/acme/integrations`
- **THEN** the page says assistant integrations are not available yet, and no URL or copy control is shown

### Requirement: Page can be found
The integrations page SHALL be linked from the workspace menu, from the reader, and from the public documentation's connector section.

#### Scenario: from the reader
- **GIVEN** alice is reading a page of `acme/handbook`
- **WHEN** she looks for a way to use GitFacet with her assistant
- **THEN** the reader shows a link to `/acme/integrations`

### Requirement: Integrations is a reserved workspace path
`integrations` SHALL be reserved as a path segment directly under a workspace, so no repository route can ever use it.

#### Scenario: reserved name
- **WHEN** the list of names reserved under a workspace is checked
- **THEN** it contains `settings` and `integrations`
