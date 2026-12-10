## Purpose

Define the minimum that the git-acl CLI must do, the command-line tool installed on a person's workstation or in an agent's sandbox. The CLI is the third building block of the product and the first deliverable, built with the `dev` identity provider (architecture discussion of 12/9/2026). **Proposed capability, to be confirmed**: only the principle of the CLI, its role (connect to a gateway designated by its address, then provide the token to `git`) and the build order are agreed; the rest is proposed. It is limited to what is agreed or necessary for security.

What is proposed: the command names (`gitacl login`, `gitacl logout`, `gitacl whoami`, `gitacl credential`), to be confirmed; the product name GitFacet, chosen on 12/9/2026 (`docs/naming.md`), could change them. What remains open (question T12 of `design.md`): with the `oidc` provider, how the CLI obtains and renews the token, and how it establishes the displayed identity; for all providers, where it keeps the token (protected file or system keychain), how it knows that a gateway uses `dev` (command option or gateway response, for which no address is planned), and whether an `http` address is accepted for a local `dev` instance.

Terms: the **gateway** is the git-acl server; its **address** is its base web address, for example `https://git.acme.test`. The **token** is what `git` presents as a password to the gateway (`identite` capability). A **credential helper** is a program that `git` calls to obtain a user name and a password instead of asking for them; `git` calls it with `get` to obtain a credential, `store` after a success, and `erase` to request the erasure of a refused credential; on each call, `git` gives it the targeted protocol (`https`), host and port. HTTP codes cited: 401 unauthenticated, 503 service unavailable.

## ADDED Requirements

### Requirement: Sign-in to a gateway
The CLI SHALL allow signing in to a gateway designated by its address (proposed command: `gitacl login <address>`). Signing in MUST record the token to present to this gateway, tied to this address only, and replace the token already recorded for it if there is one. It MUST NOT modify the token recorded for another gateway.

#### Scenario: two gateways
- **GIVEN** alice is signed in to `https://git.acme.test`
- **WHEN** she also signs in to `https://git.autre.test`
- **THEN** the CLI keeps a token for each of the two addresses
- **AND** the token of `https://git.acme.test` is unchanged

### Requirement: Sign-in in dev mode
When the gateway uses the `dev` provider (`identite` capability), signing in SHALL ask for the chosen identifier and record it as is as the token, without modifying it. It MUST NOT contact any identity provider, neither Google nor any other.

#### Scenario: bob's sign-in in dev
- **GIVEN** a gateway in `dev` at the address `https://dev.acme.test`
- **WHEN** bob signs in and types `bob`
- **THEN** the CLI records `bob` as the token for this address, without any request to an identity provider
- **AND** `git clone https://dev.acme.test/company-brain.git` succeeds without asking anything, with the identity `bob`

### Requirement: Token provided to git for the recorded gateway only
The CLI SHALL provide the token to `git` as a credential helper, declared for the gateway's address only, never as a global helper. Called with `get`, it MUST return the token as the password only if the requested protocol, host and port are exactly those of a recorded gateway; otherwise it MUST return nothing. It MUST NOT write the token into the `git` configuration.

#### Scenario: other host
- **GIVEN** alice is signed in to `https://git.acme.test`
- **WHEN** `git` calls the CLI with `get` for the host `github.com`, or for `git.acme.test.evil.example`
- **THEN** the CLI returns no password and alice's token is sent to none of these hosts

#### Scenario: git configuration
- **WHEN** alice signs in to `https://git.acme.test`
- **THEN** the `git` configuration declares the CLI as helper for `https://git.acme.test` only, and does not contain the token

### Requirement: Sign-out and erasure of the token
Signing out (proposed command: `gitacl logout <address>`) SHALL erase the token recorded for this gateway. Called by `git` with `erase` for this gateway, which `git` does after an HTTP 401 refusal, the CLI MUST erase this token. It MUST NOT erase a token on any other response, in particular HTTP 503 (gateway or identity provider unavailable).

#### Scenario: refused token
- **GIVEN** alice is signed in to a gateway in `dev` with the token `alice`
- **WHEN** the gateway answers HTTP 401 to `git fetch`
- **THEN** `git` calls the CLI with `erase` and the recorded token is erased

#### Scenario: gateway unavailable
- **GIVEN** alice is signed in to `https://git.acme.test`
- **WHEN** the gateway answers HTTP 503 to `git fetch`
- **THEN** the recorded token is unchanged, and the next `git fetch` presents it again

#### Scenario: sign-out
- **WHEN** alice runs the sign-out of `https://git.acme.test`
- **THEN** no token is recorded any more for this address, and the token recorded for another gateway is unchanged

### Requirement: Who am I
The "who am I" command (proposed: `gitacl whoami <address>`) SHALL display the address of the gateway and the identity recorded for it, or say that none is recorded. With `dev`, the displayed identity is the recorded token. With `oidc`, it MUST NOT display the token itself; how to establish the displayed identity is question T12.

#### Scenario: whoami in dev
- **GIVEN** bob is signed in in `dev` to `https://dev.acme.test` with `bob`
- **WHEN** he runs "who am I" for this address
- **THEN** the CLI displays `https://dev.acme.test` and `bob`

#### Scenario: no sign-in
- **WHEN** zoé runs "who am I" for an address where she is not signed in
- **THEN** the CLI displays that no identity is recorded for this address
