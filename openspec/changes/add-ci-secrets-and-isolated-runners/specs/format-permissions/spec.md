# Spec Delta

## MODIFIED Requirements

### Requirement: Fields of a .permissions file

A `.permissions` SHALL accept only `version` (integer `2`, mandatory), `inherit` (boolean), `grants` (optional map) and `secrets` (optional). Below root, `inherit` MUST be set (`format`: `inherit is required: write inherit: true or inherit: false`; read default `true`); `inherit: false` MUST grant `admin` (`format`: `inherit: false needs at least one admin in this file: repository admins don't see inside`). Empty `grants` inherit only; restrict a file in an `inherit: false` subfolder (ADR-001).

#### Scenario: valid minimal file

- **GIVEN** the file `dev/.permissions` containing `version: 2`, `inherit: true` and `grants: {"@dev": write, "alice": admin}`
- **WHEN** alice pushes it
- **THEN** the format validation succeeds

#### Scenario: inherit left out below the root

- **WHEN** alice pushes a `dev/.permissions` containing `version: 2` and `grants: {"@dev": write, "alice": admin}`
- **THEN** the push is refused with the `format` code and the message `inherit is required: write inherit: true or inherit: false`

#### Scenario: inherit left out at the root

- **WHEN** etienne, repository admin, pushes a `/.permissions` containing `version: 2` and `grants: {"@all": read, "etienne": admin}`
- **THEN** the format validation succeeds

#### Scenario: version absent or different from 2

- **WHEN** carole pushes a `rh/.permissions` without a `version` key, then another one with `version: 1`
- **THEN** both pushes are refused with the `format` code and the message `version doit valoir 2` ("version must be 2")

#### Scenario: closed folder without an admin of its own

- **WHEN** etienne pushes an `archives/.permissions` containing `version: 2`, `inherit: false` and `grants: {}`, then one with `grants: {"@managers": read}`
- **THEN** both pushes are refused with the `format` code and the message `inherit: false needs at least one admin in this file: repository admins don't see inside`

#### Scenario: closed folder kept by one person

- **WHEN** etienne pushes an `archives/.permissions` containing `version: 2`, `inherit: false` and `grants: {"etienne": admin}`
- **THEN** the format validation succeeds, and only etienne then has access to `archives/`

#### Scenario: valid file with optional secrets declaration

- **WHEN** alice pushes `app/prod/.permissions` containing `version: 2`, `inherit: false`, `grants: {"alice": admin, "agent-deploy": read}` and `secrets: {ci: [STRIPE_LIVE_KEY]}`
- **THEN** the `secrets` key is accepted by the `.permissions` field contract

## ADDED Requirements

### Requirement: Write-only CI secret declarations

A version 2 `.permissions` file MAY contain an optional `secrets` mapping. V1 SHALL accept only `secrets.ci` and SHALL reject `secrets.local` with code `format`. `secrets.ci` SHALL be a unique YAML list of names matching `^[A-Z][A-Z0-9_]{0,63}$`, with at most 100 entries. `GITHUB_` and `GITFACET_` prefixes are reserved. Files without `secrets` remain valid.

#### Scenario: a valid CI declaration

- **GIVEN** `deploy/.permissions` is version 2 and has `secrets: {ci: [STRIPE_LIVE_KEY, RAILWAY_DEPLOY_TOKEN]}`
- **WHEN** an authorized administrator pushes the file
- **THEN** the permission file is accepted and no secret value is read from the commit

#### Scenario: missing optional declaration remains compatible

- **GIVEN** a version 2 `.permissions` file has no `secrets` key
- **WHEN** it is parsed
- **THEN** it remains valid with no CI secret names

#### Scenario: malformed name, duplicate or quota overflow

- **WHEN** a declaration contains `stripe_live_key`, a duplicate name, or 101 names
- **THEN** the push is refused with code `format`

#### Scenario: reserved provider name

- **WHEN** a declaration contains `GITHUB_TOKEN` or `GITFACET_INTERNAL`
- **THEN** the push is refused with code `format` and identifies the reserved prefix

#### Scenario: local slot is reserved

- **WHEN** a version 2 `.permissions` file contains `secrets.local`
- **THEN** the push is refused with code `format` and says that V1 supports only write-only `secrets.ci`

### Requirement: Secret declaration isolation guardrails

A non-empty `secrets.ci` MUST be in a non-root folder with explicit `inherit: false`, no `@all` grant and an effective declared human `admin`. The existing closed-folder rule applies. A root, inherited, public or service-only declaration MUST be refused with code `format`. A names-only edit MUST NOT change visibility periods or facet history. A side-branch declaration has no authority until merged to `main`.

#### Scenario: CI secrets require an isolated folder

- **WHEN** `deploy/.permissions` declares a non-empty `secrets.ci` list with `inherit: false`, a
  named human `admin`, and no `@all`
- **THEN** the declaration is accepted

#### Scenario: root declaration refused

- **WHEN** the root `.permissions` declares a non-empty `secrets.ci`
- **THEN** the push is refused with code `format`

#### Scenario: inherited or public declaration refused

- **WHEN** a non-root file declares `secrets.ci` with `inherit: true` or grants `@all`
- **THEN** the push is refused with code `format`

#### Scenario: service-only folder refused

- **WHEN** a closed folder's only `admin` grant resolves to a `type: service` identity
- **THEN** the push is refused with the existing closed-folder administrator error

#### Scenario: declaration-only edit keeps facet history stable

- **GIVEN** a folder's effective `grants` and `inherit` do not change
- **WHEN** its `secrets.ci` list changes on `main`
- **THEN** no new visibility period is created and no facet history rewrite is scheduled

#### Scenario: non-default declaration has no authority

- **WHEN** a feature branch adds or edits `secrets.ci`
- **THEN** branch reads and CI dispatch continue to use `main`, and the side declaration grants no
  access and provisions no runner
