# git-acl (GitFacet) documentation

The repository membership model is defined by [ADR-013](adr/ADR-013-strict-member-directory.md).

Documentation entry point. Three sources are authoritative, in this order:

1. **Behavior**: canonical specifications [`openspec/specs/`](../openspec/specs/README.md).
2. **Decisions and their rationale**: records in [`docs/adr/`](adr/README.md).
3. **Code architecture**: [`architecture-modules.md`](architecture-modules.md).

Everything in [`docs/archive/`](archive/README.md) is historical (kept verbatim in its original French) and is no longer authoritative.

## Index

| Document | Contents |
|---|---|
| [`openspec/specs/`](../openspec/specs/README.md) | 8 capabilities: permission format, permission resolution, filtered view, push control, identity, CLI, deployable image, E2E suite |
| [`adr/`](adr/README.md) | ADR-001 to ADR-006: permission model, push, modules, image and Railway, authentication, follow-up of the PR #1 review |
| [`architecture-modules.md`](architecture-modules.md) | Repository components, Rust interfaces of the pluggable modules, wiring, pass 2 plan |
| [`openspec/changes/add-local-reference-repository/design.md`](../openspec/changes/add-local-reference-repository/design.md) | Local reference repository design and the before/after josh-proxy architecture, including the PR #136 boundary |
| [`ci-byo-runners.md`](ci-byo-runners.md) | Customer-owned CI runner organizations, installation and live smoke tests |
| [`ci.md`](ci.md) | Continuous integration: tasks, Turborepo graph and result cache, parallel run on one machine, measures, switching to a larger machine |
| [`runbooks/postgres-backup-restore.md`](runbooks/postgres-backup-restore.md) | PostgreSQL encrypted backups, R2 export, restore drill, and disaster recovery |
| [`ai-reviewer.md`](ai-reviewer.md) | OpenRouter pull-request reviewer, secret setup, and runner cost comparison |
| [`permissions.schema.json`](permissions.schema.json) | JSON Schema of a strict-format `.permissions` (for input assistance in an editor) |
| [`josh-filtres.html`](josh-filtres.html) | How josh filters and two-pass reading work, in diagrams |
| [`design/agent-load-and-github-throttling.md`](design/agent-load-and-github-throttling.md) | Agent load: why GitFacet stalls at 5 pushes per minute, what GitHub enforces and how it throttles Git, repacking |
| [`design/materialized-facets/`](design/materialized-facets/) ([design](design/materialized-facets/materialized-facets.html), [technical specification](design/materialized-facets/spec.md)) | Materialized facets on persistent NVMe with Git alternates (`main.git` + `facets.git`), V1 update-all-impacted on write (with V2 lazy valve), freshness gate, Git-native metadata, push verification at latest `H`, native `gix` engine, and 500-facet Git-only test suite |
| [`naming.md`](naming.md) | Product name (GitFacet) and competition |
| [`archive/`](archive/README.md) | Former design documents, with what replaces them |
| [`server/README.md`](../server/README.md) | Gateway manual: variables, startup, josh hardening |
| [`cli/README.md`](../cli/README.md) | `gfct` manual |
| [`tests/README.md`](../tests/README.md) | Test suites: Phase 0, mock identity provider, E2E |
| [`tests/e2e/SCENARIOS.md`](../tests/e2e/SCENARIOS.md) | Catalog of the 72 scenarios of the E2E suite |
| [`manual-e2e-plan.md`](manual-e2e-plan.md) | Reference manual E2E test plan (onboarding, CLI `gfct`, multi-branch, and OSS demo verification) |

## Status as of December 9, 2026

| Topic | Status |
|---|---|
| Filtered read (clone, fetch, pull) | In place: two passes on the same head, cut in time, only `main` advertised |
| Identity | In place: `dev` (E2E suite) and `oidc` (Clerk, Google…), discovery for the CLI |
| `gfct` CLI | `auth login` (PKCE & device flow), `whoami`, `logout` and credential helper in place |
| Strict permission format | Specified (ADR-001); the parser still accepts the old format, built-in `@all` to do |
| Push | Specified (ADR-002); every push answers 403 today |
| Private image and Railway | Specified (ADR-004); `dist/` and continuous integration in progress |
| Pluggable modules | Specified (ADR-003); code moves in pass 2 |
| Web interface | In place in `web/`, serving the public site and SaaS control plane on Railway |
