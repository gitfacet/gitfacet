# Proposal

## Why

GitFacet needs a private Git upstream for every managed workspace without mixing customer data
with product CI or granting a customer-facing GitHub integration organization-wide administration.
The current onboarding also makes a customer GitHub repository a prerequisite, while the managed
product can create and serve an isolated repository itself.

## What Changes

- Add a dedicated `gitfacet-repos` storage organization and `gitfacet-storage` GitHub App with
  repo-scoped installation tokens and opaque private repository names.
- Add managed repository metadata, idempotent provisioning, installation mutation queues, bounded
  token caches, and multi-organization storage-pool selection.
- Extend I4 with an optional private `upstream_repo` while preserving the customer-facing
  `<workspace>/<repo>` contract.
- Coordinate GitHub synchronization through `FacetEngine`'s persistent local `main.git` and
  per-repository locks.
- Cut onboarding to `Workspace` -> `Team` -> `Done`, automatically provision managed storage, and
  move optional BYO GitHub to Workspace Settings as a Phase 2 backup origin.

## Non-Goals / Out of Scope

- Migrating, copying, or renaming existing customer repositories.
- Giving the storage App access to customer organizations or `gitfacet/gitfacet`.
- Exposing storage organization names, opaque repository names, installation IDs, or installation
  tokens through browser, Git, commit, or MCP interfaces.
- Replacing customer GitHub OAuth or removing the optional least-privilege BYO GitHub App.
- Changing GitFacet ACL semantics, repository-admin rules, or Git Smart HTTP behavior outside the
  managed upstream mapping and synchronization coordination.
