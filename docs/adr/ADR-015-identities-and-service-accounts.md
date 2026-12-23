# ADR-015: `.org/identities.yaml` and service accounts for agents

## Status

Accepted, December 11, 2026. Supersedes point 7 of [ADR-001](ADR-001-modele-acl.md) ("no agents") and renames the directory of [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md) and [ADR-013](ADR-013-strict-member-directory.md).

## Context

Agents (CI jobs, coding agents, indexers) need to clone and push with their own identity and their own rights, not with a person's. The gateway is stateless and only trusts signed OIDC tokens checked offline against the issuer's keys (`identite`). People are listed in `.org/identities.yaml`, the closed allowlist of ADR-013. Clerk, our issuer, offers *machines*: each has a secret key and mints M2M tokens, which can be JWTs signed by the same instance key as session tokens, with `sub` = the machine id (`mch_…`), `jti` = `mt_…`, `iat`/`exp`, and the machine's scopes in `aud`.

## Decision

1. **One directory for every identity.** `.org/users.yaml` becomes `.org/identities.yaml`, `version: 3`, with an `identities:` map. An entry has `type: user` (default) or `type: service`.
2. **Service accounts** are named `agent-<id>`, have a required `sub` (their Clerk machine id) and an optional `owner` (a person of the directory, accountable for it and allowed to mint its tokens), never an email, never `admin: true`.
3. **Uniform identity grants.** A service account is included in `@all` and may be a group member, so it receives the same read and write grants as any directory identity. It is never granted `admin` (direct service admin grants and `admin` grants to named groups containing a service account are refused at push; built-in `@all` and resolution cap service accounts at `write` as a second line). The optional `owner` is metadata only and never affects its permissions.
4. **Machine tokens at the gateway.** The `oidc` provider accepts a token whose `sub` starts with `mch_` as a machine identity (`OIDC_MACHINE_TOKENS`, on by default): signature, issuer, expiry and the maximum lifetime (1 h) still apply; `aud`, email and organization checks do not. A machine identity only matches a `type: service` entry by (`iss`, `sub`), and a person's token never matches a service account.
5. **Created from the app.** Repository admins add people and service accounts from the repository's own page in the reader (`.org/identities`). Each change is one commit pushed to the served branch with a compare-and-swap, like folder access. Creating a service account creates the Clerk machine first and deletes it if the commit fails. The owner, if any, or a repository admin mints JWTs valid 15 minutes or 1 hour; the app never stores them.
6. **Tenant binding.** SaaS records every machine in `workspace_service_accounts`, bound by `(workspace_id, repo_id)` to the repository that declared it. Registration is strict and ownership is checked before minting or deleting a Clerk machine. A machine lookup never consults Clerk organizations and only returns the matching active repository in the requested workspace.
7. **Compatibility.** A repository with only `.org/users.yaml` (version 2) keeps working; having both files is refused; the first change from the app renames the file in the same commit. `.org/agents.yaml` is refused.

## Consequences

- Revoking a service account is a commit that removes its entry: it takes effect on the next request, whatever tokens are still alive. Deleting the machine at Clerk only stops new tokens.
- The database binding prevents a workspace administrator from importing another tenant's machine id into a repository, minting its tokens, or deleting it.
- Tokens live at most an hour. Long-running agents and CI jobs get theirs through client credentials (change `add-client-credentials`): each service account has a client ID (`gfc_…`) and up to five secrets (`gfcs_…`, stored hashed, revocable one by one) that `POST /api/oauth/token` exchanges for a machine token after checking the account is still in the directory. `gfct` renews it from the credential helper. The Clerk machine secret key is never exposed.
- The web explorer now treats `@all` as built-in, as the gateway does, including service accounts. A service account with root read access can read `.org/`.

## Rejected alternatives

- **Required owner** (proposed first): would force a decision when the owner leaves, but there is no way yet to change an owner from the app. Optional for now; a person who still owns a service account can't be removed until it is removed or edited.

- **Opaque M2M tokens or Clerk API keys**: verification needs a call to Clerk on every git request, which the stateless gateway avoids.
- **A separate `.org/agents.yaml`**: two directories to keep consistent; ADR-013 wants a single allowlist.
- **Gateway-issued personal access tokens**: the gateway would need state and a signing secret.

## References

`server/crates/acl/src/parse.rs`, `server/modules/identity-oidc/src/lib.rs`, `web/lib/identities.ts`, `web/lib/service-accounts.ts`; OpenSpec change `add-service-accounts`.
