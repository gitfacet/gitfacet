# Spec Delta

## ADDED Requirements

### Requirement: Machine tokens (oidc provider)
When `OIDC_MACHINE_TOKENS` is `on` (default), the `oidc` provider SHALL treat a token whose `sub` starts with `mch_` as a machine identity. Its signature, issuer, `exp`, `iat`, `nbf` and maximum lifetime MUST be checked as for a person; `aud`, email, domain and organization checks do not apply. A machine identity SHALL match only a `type: service` entry of the directory by (`iss`, `sub`), never by email; a person's token SHALL never match a service entry.

#### Scenario: agent clones with a Clerk M2M JWT
- **GIVEN** `.org/identities.yaml` declares `agent-ci` with `type: service` and `sub: mch_1`, and `dev/.permissions` grants `agent-ci: read`
- **WHEN** a client runs `git clone` with a valid one-hour JWT from Clerk with `sub: mch_1`
- **THEN** the clone contains what `agent-ci` may read

#### Scenario: machine not in the directory
- **WHEN** a valid machine token with `sub: mch_9` arrives and no service entry has that `sub`
- **THEN** the gateway answers HTTP 403

### Requirement: SaaS machine ownership
The SaaS control plane SHALL persist each machine id in `workspace_service_accounts` with its workspace and repository. A machine SHALL be eligible for repository-token resolution only when that row belongs to the requested active repository and workspace. Minting and deletion from the web app SHALL use the same binding and SHALL return the opaque not-found result for an unowned machine.

#### Scenario: machine cannot cross tenants
- **GIVEN** `mch_1` is registered for repository A in workspace A
- **WHEN** workspace B declares `mch_1` in its identities directory
- **THEN** minting, deletion, and repository-token resolution in workspace B refuse it without calling Clerk for that machine
