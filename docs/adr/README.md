# Architecture decisions (ADR)

An ADR (*Architecture Decision Record*) records a structuring decision: the context, what was decided, what it changes and what was rejected. An accepted record is no longer rewritten. If the decision changes, a new record replaces it and the old one moves to the "superseded" status.

Detailed behaviors are in the canonical specifications [`openspec/specs/`](../../openspec/specs/README.md); the records explain why.

This index was audited against the repository at **December 13, 2026**. The canonical private repository is [`gitfacet/gitfacet`](https://github.com/gitfacet/gitfacet). Historical ADR text keeps the repository names and dates that were valid when each decision was accepted.

## Records

| No. | Title | Status at the audit date | Date |
|---|---|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Permission model: folder granularity, built-in `@all`, reserved `.org/`, reserved `agent-` namespace | Accepted for the base permission model; service-account identities are defined by superseding [ADR-015](ADR-015-identities-and-service-accounts.md) | December 9, 2026 |
| [ADR-002](ADR-002-controle-push.md) | Push control: refusals without leaks, code priority, hidden subfolder preserved | Accepted; gateway push replay, refusal ordering and hidden-tree preservation are implemented and covered by server tests | December 9, 2026 |
| [ADR-003](ADR-003-architecture-modulaire.md) | Modular architecture: core and pluggable modules | Accepted and implemented in the pass-2 crates and modules | December 9, 2026 |
| [ADR-004](ADR-004-packaging-docker-railway.md) | Private Docker image, Railway deployment, separate E2E suite | Accepted and implemented for the private Railway image; the open-source image path is superseded by ADR-010 | December 9, 2026 |
| [ADR-005](ADR-005-authentification-duale.md) | Authentication: `dev` and `oidc` providers, sign-in through the `gfct` CLI | Accepted; OIDC, RFC 9728 discovery, `gfct auth login` (PKCE & RFC 8628 device flow), `whoami`, `logout` and the credential helper are implemented on `main` | December 9, 2026 |
| [ADR-006](ADR-006-revue-pr1.md) | Follow-up of the PR #1 review: the 8 points of "open decisions" | Accepted; point 5 is superseded by ADR-013 and point 6 is implemented as the `gateway` plus `web` services | December 9, 2026 |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Multi-tenant processing pipeline: identity before repository and per-repository isolation | Accepted for ordering and isolation; runtime Josh lease and maintenance portions superseded by ADR-021 | December 10, 2026 |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | Declarative infrastructure: OpenTofu, Railway, GoDaddy DNS and Clerk | Accepted; OpenTofu, Railway, Clerk, Cloudflare DNS and the staged CD chain are present. Current DNS has moved from the historical GoDaddy plan to Cloudflare | December 10, 2026 |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Security: hardening from the audit and the SaaS josh pool | Accepted and implemented for the hardening and pool code. Remaining product/security choices are tracked in #26 | December 10, 2026 |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | Open source publishing in `gitfacet/gitfacet-server`, protected against booby-trapped pull requests | Accepted; the public repository, export checks, sync PR workflow, daily sync check and public `ci.yml`/`publish.yml` exist. Release-governance and registry settings still need a human check | December 10, 2026 |
| [ADR-011](ADR-011-annuaire-identites-oidc.md) | Directory of people: readable names in the rules, identity by (`iss`, `sub`) | Accepted; optional-directory behavior is superseded by ADR-012, and closed membership is completed by ADR-013 | December 10, 2026 |
| [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md) | Required directory `.org/users.yaml`, which also names the super-admins (`admins.yaml` removed) | Accepted and implemented; its `admin: true` is superseded by ADR-019 | December 10, 2026 |
| [ADR-013](ADR-013-strict-member-directory.md) | Strict member directory | Accepted and implemented; `.org/users.yaml` is a closed repository allowlist, with optional OIDC provider filters | December 10, 2026 |
| [ADR-014](ADR-014-josh-pool-oss.md) | Historical JoshPool in the single-tenant OSS image | Superseded in full for production runtime by ADR-021; Josh remains test-oracle only | December 13, 2026 |
| [ADR-015](ADR-015-identities-and-service-accounts.md) | `.org/identities.yaml` and service accounts for agents (Clerk machines) | Accepted and implemented with workspace/repository ownership binding | December 13, 2026 |
| [ADR-016](ADR-016-multi-branch.md) | Multi-branch support with branch-carried permissions | Implemented (PR #158, PR #162, PR #169) | December 15, 2026 |
| [ADR-017](ADR-017-railway-scaling-topology.md) | Railway scaling topology with reconstructible repository caches | Proposed; Stage 1 implemented, Stage 2 designed for OpenTofu rollout | December 14, 2026 |
| [ADR-018](ADR-018-better-auth.md) | Sign-in with Better Auth, the web app as OIDC issuer | Accepted | December 14, 2026 |
| [ADR-019](ADR-019-repository-admins-from-root-permissions.md) | Repository admins come from the root `.permissions`; `inherit` written out below the root | Accepted; replaces ADR-012's `admin: true` | December 16, 2026 |
| [ADR-020](ADR-020-managed-github-storage.md) | Managed GitHub storage and simplified SaaS onboarding | Accepted; isolates storage in `gitfacet-repos` and keeps customer GitHub integrations optional | December 16, 2026 |
| [ADR-021](ADR-021-materialized-facets-engine.md) | Native Rust `FacetEngine` with materialized Git facets on persistent local block storage | Accepted; clean-break replacement for runtime Josh; Josh is test-oracle only | December 16, 2026 |
| [ADR-023](ADR-023-dag-merges-and-rewrite-recovery.md) | Deterministic projection of upstream merges and safe recovery of rewritten facets | Proposed | December 19, 2026 |
| [ADR-024](ADR-024-main-governed-branches.md) | Main-governed multi-branch support | Proposed | December 20, 2026 |
| [ADR-025](ADR-025-filtered-pull-requests.md) | Native pull requests with whole-request visibility | Proposed | December 21, 2026 |
| [ADR-026](ADR-026-ci-secrets-and-isolated-runners.md) | Write-only CI secrets in `.permissions` and isolated Fly Machines with optional GitHub BYO | Accepted | December 22, 2026 |
| [ADR-027](ADR-027-formal-verification-architecture.md) | Formal verification architecture, trusted computing base and scope limitations | Proposed | December 21, 2026 |
| [ADR-028](ADR-028-rust-github-app-control-plane.md) | Rust GitHub App control plane and zero-GitHub-data-plane web boundary | Proposed | December 21, 2026 |
| [ADR-029](ADR-029-intra-facet-symlinks.md) | Opt-in strictly intra-facet symbolic links | Accepted; `symlinks: intra-facet` in the root `.permissions`, refused by default; files, and folders with exactly the readers of the link | December 22, 2026 |
| [ADR-030](ADR-030-unified-runner-protocol.md) | Runner Protocol v1 for external pools, workflow v2, managed runner sizes and federated job identity | Proposed | December 22, 2026 |
| [ADR-031](ADR-031-filtered-git-tags.md) | Filtered Git tags governed by the default branch | Proposed | December 22, 2026 |
| [ADR-032](ADR-032-scoped-webhooks-and-audit-log.md) | Facet-scoped signed webhooks and append-only workspace security audit log | Proposed; implemented with the record | December 22, 2026 |

ADR-022 is reserved by [the external repository proposal](https://github.com/gitfacet/gitfacet/pull/274).

### Trusted Computing Base (TCB) & Scope Limitations

[ADR-027](ADR-027-formal-verification-architecture.md) separates 62 Lean model theorems,
bounded Stateright and Kani checks, and implementation evidence from 40 vectors and live
differential testing. Commit metadata and DAG topology are shared. The production TCB
remains unproven. End-to-end confidentiality is therefore not mathematically proven.

### Runtime Josh notes

ADR-007 remains authoritative for identity-before-repository ordering, tenant isolation and the
per-repository write pipeline. Its runtime Josh lease and maintenance portions are superseded by
[ADR-021](ADR-021-materialized-facets-engine.md). ADR-014 is superseded in full for production
runtime behavior. `josh-proxy` and `josh-pool` are retained only in the oracle test toolchain.

## Questions still open

Status as of **December 13, 2026**. The detailed evidence, defaults and human actions are in [`revue-decisions.md`](revue-decisions.md).

1. **Issue #25 is closed.** Cloudflare DNS and the current web edge now handle the apex and `www.gitfacet.com`; the old GoDaddy CNAME choice is no longer blocking production. The current declarations are in [`infra/README.md`](../../infra/README.md), outside this ADR perimeter.
2. **Issue #26 remains open for two genuine decisions.** The strict member allowlist closes SEC-02. The remaining choices are the `/api/internal/repo-token` proof design (SEC-07) and whether to replace the scanned Josh base with a smaller image (SEC-18). Commit author binding (SEC-26) is settled by Q-67: the gateway rewrites the author and committer of pushed commits with the authenticated identity, and its audit log names who pushed. The web control plane already restricts repository connection to Clerk `org:admin` members.
3. **Issue #27 remains open for production activation.** The isolated Railway workspace, OSS demo, staging plans and digest-based CD chain are present. A human still has to finish the production Clerk instance and DNS validation, create the production GitHub App, configure `GHCR_PULL_TOKEN` and the production reviewer gate, enable `PROD_INFRA_ENABLED` or the equivalent production switch, and retire the legacy demo resources after validation.
4. **Issue #68 is superseded by ADR-021.** The single-tenant OSS gateway and image use native `FacetEngine` materialized facets. Historical JoshPool code may remain only in the oracle test toolchain and is not a production dependency.
5. **Google Workspace service-account support needs a code-level gate.** The current OIDC implementation validates `ORG_DOMAIN` against every email and therefore cannot yet accept a `*.gserviceaccount.com` email while `ORG_DOMAIN` is the Workspace domain. Issue #14 must not be declared deployed until the service-account branch and live Google smoke test pass.

The following points are confirmed in code or documentation and are no longer open decisions: the `gfct` login flow, O1's directory-backed (`iss`, `sub`) identity model, O2's administrator-only repository connection, O3's inclusion of SaaS modules in the generated distribution tree, V3's removal of the forwarded-header check, and V4's `su-exec` privilege drop. O4 (josh port reachability on a shared Railway private network), O5 (cache deletion after an App uninstall), and V5 (long-run pack-count behavior in staging) remain operational trade-offs or observations.

## Writing a record

Name `ADR-<NNN>-<subject>.md`, next number. Sections: Status, Context, Decision, Consequences, Rejected alternatives, References. Add the row to the table above and update the affected specifications in the same commit. Accepted ADR-001 through ADR-012 retain their historical decision text.
