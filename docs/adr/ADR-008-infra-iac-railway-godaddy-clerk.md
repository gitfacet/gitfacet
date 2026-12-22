# ADR-008 — Declarative infrastructure: OpenTofu, Railway, GoDaddy DNS and Clerk

**Status:** accepted, December 10, 2026. Implemented by PRs #29, #30, #31 and #45 (`infra/`, `cd-e2e-live`, `cd-saas`, `gitfacet-saas` image). Complements [ADR-004](ADR-004-packaging-docker-railway.md): the demo keeps the same principle (`dist/release/` folder deployed by `railway up`), but changes project, address and pipeline.

## Context

Until now, the demo ran in a Railway project `gitfacet-demo` configured by hand, in the personal space, with three GitHub secrets specific to that project (`RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID`). The SaaS needs more: two environments (staging and production), a `web` site, a Postgres database, `gitfacet.com` domains, an identity provider configured the same way everywhere and a GitHub App. Configuring everything by hand would make the environments drift apart and make any rollback uncertain.

Detailed plan: [`infra-iac-cicd-blueprint.md`](../design/infra-iac-cicd-blueprint.md); SaaS topology: [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.6; trade-offs: [`wave2-reconciliation.md`](../design/wave2-reconciliation.md).

## Decision

1. **OpenTofu `1.13.11` describes the whole infrastructure.** OpenTofu reads files that describe the desired infrastructure and creates or corrects it. The version is pinned in [`infra/versions.tofu.env`](../../infra/versions.tofu.env), read by the workflows. At least version 1.11 is required, the first that never writes secret variables into the state (the file where OpenTofu records what it created). Three roots, each applied in one go: `infra/envs/oss-demo`, `infra/envs/staging`, `infra/envs/prod`.
2. **State in Postgres, on Railway.** The state is stored by OpenTofu's built-in Postgres storage (`backend "pg"`), in a database of the dedicated Railway project `gitfacet-tfstate`, one schema per root (`oss_demo`, `staging`, `prod`). The project and the database are created by [`infra/bootstrap/create-tfstate-db.sh`](../../infra/bootstrap/create-tfstate-db.sh) ("look up, otherwise create"; `--print-only` mode for plans). The database address is derived from the Railway token: no new secret. The lock is a Postgres lock that drops by itself if the connection is cut. The state is deliberately not encrypted: what it contains is already readable by anyone with access to the Railway space.
3. **Isolation in the Railway workspace `Git Facet`.** Everything (state, demo, SaaS) lives in this dedicated space, driven by a workspace token (`RAILWAY_API_TOKEN`). Project, environment and service identifiers are no longer secrets: [`infra/scripts/railway-ids.sh`](../../infra/scripts/railway-ids.sh) looks them up by name on every run.
4. **Two Railway providers in the same module** (a provider is the plugin that talks to a given service):
   - `lachieh/railway`, pinned to the exact version `0.1.0`, for projects, environments, services, database, volume and variables: it stores each setting in **one** environment, which allows a different image in staging and in production;
   - `terraform-community-providers/railway` for custom domains only: it is the only one that returns the DNS records to create (CNAME target and ownership-proof TXT).
5. **GoDaddy DNS through API v3, via `Mastercard/restapi`.** No GoDaddy provider speaks API v3 with a `Bearer` token; a generic REST provider is therefore plugged into `https://api.godaddy.com/v3/domains`. GoDaddy refuses a CNAME (alias to another name) on the root `@` and has no `ALIAS` type: `gitfacet.com` without a subdomain cannot point to Railway. The `dns` module refuses a CNAME on `@`; the production plan stops there as long as this point is not settled (issue #25). Subdomains (`git`, `staging`, `git-staging`, `demo`) are not affected.
6. **Clerk as the hosted identity provider.** Clerk proves who the user is through the OIDC protocol (sign-in standard that issues a signed identity token). The CLI's OAuth client, `gfct-<env>`, is **public** (without a secret, since it is installed on workstations) and created by `clerk_oauth_application`. This provider sends neither the list of callback addresses nor the PKCE requirement (protection against theft of the sign-in code): [`infra/scripts/clerk-oauth-app-ensure.sh`](../../infra/scripts/clerk-oauth-app-ensure.sh) sets them afterwards (`pkce_required: true`, `redirect_uris: ["http://127.0.0.1/callback"]`), reads the client back and fails if either differs. The Clerk test instance serves the demo and staging; production will have its own instance.
7. **SaaS: two Railway services and Postgres** (decision D6 of the SaaS plan). `gateway` (image `dist/Dockerfile.saas`, volume `/cache/josh`, `git.gitfacet.com`) and `web` (image `web/Dockerfile`, `gitfacet.com`), plus a managed Postgres database. The gateway **never** has access to Postgres nor to the GitHub App private key: it asks `web` for a GitHub token limited to one repository over the private network (`POST /api/internal/repo-token`, shared secret `INTERNAL_API_SECRET`). `DATABASE_URL` is only given to `web`. Staging and production are two Railway environments of the same project `gitfacet-saas`, each with its own secrets and its own GitHub App.
8. **Open source demo migrated to `gitfacet-oss-demo`** (`https://demo.gitfacet.com`), described by `infra/envs/oss-demo`. It serves the repository `gitfacet/e2e-tenant-a` (variable `demo_github_repo`). The demo's GitHub token is not managed by OpenTofu (set once by hand, kept). The demo refuses to start without `OIDC_ORG_ID` or `ORG_DOMAIN` ([ADR-009](ADR-009-securite-durcissement-et-saas-pool.md), SEC-02).
9. **Deterministic test repositories in the GitHub organization `gitfacet`.** `gitfacet/git-acl-cd-e2e` for the end-to-end test of the OSS image, `gitfacet/e2e-tenant-a` and `gitfacet/e2e-tenant-b` for the two-tenant SaaS test. Each run puts them back into a known state through a forced push, under a lock, with a final reset even on failure.
10. **Delivery pipelines.**
    - OSS image: `ci → cd-dist → cd-e2e-live → cd-demo`. GitHub does not chain more than three workflows through `workflow_run` (trigger at the end of another workflow): the post-deployment check (`tests/e2e/smoke-deployed.sh`) is therefore a step of `cd-demo`. The deployment only happens if the test against the real GitHub succeeded.
    - SaaS: `cd-saas` builds the images, pushes them to the private GHCR registry, then deploys through `tofu apply` with the **exact digest** of each image (`…@sha256:…`, an identifier that never changes for a given content). The same gateway digest validated in staging is promoted to production. Rolling back = re-applying the previous digests. Switch: nothing happens as long as the repository variable `SAAS_CD_ENABLED` is not `true`.
    - `infra-ci`: formatting, validation, `trivy config`, dry run against fake Railway/GoDaddy/Clerk, then plan of each root on every pull request.

## Consequences

- The `RAILWAY_TOKEN`, `RAILWAY_SERVICE_ID`, `RAILWAY_ENVIRONMENT_ID` secrets become useless after the migration; `cd-demo` keeps a fallback on them as long as they exist. The old `gitfacet-demo` project is deleted following the list in the infrastructure plan (§4.4).
- `lachieh/railway` has only one published version: exact version, versioned lock file, plan on every pull request.
- Railway does not prevent two simultaneous applies: the state lock and the workflow concurrency groups make up for it.
- The web production on `gitfacet.com` remains blocked by issue #25; production activation (production Clerk instance, `GHCR_PULL_TOKEN`, GitHub App, `SAAS_CD_ENABLED`, deletion of the old `gitfacet-demo` project) is tracked in issue #27.
- A DNS cache duration of at least 600 s at GoDaddy: a DNS fix takes up to 10 minutes to become visible.

## Rejected alternatives

- **Existing GoDaddy provider (`CruGlobal/godaddy`)**: API v1 and key/secret pair, not API v3 with a token.
- **A single Railway provider**: one does not return the DNS records, the other applies a service's settings to all environments.
- **Encrypted OpenTofu state**: adds a secret to manage without reducing exposure as long as the database stays in the `Git Facet` space.
- **A single SaaS service** (issue #13): the GitHub App private key and the database would be in the process exposed to Git clients.
- **Site image shared between environments**: Next.js freezes the Clerk public key at build time; the site is built once per environment, the gateway only once.

## References

- [`infra-iac-cicd-blueprint.md`](../design/infra-iac-cicd-blueprint.md), [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.6, [`wave2-reconciliation.md`](../design/wave2-reconciliation.md)
- [`infra/README.md`](../../infra/README.md), [`infra/envs/oss-demo/main.tf`](../../infra/envs/oss-demo/main.tf)
- Workflows: [`cd-dist.yml`](../../.github/workflows/cd-dist.yml), [`cd-e2e-live.yml`](../../.github/workflows/cd-e2e-live.yml), [`cd-demo.yml`](../../.github/workflows/cd-demo.yml), [`cd-saas.yml`](../../.github/workflows/cd-saas.yml), [`infra-ci.yml`](../../.github/workflows/infra-ci.yml)
- Issues #13, #25, #27


**2026-12-22 note.** The OSS demo is frozen on its last deployed image. It is no longer deployed or planned by CI pending the separate decommissioning procedure documented in `infra/README.md` section 5.1.
