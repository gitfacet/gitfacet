# Proposal

## Why

People who see only a facet need to review and merge branches without an upstream
account. Foundation 2 supplies authorized branch views, but a shared discussion
can reveal changes outside any one participant's view.

## What Changes

- Allow mixed-folder PRs and disclose the entire request only to readers of all
  affected elements. Enforce this rule on every surface, including search and checks.
- Number PRs sequentially within each repository. Keep direct pushes available,
  with advisory reviews and no required checks.
- Store revision-bound discussions, reviews and check runs. Bind future CI to
  the opener and restrict results to readers of the entire run scope.
- Expose the same operations through the Web UI, API, CLI and explicitly
  authorized MCP tools. Preserve read-only access for existing MCP clients.
- Add a gateway operation for squash, rebase and fast-forward, and two-parent
  merges with existing push checks and conditional publication.

## Capabilities

### New Capabilities

- `filtered-pull-requests` covers storage, visibility, collaboration, API, Web and MCP.
- `check-runs` covers the opener-bound producer contract and filtered check results.

### Modified Capabilities

- `controle-push` adds checked server merges alongside ordinary client pushes.
- `cli` adds native pull request commands using the current GitFacet identity.

## Impact

Extend the Rust gateway and its existing policy and push paths, the Web control
plane and PostgreSQL migrations, and the Rust CLI. Support managed and linked
repositories. Keep upstream GitHub PRs, CI execution, secret management and new
branch protection out of scope. Coordinate the connector contract with the
unarchived MCP changes. See [ADR-025](../../../docs/adr/ADR-025-filtered-pull-requests.md).
