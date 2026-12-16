# Cross-workstream reconciliation — Wave 2A (`Wave 2A`)

This document is authoritative **in addition to** the three Wave 1 plans ([`docs/security/remediation-plan.md`](../security/remediation-plan.md), [`docs/design/saas-multitenant-blueprint.md`](saas-multitenant-blueprint.md), [`docs/design/opus-work-packages.md`](opus-work-packages.md), [`docs/design/infra-iac-cicd-blueprint.md`](infra-iac-cicd-blueprint.md) and [`docs/design/opus-infra-package.md`](opus-infra-package.md)) wherever two plans showed a minor divergence or an ownership overlap.

## 1. The 4 alignment trade-offs

1. **`infra/github-app/manifest.json` (Fable-Infra × Fable-Sec × Fable-Arch)**:
   - `"request_oauth_on_install": true` (so that GitHub returns an OAuth `code` at installation, essential for the anti-hijacking proof `GET /user/installations` required by `SEC-09 §7.1` and `saas-multitenant-blueprint.md §4.3.4`).
   - `"default_events": ["repository"]` (to receive renames, transfers, deletions and switches to public of a repository; `installation` and `installation_repositories` remain implicit on GitHub).
   - This file is locked; no Wave 2A worker modifies it.

2. **Web Docker image & Postgres migration runner (Fable-Arch × Fable-Infra)**:
   - `web/Dockerfile`, `web/.dockerignore`, `web/db/migrate.mjs` and `web/railway.toml` belong to **`opus-web-saas-v1`** (`web/**`).
   - `opus-infra-iac-v1` **does not create** `infra/docker/web.Dockerfile` nor `infra/scripts/migrate.sh`. `.github/workflows/cd-saas.yml` builds the web image from `web/Dockerfile` (context `web/`).

3. **Pinning and safety of GitHub Actions workflows (Fable-Sec Batch A × Fable-Infra)**:
   - Every workflow created or modified (`ci.yml`, `cd-dist.yml`, `cd-railway.yml`, `cd-e2e-live.yml`, `infra-ci.yml`, `cd-saas.yml`) MUST:
     - pin each `uses:` to an **exact 40-hexadecimal-character commit digest** verified with `gh api repos/<owner>/<action>/commits/<tag> --jq .sha`, never a floating tag;
     - set `persist-credentials: false` on `actions/checkout` (except the isolated job without repository scripts that pushes to `main` or the lock);
     - enforce `github.event.workflow_run.event == 'push'` and `github.event.workflow_run.head_repository.full_name == github.repository` on every privileged `workflow_run`.

4. **Fail-closed OIDC authentication in OSS while preparing `gitfacet-saas` (`SEC-02`)**:
   - `OidcConfig` stays **strictly closed by default**: when reading the environment (`ProviderConfig::from_env` / `OidcConfig::from_env`), the simultaneous absence of `ORG_DOMAIN` and `OIDC_ORG_ID` fails at startup, unless `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1` is explicitly set (E2E suite use).
   - In preparation for the modular split and multi-tenancy (`Wave 2B/2C`), the OIDC configuration structure internally exposes a programmatic field `allow_multi_org: bool` initialized to `false` (never read from the environment in OSS), which only the SaaS binary will set when the membership check is delegated to `web` via `/api/internal/repo-token`.

---

## 2. Strict file partition — Wave 2A (4 `Opus 5.5 Medium` workers in parallel)

| Worker | Owned scope (exclusive) | Coordination notes |
|---|---|---|
| **`opus-web-saas-v1`** | `web/**`, `openspec/changes/saas-web-github-app/**` | Includes `pg`, `web/db/migrate.mjs`, `0002_github_installations.sql` (E6 constraints), `lib/server/github-token.ts` scoped to a single repository, anti-hijack OAuth/webhooks (`§7` + `§4.3`), hardened `/api/internal/repo-token` (E1 SHA-256 `timingSafeEqual` >= 32 chars, E2 4 KiB + JSON), CSP/HSTS (E4), fail-closed `proxy.ts` (E3), repositories UI + `gfct` commands, `web/Dockerfile`. |
| **`opus-cli-live-e2e-v1`** | `cli/**`, `tests/e2e/oidc/mock-idp.py`, `tests/e2e/live/**`, `tests/e2e/run-cd-live-github.sh`, `.github/workflows/cd-e2e-live.yml` | Applies all of `remediation-plan.md §5 (Batch D)` + `opus-infra-package.md §6 (Sub-batch C)`. The first sign-in prompt (D11) never blocks when standard input is not a TTY (`!io::stdin().is_terminal()` or `--yes`) so that `run-oidc-e2e.sh` stays green without modification. 40-char SHA pinning on `cd-e2e-live.yml`. |
| **`opus-infra-iac-v1`** | `infra/**` *(without modifying `infra/github-app/manifest.json`)*, `.github/workflows/infra-ci.yml`, `.github/workflows/cd-saas.yml`, `tests/e2e/smoke-deployed.sh`, `tests/e2e/run-saas-tenants.sh`, `.gitignore` | Applies `opus-infra-package.md` (`Sub-batches A, B (infra/envs/oss-demo), D, E (IaC workflows & GitHub App)`), **except** `web.Dockerfile`/`migrate.sh` (delegated to `web/`) and without modifying `ci.yml`, `cd-railway.yml`, nor `verify-dist-and-workflows.sh` (reserved to `opus-sec-server-v1`). The `oss-demo` Terraform profile does not set `OIDC_MAX_LIFETIME_SECS`, `oidc_org_id`, or `org_domain`; its dry-run contract asserts that those variables remain absent. 40-char SHA pinning on `infra-ci.yml` and `cd-saas.yml`. |
| **`opus-sec-server-v1`** | `server/**`, `dist/**` *(excluding `dist/release/**`)*, `.dockerignore`, `.github/workflows/{ci.yml,cd-dist.yml,cd-railway.yml}`, `.github/{dependabot.yml,CODEOWNERS}`, `deny.toml`, `.trivyignore`, `tests/e2e/run-security.sh`, `tests/e2e/security/**`, `tests/e2e/run-oidc-e2e.sh`, `tests/e2e/compose.yaml`, `tests/e2e/proxy-cases/**`, `tests/ci/verify-dist-and-workflows.sh`, `docs/security/audit-findings.md` | Applies the full `remediation-plan.md` (Batches A, B1–B5, C, F). Follows the convention: new code in `limits.rs`, `gitcmd.rs`, `secret.rs`. Updates `cd-railway.yml` (A2 + migration to the `Git Facet` workspace `infra/scripts/railway-ids.sh` + `RAILWAY_TOKEN` fallback if defined). Proves by TDD that `T-PUSH-01` fails before the fix and passes after. |

*Sequencing: as soon as `opus-sec-server-v1` is merged into `main`, Wave 2B (`Opus-Core`: `#22/#16/#23/#17`) then Wave 2C (`Opus-Pool`: `#15` `JoshPool` + `tenant-saas`) start cleanly without any conflict on `server/` or `.github/workflows/`.*
