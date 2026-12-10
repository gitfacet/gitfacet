# Architecture decisions (ADR)

An ADR (*Architecture Decision Record*) records a structuring decision: the context, what was decided, what it changes and what was rejected. An accepted record is no longer rewritten; if the decision changes, a new record replaces it and the old one moves to the "superseded" status.

Detailed behaviors are in the canonical specifications [`openspec/specs/`](../../openspec/specs/README.md); the records explain why.

## Records

| No. | Title | Status | Date |
|---|---|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Permission model: folder granularity, built-in `@all`, reserved `.org/`, no agents | Accepted | December 9, 2026 |
| [ADR-002](ADR-002-controle-push.md) | Push control: refusals without leaks, code priority, hidden subfolder preserved | Accepted | December 9, 2026 |
| [ADR-003](ADR-003-architecture-modulaire.md) | Modular architecture: core and pluggable modules | Accepted (implemented in pass 2) | December 9, 2026 |
| [ADR-004](ADR-004-packaging-docker-railway.md) | Private Docker image, Railway deployment, separate E2E suite | Accepted (point 2 superseded by ADR-010 for the open source image) | December 9, 2026 |
| [ADR-005](ADR-005-authentification-duale.md) | Authentication: `dev` and `oidc` providers, sign-in through the `gfct` CLI | Accepted | December 9, 2026 |
| [ADR-006](ADR-006-revue-pr1.md) | Follow-up of the PR #1 review: the 8 points of "open decisions" | Accepted (point 5 open; point 6 settled by ADR-008) | December 9, 2026 |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Multi-tenant processing pipeline: identity before repository, josh lease, per-workspace maintenance | Accepted | December 10, 2026 |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | Declarative infrastructure: OpenTofu, Railway, GoDaddy DNS and Clerk | Accepted | December 10, 2026 |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Security: hardening from the audit and the SaaS josh pool | Accepted (remaining trade-offs: #26) | December 10, 2026 |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | Open source publishing in `gitfacet/gitfacet-server`, protected against booby-trapped pull requests | Accepted (implementation planned) | December 10, 2026 |
| [ADR-011](ADR-011-annuaire-identites-oidc.md) | Directory of people: readable names in the rules, identity by (`iss`, `sub`) | Accepted (points 2, 4, 5 superseded by ADR-012) | December 10, 2026 |
| [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md) | Required directory `.org/users.yaml`, which also names the super-admins (`admins.yaml` removed) | Accepted | December 10, 2026 |

## Questions still open

Status as of December 10, 2026. The details, with the default choice adopted for each point, are in [`revue-decisions.md`](revue-decisions.md).

1. **Root domain `gitfacet.com` (issue #25).** GoDaddy refuses a CNAME on the root: hand the DNS zone over to Cloudflare, or serve the site on `www.gitfacet.com` ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)). Only blocks the production site.
2. **Trade-offs after the security audit (issue #26)**: format of identities in SaaS (`SEC-02`, O1), target protection of the internal route (`SEC-07`), link between commit author and identity (`SEC-26`), who can connect repositories (O2), minimal image (`SEC-18`) ([ADR-009](ADR-009-securite-durcissement-et-saas-pool.md)). The safe default choices are in place.
3. **Production activation (issue #27)**: production Clerk instance, `GHCR_PULL_TOKEN` token, creation of the GitHub App (staging then production), `SAAS_CD_ENABLED=true` and protection of the `production` environment, deletion of the old `gitfacet-demo` project.
4. **SaaS plan default choices to confirm (O1 to O5)**: format of identities in SaaS (O1, which takes over point 5 of ADR-006), who can connect repositories (O2), SaaS modules in `dist/release/` (O3), isolation of josh ports (O4), cache erasure after uninstallation (O5).
5. **Facts to check on the real GitHub App and Railway (V1 to V5)**: V4 is verified (`su-exec` tool installed); V3 is settled (header check removed, the shared secret remains the control); V1, V2 and V5 remain to be observed in staging.

Point 6 of ADR-006 (web interface: one container or two services) is settled: two Railway services, `gateway` and `web` ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)).

## Writing a record

Name `ADR-<NNN>-<subject>.md`, next number. Sections: Status, Context, Decision, Consequences, Rejected alternatives, References. Add the row to the table above and update the affected specifications in the same commit.
