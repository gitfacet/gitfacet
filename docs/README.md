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
| [`openspec/specs/`](../openspec/specs/README.md) | Expected behavior by capability: permission format and resolution, filtered view, facet engine, push control, identity, CLI, SaaS tenants, managed storage, onboarding, deployable image, test suites |
| [`adr/`](adr/README.md) | Every decision with its status, from the permission model (ADR-001) to webhooks and the audit log (ADR-032) |
| [`architecture-modules.md`](architecture-modules.md) | Repository components, Rust interfaces of the pluggable modules and wiring |
| [`openspec/changes/add-local-reference-repository/design.md`](../openspec/changes/add-local-reference-repository/design.md) | Local reference repository design (historical: it predates the native engine) |
| [`pull-requests.md`](pull-requests.md) | Native pull requests: who sees them, web, CLI and HTTP API, limits |
| [`webhooks.md`](webhooks.md) | Outbound webhooks: events, payloads, signature verification |
| [`../formal/README.md`](../formal/README.md) | Formal verification: what is proven, what is tested, what is trusted |
| [`security/threat-model.md`](security/threat-model.md) | Threat model, with the [audit findings](security/audit-findings.md) |
| [`ci-byo-runners.md`](ci-byo-runners.md) | CI runners: managed sizes, external pools, job identity, and customer-owned GitHub organizations |
| [`ci.md`](ci.md) | Continuous integration: tasks, Turborepo graph and result cache, parallel run on one machine, measures, switching to a larger machine |
| [`runbooks/postgres-backup-restore.md`](runbooks/postgres-backup-restore.md) | PostgreSQL encrypted backups, R2 export, restore drill, and disaster recovery |
| [`runbooks/break-glass-redeploy.md`](runbooks/break-glass-redeploy.md) | Emergency redeployment of exact image digests from an operator's machine, when `cd-saas` or GitFacet itself is down |
| [`ai-reviewer.md`](ai-reviewer.md) | OpenRouter pull-request reviewer, secret setup, and runner cost comparison |
| [`permissions.schema.json`](permissions.schema.json) | JSON Schema of a strict-format `.permissions` (for input assistance in an editor) |
| [`josh-filtres.html`](josh-filtres.html) | Historical: how the former josh-based reading worked, in diagrams |
| [`design/agent-load-and-github-throttling.md`](design/agent-load-and-github-throttling.md) | Agent load: why GitFacet stalls at 5 pushes per minute, what GitHub enforces and how it throttles Git, repacking |
| [`design/materialized-facets/`](design/materialized-facets/) ([design](design/materialized-facets/materialized-facets.html), [technical specification](design/materialized-facets/spec.md)) | Materialized facets on persistent NVMe with Git alternates (`main.git` + `facets.git`), V1 update-all-impacted on write (with V2 lazy valve), freshness gate, Git-native metadata, push verification at latest `H`, native `gix` engine, and 500-facet Git-only test suite |
| [`naming.md`](naming.md) | Product name (GitFacet) and competition |
| [`archive/`](archive/README.md) | Former design documents, with what replaces them |
| [`server/README.md`](../server/README.md) | Gateway manual: architecture, variables, local run, read and push rules |
| [`cli/README.md`](../cli/README.md) | `gfct` manual |
| [`tests/README.md`](../tests/README.md) | Test suites: Phase 0 (historical josh reference), mock identity provider, E2E |
| [`tests/e2e/SCENARIOS.md`](../tests/e2e/SCENARIOS.md) | Scenario catalog of the E2E suite |
| [`manual-e2e-plan.md`](manual-e2e-plan.md) | Reference manual E2E test plan (onboarding, CLI `gfct`, multi-branch, and OSS demo verification) |

## Status as of December 22, 2026

### Shipped on `main`

| Topic | Status |
|---|---|
| Filtered clone, fetch and pull | Native Rust `facet-engine`, with filtered commits stored on local disk ([ADR-021](adr/ADR-021-materialized-facets-engine.md)). `josh-proxy` no longer runs in production; it remains a reference in tests |
| Push | Every path is checked, hidden folders are preserved, the change is written upstream ([ADR-002](adr/ADR-002-controle-push.md)) |
| Branches | Create, update and delete. The default branch decides the rights on all of them ([ADR-024](adr/ADR-024-main-governed-branches.md)) |
| Pull requests | Visible only to people who can read every affected file. Merge protections are opt-in ([guide](pull-requests.md)) |
| CI | Isolated virtual machines on Fly Machines or in the customer's GitHub organization, write-only `secrets.ci` ([ADR-026](adr/ADR-026-ci-secrets-and-isolated-runners.md)) |
| Identity | Better Auth in the SaaS ([ADR-018](adr/ADR-018-better-auth.md)), any OpenID Connect provider in single-tenant mode, `dev` for local tests. Service accounts for agents ([ADR-015](adr/ADR-015-identities-and-service-accounts.md)) |
| `gfct` CLI | Sign-in, credential helper, clone, sync, pull requests, validation ([manual](../cli/README.md)) |
| MCP connector | One endpoint per workspace, with the signed-in person's own rights ([details](../web/README.md)) |
| Webhooks and audit log | Signed webhooks limited to what a service account can read, append-only security log ([ADR-032](adr/ADR-032-scoped-webhooks-and-audit-log.md)) |
| Formal verification | 62 Lean theorems, Stateright models M1–M6, 22 Kani harnesses, conformance and Proptest comparisons. The whole product is not proven ([scope](../formal/README.md)) |

### Out of scope today

| Topic | Behavior |
|---|---|
| Git LFS | Its endpoints answer 404; a committed pointer is an ordinary file |
| Submodules | A push that adds one is refused |
| Symbolic links | Refused, unless the root `.permissions` says `symlinks: intra-facet`. Then only relative links inside the repository, to a file every reader of the link can read or to a folder with exactly the same readers ([ADR-029](adr/ADR-029-intra-facet-symlinks.md)) |
| `secrets.local` (secrets readable on a workstation) | Reserved name, refused |
| Service accounts on MCP | They use Git and `gfct` |
