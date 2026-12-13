# Spec Delta

## MODIFIED Requirements

### Requirement: Directory of identities (.org/identities.yaml)
The directory is required and SHALL be `.org/identities.yaml`, of the form `version: 3` then `identities:`, a map name → entry. An entry has the keys `type` (`user` by default, or `service`), `admin` (boolean, default `false`), `iss`, `sub`, `email` and `owner`; any other key MUST be refused. A `user` entry has at least `sub` or `email`, no `owner`, and a name that does not start with `agent-`. A `service` entry MUST be named `agent-<identifier>`, have `sub`, MAY have an `owner` that is a `user` entry, and MUST NOT have `email` nor `admin: true`. At least one `user` entry MUST have `admin: true`. Two entries MUST NOT share the same (`iss`, `sub`) pair or email. Every name cited by a group or a `grants` key MUST be declared. A legacy `.org/users.yaml` (`version: 2`, `users:`, people only) SHALL still be read when it is the only directory; both files at once MUST be refused; deleting `.org/users.yaml` while adding `.org/identities.yaml` in the same push is accepted. A directory error MUST be a push refusal (code `format`).

#### Scenario: renaming the directory
- **WHEN** etienne, super-admin, pushes a commit deleting `.org/users.yaml` and adding an equivalent `.org/identities.yaml`
- **THEN** the push is accepted

#### Scenario: service account owned by another service account
- **WHEN** etienne pushes an `.org/identities.yaml` with `agent-ci: {type: service, sub: mch_1, owner: agent-bot}`
- **THEN** the push is refused with the code `format` and a message citing `owner "agent-bot" of "agent-ci" is not a user of the directory`

#### Scenario: service account as super-admin
- **WHEN** etienne pushes a service entry with `admin: true`
- **THEN** the push is refused with the code `format` and the message `service account "agent-ci" cannot be admin`

## ADDED Requirements

### Requirement: Service accounts never administer
A `.permissions` file MUST NOT grant `admin` to a service account; a service account MUST NOT be a group member.

#### Scenario: admin granted to an agent
- **WHEN** alice, admin of `dev/`, pushes `dev/.permissions` with `agent-ci: admin`
- **THEN** the push is refused on `dev/.permissions` with the code `format` and a message citing `cannot have admin`
