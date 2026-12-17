# Canonical specifications

These files are the **source of truth** for the behavior of git-acl (GitFacet). They were consolidated on December 9, 2026 from the proposal [`openspec/changes/mvp-phase-1/`](../changes/mvp-phase-1/README.md), the E2E catalog [`tests/e2e/SCENARIOS.md`](../../tests/e2e/SCENARIOS.md), the code of `server/` and `cli/`, and the decisions in [`docs/adr/`](../../docs/adr/README.md). In case of disagreement with a document in [`docs/archive/`](../../docs/archive/README.md), these specifications prevail.

Format: each capability has a `spec.md` with `## Purpose`, then `### Requirement:` entries (requirements, with the SHALL / MUST keywords of the standard) and `#### Scenario:` entries (GIVEN / WHEN / THEN examples).

## Capabilities

| Capability | Purpose | Status in the code |
|---|---|---|
| [`facet-engine`](facet-engine/spec.md) | Native materialized facets, storage, projection, freshness, recovery and security barriers | Clean-break V1 capability; implementation in progress |
| [`format-permissions`](format-permissions/spec.md) | `.permissions` and `.org/` files: syntax, roles, groups, built-in `@all`, folder granularity | Reading in place; push refusals to build with the push |
| [`resolution-droits`](resolution-droits/spec.md) | Computing an identity's effective role on each folder | In place (`server/crates/acl`), except built-in `@all` |
| [`vue-filtree`](vue-filtree/spec.md) | What an identity receives on clone and fetch | In place (`server/crates/gateway`) |
| [`controle-push`](controle-push/spec.md) | Accepting or refusing a push, refusal format | In place (`server/crates/gateway/src/push.rs`, `server/crates/acl/src/push_policy.rs`) |
| [`identite`](identite/spec.md) | Who makes the request: `dev` and `oidc` providers, discovery for the CLI | In place |
| [`cli`](cli/spec.md) | `gfct auth login` and `git` credential helper | In place (`auth login`, device flow, `whoami`, `logout`, credential helper) |
| [`image-deployable`](image-deployable/spec.md) | Docker image, configuration, log, Railway deployment | In place (`dist/Dockerfile`, `dist/Dockerfile.saas`, Railway) |
| [`reference-repository`](reference-repository/spec.md) | Native `main.git` and `facets.git`, shared head checks, metadata recovery, capacity and envelope thresholds | Clean-break V1 capability; implementation in progress |
| [`locataires-saas`](locataires-saas/spec.md) | Multi-organization SaaS tenant resolution, caches, and workspace isolation | In place (`server/modules/tenant-saas`) |
| [`load-robustness`](load-robustness/spec.md) | Latency, concurrency, shutdown, keepalive, restart, and isolation budgets | In place (`tests/e2e/run-load.sh`) |
| [`banc-e2e`](banc-e2e/spec.md) | Hermetic end-to-end suite and its 72 scenarios | Suite in place (read); catalog to wire up |
| [`onboarding-memory-bootstrap`](onboarding-memory-bootstrap/spec.md) | Least-privilege empty-memory creation and existing-repository access bootstrap | In place in `web/` |
| [`managed-github-storage`](managed-github-storage/spec.md) | Isolated managed GitHub storage, scoped upstream tokens, provisioning, and simplified onboarding | Designed; implementation follows the managed-storage OpenSpec change |
| [`workspace-onboarding`](workspace-onboarding/spec.md) | Workspace creation (user handle & repo name), beta enrollment isolation, invitations, early acceptance, and reset semantics | Enrollment isolation and email-bound invitations in place in `web/`; user-chosen handle/repo (#253), atomic enrollment rollback, non-admin waiting state, and workspace reset designed |

## Retired capabilities

`pool-josh` has been removed as a production capability by [ADR-021](../../docs/adr/ADR-021-materialized-facets-engine.md). Josh is retained only by the oracle test toolchain.

## Decisions reflected everywhere

1. Folder granularity only: the `files:` key is refused at push time (`format` code), read for compatibility ([ADR-001](../../docs/adr/ADR-001-modele-acl.md)).
2. `git rm -r` of a visible folder that contains a hidden subfolder: the visible content is deleted, the hidden subfolder is kept as is (S07, [ADR-002](../../docs/adr/ADR-002-controle-push.md)).
3. Built-in `@all` = any authenticated person; `.org/groups/all.yaml` refused at push time; `.org/` modifiable by repository admins only (`admin` on the root `.permissions`, ADR-019) ([ADR-001](../../docs/adr/ADR-001-modele-acl.md)).
4. Agents (`agent-*`, `.org/agents.yaml`) out of scope.
5. Refusals: `remote: git-acl: denied: <path>: <code>: <explanation>`, priority `unauthorized` > `format` > `file-too-large` > `different-readers`, no leak ([ADR-002](../../docs/adr/ADR-002-controle-push.md)).
6. Sign-in through the `gfct` CLI and the `/.well-known/oauth-protected-resource` discovery ([ADR-005](../../docs/adr/ADR-005-authentification-duale.md)).
7. E2E suite in `dev` in front of a local repository, separate from the Railway deployment in `oidc` with a private image ([ADR-004](../../docs/adr/ADR-004-packaging-docker-railway.md)).
8. Managed SaaS workspaces use the isolated `gitfacet-repos` storage organization and the `gitfacet-storage` App; customer GitHub OAuth and optional BYO GitHub remain separate and least-privilege ([ADR-020](../../docs/adr/ADR-020-managed-github-storage.md)).

## Changing a specification

A change goes through a new proposal in `openspec/changes/<name>/`, then through the update of these files. A structuring decision is first written as an ADR in [`docs/adr/`](../../docs/adr/README.md).


## Native clean-break note

The production Git path uses `FacetEngine` materialized namespaces and persistent local block
storage. Runtime Josh URLs, leases, pool settings, `JOSH_*` variables and the 32-pack ceiling are
retired. The web repository-content and MCP reader cut-over in design specification §6.6 is the
immediate follow-up wave. Josh references that remain in this repository are test-oracle fixtures.
