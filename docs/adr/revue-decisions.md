# Decision review — GitFacet (ADR-001 to ADR-013)

Status as of **December 13, 2026**. This is the coherence audit for issue #48. It compares the accepted records with the current repository and separates implemented facts from decisions that still need a person. The canonical private repository is [`gitfacet/gitfacet`](https://github.com/gitfacet/gitfacet). Historical ADR files are intentionally left unchanged.

## 1. Decisions and implementation status

### 1.1 Permissions and push control

| Record | Current finding |
|---|---|
| [ADR-001](ADR-001-modele-acl.md) | Confirmed. `server/crates/acl` has strict push-time validation for folder-only permissions, removed keys, built-in `@all`, reserved `.org/` names and the required version-2 directory. The parser retains compatibility reads for legacy states. |
| [ADR-002](ADR-002-controle-push.md) | Confirmed in the gateway. `server/crates/gateway/src/push.rs` performs all-or-nothing validation and replay, keeps refusal paths opaque, preserves hidden subfolders on visible deletion and enforces a single linear `main` branch. The old sentence in ADR-002 saying that pushes are not built yet is historical text. |
| [ADR-006](ADR-006-revue-pr1.md) | Points 1 to 4, 7 and 8 are implemented. Point 5's local-part-only identity decision is superseded by the required directory and strict membership in ADR-012 and ADR-013. Point 6 is implemented as separate `gateway` and `web` services. |

### 1.2 Modular gateway and identity

| Record | Current finding |
|---|---|
| [ADR-003](ADR-003-architecture-modulaire.md) | Confirmed. `server/crates/core`, `server/modules/*` and the generic `Gateway` wiring are present. |
| [ADR-005](ADR-005-authentification-duale.md) | Confirmed. OIDC, dev safeguards, RFC 9728 discovery, PKCE & RFC 8628 device-flow `gfct auth login`, `whoami`, `logout` and the credential helper are implemented on `main`. |
| [ADR-011](ADR-011-annuaire-identites-oidc.md) | Its optional-directory and no-directory branches are superseded. The current code returns issuer, subject and verified email, then resolves through the required directory. |
| [ADR-012](ADR-012-annuaire-obligatoire-super-admins.md) | Confirmed. `.org/users.yaml` version 2 is required, `admin: true` supplies super-admins, `.org/admins.yaml` grants nothing, and invalid or deleted directories are refused. |
| [ADR-013](ADR-013-strict-member-directory.md) | Confirmed. An authenticated OIDC identity absent from `.org/users.yaml` receives 403 even when a permission grants `@all`. `ORG_DOMAIN` and `OIDC_ORG_ID` are provider filters, not membership controls. (`openspec/specs/identite/spec.md` still needs a follow-up sync for the pre-ADR-013 `@all` fallback and `OIDC_MAX_LIFETIME_SECS` default wording.) |

### 1.3 Deployment and security

| Record | Current finding |
|---|---|
| [ADR-004](ADR-004-packaging-docker-railway.md) | Confirmed for the private Railway image and separate E2E path. The open-source publication exception is active through ADR-010. |
| [ADR-007](ADR-007-pipeline-multi-locataire.md) | Confirmed for SaaS. `tenant-saas`, `JoshPool` and `gitfacet-saas` are wired in `server/crates/saas`. The OSS single-tenant binary still uses `StaticJosh`, so issue #68 remains open for `JoshPool(max_workers=1)`. |
| [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md) | The OpenTofu roots, Railway project separation, Clerk modules, Cloudflare DNS modules, image-digest deployment and staging/production CD jobs are present. The accepted record's GoDaddy details are historical and are superseded by the current Cloudflare declarations. |
| [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) | Confirmed for the implemented hardening, CI gates and SaaS pool. Code and tests show 64 rotating slots, `--require-auth`, secret-free josh environments, non-root SaaS startup through `su-exec`, bounded pushes and protected internal routes. |
| [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md) | The implementation exists. `dist/assemble-public.sh`, `tests/ci/verify-public-export.sh`, `tests/ci/verify-public-sync.sh`, `.github/workflows/cd-public-pr.yml` and `cd-public-verify.yml` are present. The public repository [`gitfacet/gitfacet-server`](https://github.com/gitfacet/gitfacet-server) contains `ci.yml` and `publish.yml`; its latest publish run on December 13 succeeded. Human verification is still needed for the public release environment secret, registry visibility and an active `main` ruleset. The old ADR references to `eltonio450/git-acl` describe the historical source repository and are not live links to use today. |

## 2. Issues and human actions

| Issue | Status at the audit date | Confirmed or completed | Still requires a human |
|---|---|---|---|
| #25 | **Closed** | Cloudflare DNS and the current web edge solve the apex and `www.gitfacet.com` routing. The former GoDaddy CNAME limitation no longer blocks production. | None for the decision itself. Verify the live certificate and redirect after any production cutover. |
| #26 | **Open, non-blocking** | SEC-02 is closed by ADR-013. O2 is implemented as Clerk `org:admin` only. O1 is represented by the directory's stable (`iss`, `sub`) binding and the current email-local-part default. | Choose the long-term proof for `/api/internal/repo-token` (SEC-07), retain or replace the Josh base image (SEC-18), and decide whether to bind commit author/committer to the authenticated identity or a `Pushed-By` trailer (SEC-26). |
| #27 | **Open, production activation** | The isolated Railway workspace, `gitfacet-oss-demo`, demo domain, staging plans and `ci → cd-dist → cd-e2e-live → cd-railway` chain have been exercised. | Create and verify production Clerk, create the production GitHub App, provide `GHCR_PULL_TOKEN`, enable the production switch and reviewer gate, then retire the legacy `gitfacet-demo` resources. |
| #14 | **Open, design delivered here** | This document defines the Google Workspace deployment and E2E runbook. | Antoine must select the target, confirm the image and sizing, and approve the service-account implementation gate before any `infra/**` or workflow code is written. |
| #68 | **Open** | `JoshPool` and `JOSH_POOL_MAX_WORKERS` exist and are used by SaaS. | Wire the OSS single-tenant binary to the pool with max workers 1 and run the core, security, endurance and live E2E suites. |

## 3. SaaS plan points O1 to O5

| Point | Finding |
|---|---|
| O1 | Closed for access-control identity by ADR-013. Rules use readable names, while authorization is bound to (`iss`, `sub`) in `.org/users.yaml`; the current OIDC default derives the initial name from the verified email local part. A different display-name policy would be a product change, not an unresolved security invariant. |
| O2 | Closed in code and tests. Repository connection and mutation routes require Clerk `org:admin`. |
| O3 | Closed. `dist/release/` contains the SaaS crates and modules, while the public export excludes them. |
| O4 | Remains an accepted version-1 risk. The pool rotates ports and uses `--require-auth`, but Railway private-network reachability is not a separate network boundary. |
| O5 | Remains open. The pool cleans disk by thresholds and idle policy, but there is no verified GitHub App uninstall hook that erases a workspace cache immediately. |

## 4. Verification items V1 to V5

| Point | Finding |
|---|---|
| V1 | The GitHub App membership call and fallback permission are implemented in the web control-plane code and tests. A real staging App response still needs to be recorded. |
| V2 | The install callback validates signed state and the installation/account proofs. The exact live callback payload should still be captured once for staging. |
| V3 | Closed. The forwarded-header check was removed because Next.js supplies the header; the constant-time shared-secret check remains. |
| V4 | Closed. The SaaS image installs `su-exec`, hands the volume to UID 2001 and runs the binary as the `git` user. |
| V5 | Not closed for staging. A local endurance note observed zero mirror pack files over 45 tours, but that is not a production endurance measurement. Record the pack count, disk thresholds and recovery behavior in staging. |

## 5. Ready-to-post summary for issue #48

**Confirmed or closed**

- ADR-001 through ADR-005, ADR-007 through ADR-009, ADR-011 through ADR-013 have matching implementation in the current source tree, with the bounded gaps listed above.
- The modular crates, strict push validation, required `.org/users.yaml`, closed member allowlist, SaaS `JoshPool`, Railway/OpenTofu deployment and hardened CI are present.
- `gfct auth login` (PKCE and RFC 8628 device flow), `whoami`, `logout`, RFC 9728 discovery and the credential helper are implemented on `main` (#128).
- ADR-010 is no longer merely planned. The public repository and export/sync/public workflows exist, and the latest public publish workflow run succeeded.
- Issue #25 is closed through Cloudflare. O2, O3, V3 and V4 are closed. SEC-02 is closed by ADR-013.

**Still requires a human decision or live proof**

- #26 must settle SEC-07, SEC-18 and SEC-26.
- #27 must complete production Clerk and GitHub App setup, GHCR pull credentials, reviewer protection, the production enablement switch and legacy-resource cleanup.
- #68 must wire `JoshPool(max_workers=1)` into the OSS single-tenant image.
- O4 and O5 remain accepted operational risks. V1, V2 and V5 need staging evidence.
- Issue #14 needs Antoine's target and sizing decision, plus a code change that accepts Google service-account identities while preserving the Workspace-domain check for human accounts. The current `identity-oidc` code would reject a `*.gserviceaccount.com` email when `ORG_DOMAIN` is set, so the Google deployment must remain gated until that behavior is implemented and tested.
