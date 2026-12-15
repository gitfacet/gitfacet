# Add service accounts and `.org/identities.yaml`

## Why

Agents need their own identity and rights to clone and push. Today the directory only knows people (`.org/users.yaml`), `agent-` names are reserved, and the gateway only accepts people's OIDC tokens. Adding a person also means editing YAML by hand. See [ADR-015](../../../docs/adr/ADR-015-identities-and-service-accounts.md).

## What Changes

- **BREAKING (with read compatibility)**: the directory moves to `.org/identities.yaml`, `version: 3`, `identities:` map, entries `type: user|service`. `.org/users.yaml` (version 2) is still read when alone; both at once are refused.
- Service accounts: `agent-<id>`, required `sub` (Clerk machine), optional `owner` (a person), no email, never admin, not in `@all`, no group membership, never granted `admin`.
- The `oidc` identity provider accepts Clerk M2M JWTs (`sub` = `mch_…`) as machine identities, matched only against service accounts.
- The web team settings list a repository's identities; super-admins add people and service accounts and remove identities, each change being one commit pushed with a compare-and-swap; owners (if any) and super-admins mint 15-minute or 1-hour tokens.
- SaaS binds each Clerk machine to `(workspace_id, repo_id)` in `workspace_service_accounts`. Machine minting, deletion, and repository-token resolution require that binding, so a machine id cannot cross tenants.

## Capabilities

### Modified Capabilities
- `format-permissions`: directory file, format and rules; `.org/agents.yaml` stays refused.
- `identite`: machine tokens in the `oidc` provider; directory lookup by kind.
- `resolution-droits`: `@all` excludes service accounts; service accounts capped at `write`.

## Impact

`server/crates/acl` (parser, push policy, resolution, directory lookup), `server/modules/identity-oidc`, `server/crates/core` (`AuthenticatedIdentity.machine`), `web/lib` (model, rights, identities, saving, service accounts), team settings page and two routes under `/api/org/repos/[id]/identities`. New gateway variable `OIDC_MACHINE_TOKENS` (default `on`). Clerk machines must be enabled on the instance.
