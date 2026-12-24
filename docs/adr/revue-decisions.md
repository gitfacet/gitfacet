# Decision review — GitFacet (ADR-001 to ADR-013)

Status as of **December 16, 2026**. This is the coherence audit for issue #48. It compares the accepted records with the current repository and separates implemented facts from decisions that still need a person. The canonical private repository is [`gitfacet/gitfacet`](https://github.com/gitfacet/gitfacet). Historical ADR files are intentionally left unchanged.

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
| [ADR-013](ADR-013-strict-member-directory.md) | Confirmed. An authenticated OIDC identity absent from `.org/users.yaml` receives 403 even when a permission grants `@all`. `ORG_DOMAIN` and `OIDC_ORG_ID` are provider filters, not membership controls. The canonical identity specification now uses the one-hour V1 token ceiling and documents directory-removal revocation. |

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
| #26 | **Open, non-blocking** | SEC-02 is closed by ADR-013. O2 is implemented as Clerk `org:admin` only. O1 is represented by the directory's stable (`iss`, `sub`) binding and the current email-local-part default. Commit author binding (SEC-26) is settled by Q-67. | Choose the long-term proof for `/api/internal/repo-token` (SEC-07), and retain or replace the Josh base image (SEC-18). |
| #27 | **Open, production activation** | The isolated Railway workspace, `gitfacet-oss-demo`, demo domain, staging plans and `ci → cd-dist → cd-e2e-live → cd-demo` chain have been exercised. | Create and verify production Clerk, create the production GitHub App, provide `GHCR_PULL_TOKEN`, enable the production switch and reviewer gate, then retire the legacy `gitfacet-demo` resources. |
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

## 5. Settled V1 product and operational decisions

The following decisions are the canonical V1 scope. They supersede exploratory wording in older proposals while leaving historical ADR files unchanged.

| Decision | V1 position |
|---|---|
| Q-03 | The gateway is the configured Git remote. Direct upstream GitHub access or a second remote is a customer responsibility and bypasses the gateway guarantee. |
| Q-10, Q-59 | Product priority is SaaS-first and multi-tenant. OVRSEA migration is deferred. |
| Q-18 | Issue #86 uses the declared load envelope of at most 2 GiB packed repository data, 200,000 files, 200 identities, 500 grants, 100 simultaneous clients and 6 pushes per minute per repository. Outside the envelope the service remains best effort with an alert, while resource shortages return 503. |
| Q-19 | Pre-production must test GitHub App installation, callback proof validation and long-lived token renewal before production activation. The test plan records the live payload and the revoke or suspend paths. |
| Q-22 | A leaked upstream secret is rotated with standard GitHub revocation and replacement practice. GitFacet does not invent a separate rotation protocol. |
| Q-23, Q-32, Q-39 | GitHub history and signed commits are authoritative. GPG/SSH signature verification and historical GDPR author scrubbing are outside V1. |
| Q-26 | Git LFS is unsupported in V1. LFS endpoints return 404 and pointer files are ordinary Git files. |
| Q-27 | Service-account and user JWTs have a one-hour V1 ceiling. Removing a directory entry revokes access on the next request. Revoking a database client secret deletes its database row, and each token exchange queries the current database store, so future exchanges fail. |
| Q-31 | An upstream emergency merge commit is treated as a mixed commit and is filtered by visible paths. |
| Q-40 | Governance remains in `.permissions` and `.org/` Git files. V1 has no in-product approval-workflow layer. |
| Q-41, Q-50 | Read and operator audit logs and indirect side-channel leakage follow the GitHub baseline. V1 does not promise elimination of response-size or timing side channels. |
| Q-44 | The roadmap is Josh view-diff CI, a minimal deployable image and targeted security audits. |
| Q-45 | GitHub Free CI is non-blocking for now. Required product checks remain the blocking gate. |
| Q-49 | Keep a note for the weekly-cap reviewer key and its operational owner. Never rotate, print or expose a secret value in documentation or logs. |
| Q-52 | Pre-existing symlinks, submodules and unsafe filenames in upstream history are outside gateway scope. Newly pushed content remains subject to push checks. |
| Q-54 | Filtered commit SHAs are view-specific and may differ across identities or views. |
| Q-55 | Moving a file into a closed folder and later moving it back does not restore the pre-closure history. The later grant starts a new visible period. |
| Q-56 | Service accounts do not use the MCP connector in V1. Autonomous agents clone, fetch and push through Git and `gfct`. |
| Q-62 | Losing access revokes file history across Git-tracked renames and moves. The physical limit is a disjoint delete followed by a later recreate, which Git cannot prove is the same file. |
| Q-63 | Neutral commit messages may remain visible when the commit also changes a visible path. V1 makes no promise that a hidden folder name can never occur in a historical message. |
| Q-64 | Closing an `@all` folder rewrites the history for every affected reader. Clients must re-fetch or re-clone, and local cleanup remains the client's responsibility. |
| Q-67 | The gateway rewrites the Git `author` and `committer` of every pushed commit with the authenticated identity (directory name and verified email), keeping the dates, the message and the encoding. Commits that are already upstream keep their author. The same rule applies to the `tagger` of a pushed annotated tag ([ADR-031](ADR-031-filtered-git-tags.md)). Commits the gateway writes for the web app carry the same identity, and a request that names an author is refused. The gateway log also records the authenticated person of each branch push, tag push, merge and web commit (`gitfacet::audit`), as defence in depth; retention and immutability come from the operator's log sink. |
| Q-68 | An onboarding commit is written before the directory lists its author. Its author and committer are the only directory entry that this commit adds, accepted only when that entry is bound to the authenticated issuer and subject, with the verified email. A fixed-repository deployment that creates an empty directory without a signed-in person records `gitfacet[bot]`, a name no directory can hold. Any other write needs a listed person. |

### Operational roadmap and staging gates

SaaS-first delivery keeps the multi-tenant gateway, the pre-production GitHub App checks and the declared load envelope ahead of an OVRSEA migration. The Josh view-diff CI, minimal image and targeted audit work are the next V1 hardening items. GitHub Free CI may continue as an advisory signal while the blocking checks remain available. The weekly-cap reviewer key is referenced only as an owned operational note, with no secret value stored here.

## 6. Ready-to-post summary for issue #48

**Confirmed or closed**

- ADR-001 through ADR-005, ADR-007 through ADR-009, ADR-011 through ADR-013 have matching implementation in the current source tree, with the bounded gaps listed above.
- The modular crates, strict push validation, required `.org/users.yaml`, closed member allowlist, SaaS `JoshPool`, Railway/OpenTofu deployment and hardened CI are present.
- `gfct auth login` (PKCE and RFC 8628 device flow), `whoami`, `logout`, RFC 9728 discovery and the credential helper are implemented on `main` (#128).
- ADR-010 is no longer merely planned. The public repository and export/sync/public workflows exist, and the latest public publish workflow run succeeded.
- Issue #25 is closed through Cloudflare. O2, O3, V3 and V4 are closed. SEC-02 is closed by ADR-013.

**Still requires a human decision or live proof**

- #26 must settle SEC-07 and SEC-18.
- #27 must complete production Clerk and GitHub App setup, GHCR pull credentials, reviewer protection, the production enablement switch and legacy-resource cleanup.
- #68 must wire `JoshPool(max_workers=1)` into the OSS single-tenant image.
- O4 and O5 remain accepted operational risks. V1, V2 and V5 need staging evidence.
- Issue #14 needs Antoine's target and sizing decision, plus a code change that accepts Google service-account identities while preserving the Workspace-domain check for human accounts. The current `identity-oidc` code would reject a `*.gserviceaccount.com` email when `ORG_DOMAIN` is set, so the Google deployment must remain gated until that behavior is implemented and tested.
