# Decision review — GitFacet (ADR-001 to ADR-010)

Status as of December 10, 2026. This document summarizes all the decisions made, then lists what remains to be settled or done by a person. It can be copied as is into a "Decision review" GitHub issue. The details and rationale are in each record of [`docs/adr/`](README.md).

## 1. Decisions made

Ten records, grouped into five themes.

### 1.1 Permissions and push control

| Record | Main decision |
|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Permissions per folder only; `files:`, `push_mode`, `history_on_grant`, `owners` refused at push time; `@all` = any authenticated person; `.org/` reserved to super-admins; no `agent-*` accounts. |
| [ADR-002](ADR-002-controle-push.md) | Push refusals without leaks (never a hidden path quoted), strict code priority, all or nothing, hidden subfolder preserved on deletion, a single `main` branch, linear history. |
| [ADR-006](ADR-006-revue-pr1.md) | The 8 points of the PR #1 review: 6 settled, point 5 (identity format) remains open, point 6 (web interface) is settled by ADR-008. |

### 1.2 Gateway architecture

| Record | Main decision |
|---|---|
| [ADR-003](ADR-003-architecture-modulaire.md) | A core without input/output and pluggable modules, chosen at startup; the core never sees a token. |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Fixed order of a request: path → identity → repository → josh → permissions; an anonymous client receives `401` without the repository being looked up; josh maintenance per workspace. |

### 1.3 Identity

| Record | Main decision |
|---|---|
| [ADR-005](ADR-005-authentification-duale.md) | Two providers: `oidc` (production) and `dev` (test suites only, never implicit); sign-in through `gfct auth login` with PKCE; no sign-in page on the gateway. |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | OIDC closed by default (`ORG_DOMAIN` or `OIDC_ORG_ID` mandatory, except SaaS which delegates membership to `web`); 1 h tokens by default; hardened `gfct` CLI. |

### 1.4 Deployment and infrastructure

| Record | Main decision |
|---|---|
| [ADR-004](ADR-004-packaging-docker-railway.md) | A generic image, deployed on Railway from `dist/release/`; separate hermetic E2E suite. The "no public image" point is replaced by ADR-010 for the open source image. |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | OpenTofu `1.13.11`, state in Postgres (`gitfacet-tfstate`), Railway space `Git Facet`; two Railway providers; GoDaddy v3 DNS; Clerk with a public CLI client and PKCE; SaaS as two services (`gateway` without access to Postgres or to the GitHub App key, `web`); demo `demo.gitfacet.com` in `gitfacet-oss-demo`; pipeline `ci → cd-dist → cd-e2e-live → cd-railway`; `cd-saas` deploys by exact image digest. |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | Core and CLI published under the MIT license in `gitfacet/gitfacet-server` through a pull request reviewed by a person; public workflows without secrets on pull requests; publishing only on `main` or a tag, in the protected `release` environment. **Implementation planned.** |

### 1.5 Security

| Record | Main decision |
|---|---|
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Fixes for the 28 audit findings: delivery pipeline protected against forks of the repository (`SEC-01`), pinned actions, push without hidden-object grafting (`SEC-03`), size, rate and timeout limits, protected internal route and double-proof GitHub App linking, blocking CI gates (suite of 75 attacks). Josh pool: 64 rotating ports, `--require-auth`, no process as root. |

## 2. Open points and human actions

Three issues and ten points of the SaaS plan. For each point, a default choice is applied in the meantime.

### 2.1 Issues

| Issue | Topic | What is needed | Blocks |
|---|---|---|---|
| #25 | Root domain `gitfacet.com` | Choose: DNS zone at Cloudflare, or site on `www.gitfacet.com` (GoDaddy refuses a CNAME alias on the root). | Production site |
| #26 | Trade-offs after the audit | Choose: format of identities in SaaS (`SEC-02`, O1); strengthened shared secret or signed request, or tokens issued by the gateway (`SEC-07`); link between commit author and identity (`SEC-26`); who can connect repositories (O2); minimal image or josh image under continuous scanning (`SEC-18`). The safe defaults are already in place. | Nothing: non-blocking points |
| #27 | Production activation | Create the production Clerk instance and retrieve its keys and DNS records; create `GHCR_PULL_TOKEN`; create the GitHub App (staging then production) with `infra/github-app/create-app.sh`, after #25; set `SAAS_CD_ENABLED` to `true` and protect the `production` environment (human approval, depending on the GitHub plan); delete the old `gitfacet-demo` project after `demo.gitfacet.com` is validated. | SaaS go-live |

### 2.2 SaaS plan decisions (default choice applied)

| No. | Question | Default choice |
|---|---|---|
| O1 | Identifier of people in SaaS: part before `@` of the address, or Clerk user name? (takes over point 5 of ADR-006; tracked in #26) | Email address |
| O2 | Who can connect repositories: administrators of the Clerk organization, or any member? (tracked in #26) | Administrators only |
| O3 | SaaS modules shipped in the private distributable folder `dist/release/`? | Yes (excluded from the public repository, ADR-010) |
| O4 | Isolate josh ports from the other Railway services? | Not in version 1; mitigated by `--require-auth` |
| O5 | Erase the josh cache as soon as the GitHub App is uninstalled? | No: erased when the disk is cleaned up |

### 2.3 Facts to check in staging

| No. | Assumed fact | Status |
|---|---|---|
| V1 | GitHub answers `GET /user/memberships/orgs/<login>` with the App's user token | To check; otherwise add the "Members: read" permission |
| V2 | On installation, GitHub returns `code`, `state` and `installation_id` | To check; linking by choice covers the opposite case |
| V3 | Only Railway's public entry adds `X-Forwarded-For` | Settled: check removed (Next.js adds this header itself); the shared secret remains the control |
| V4 | The josh image contains a tool to leave `root` | Settled: no; `su-exec` installed in the SaaS image |
| V5 | The josh mirror stays under 20 packs in endurance | To observe; measured by the endurance suite |

### 2.4 Checklist

- [ ] #25 — root domain
- [ ] #26 — trade-offs after the audit
- [ ] #27 — production activation
- [ ] O1 to O5 — confirm or change the default choices
- [ ] V1, V2, V5 — observe in staging
- [ ] ADR-010 — create `gitfacet/gitfacet-server`, the `release` environment and the publishing tokens
