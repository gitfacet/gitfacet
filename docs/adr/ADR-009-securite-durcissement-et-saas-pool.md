# ADR-009 — Security: hardening from the audit and the SaaS josh pool

**Status:** accepted, December 10, 2026. Implemented by PRs #29, #31, #32 (hardening) and #45 (`JoshPool`, `gitfacet-saas` image). The trade-offs remaining after the audit are tracked in issue #26.

## Context

The security audit of December 9, 2026 (commit `e22268e`) raised **28 findings**, `SEC-01` to `SEC-28`: 2 critical, 8 high, 14 medium, 4 low ([`audit-findings.md`](../security/audit-findings.md)). The two critical ones made it possible to take over production through a pull request coming from a fork of the repository (`SEC-01`) and to impersonate anyone (`SEC-02`). The SaaS adds a risk of its own: several customer organizations on the same gateway, with one josh process per organization ([`threat-model.md`](../security/threat-model.md) §4.2).

This record captures the substantive decisions; the details of the fixes are in [`remediation-plan.md`](../security/remediation-plan.md).

## Decision

### Delivery pipeline

1. **`SEC-01` — read/write separation and `workflow_run` guards.** `cd-dist` is split into two jobs: `package` (read-only, runs `dist/assemble.sh`, publishes the artifact) and `publish` (write, only downloads the artifact and commits, runs no repository script). Every workflow launched by `workflow_run` (trigger at the end of another workflow) checks that the originating run comes from a push to `main` **of this repository** (`head_repository.full_name == github.repository`): a pull request coming from a fork can no longer trigger anything privileged. `persist-credentials: false` on every `actions/checkout` (the token is not left in the `git` configuration).
2. **`SEC-06` — everything is pinned.** Each GitHub action is referenced by the full digest of its commit (40 characters), the Railway CLI is an official binary verified by digest; Dependabot proposes the updates.
3. **`SEC-23` — deployment in a protected GitHub environment** (`production`, `main` branch only).

### Identity

4. **`SEC-02` — OIDC closed by default.** Without `ORG_DOMAIN` (allowed address domain) or `OIDC_ORG_ID` (allowed Clerk organization), the gateway refuses to start in `oidc` mode. Only exception read from the environment: `OIDC_ALLOW_ANY_VERIFIED_EMAIL=1`, reserved for test suites. In SaaS, the binary sets `allow_multi_org: true` programmatically (never read from the environment): the membership check is delegated to `web`, which redoes it on every token request.
5. **`SEC-08` — one-hour tokens.** The maximum accepted lifetime of an identity token is one hour (`OIDC_MAX_LIFETIME_SECS=3600`) in the production and staging profiles, in line with [ADR-005](ADR-005-authentification-duale.md). The OIDC E2E fixture in `tests/e2e/run-oidc-e2e.sh` and the `identity-oidc` unit tests explicitly override this setting to `OIDC_MAX_LIFETIME_SECS=86400` to exercise 24-hour test tokens. That test-only override does not change the production or staging ceiling. The `nbf` field ("not valid before") is checked (`SEC-22`).
6. **`SEC-27` — hardened `gfct` CLI.** Configuration folder in `0700`, files in `0600`, opening without following symbolic links (`O_NOFOLLOW`), file lock (`flock`) during a renewal, PKCE S256 (protection against theft of the sign-in code), check of `iss` and `exp`, HTTPS enforced, confirmation of the issuer on the first sign-in to a new host when the terminal is interactive.

### Gateway

7. **`SEC-03` — a push cannot graft a hidden object.** The check is done in a first temporary repository (`Work`) that only contains the person's view and the pushed objects; the unfiltered upstream is only fetched into a **second** repository, which borrows the objects of the first one. `git index-pack --strict` checks the pushed objects; every object referenced by the new commit must be present in the first repository (`rev-list --objects --missing=print`), and each object to replay is re-checked there before the replay: a tree pointing to a hidden file absent from the pack is refused. Proven by `T-PUSH-01/02`, red before the fix, green after.
8. **`SEC-04`, `SEC-05`, `SEC-12` — availability.** Push body read as a stream and decompressed with a cap (bounded gzip), permissions computed before reading the body, default maximum size 256 MiB, number of simultaneous pushes and of connections bounded, pushes-per-minute limit, timeouts on every network call and every `git`, `/ready` cached for 5 s on success.
9. **`SEC-21`, `SEC-25` — isolated `git`.** All `git` commands go through a single function (`git_command`, in `server/crates/core/src/gitcmd.rs`): environment cleared, redirects and `file`/`ext` protocols forbidden, token never as an argument nor in logs or error messages, addresses never copied with their credentials.

### `web` control plane and GitHub App

10. **`SEC-07` — protected internal route.** `POST /api/internal/repo-token` compares the SHA-256 digest of the received secret with that of the expected secret, in constant time (`timingSafeEqual`); a secret shorter than 32 characters disables the route; a second secret (`INTERNAL_API_SECRET_PREVIOUS`) allows rotation without downtime. Unknown repository, disabled repository or non-member person give the same answer, at the same cost.
11. **`SEC-09` — no installation hijacking.** Linking a GitHub App installation requires two proofs: administrator of the Clerk organization **and** owner or administrator of the GitHub account, checked through `GET /user/installations` with the user's token. Never a link from a single address parameter nor from a webhook. To get this token at installation time, the App manifest sets `request_oauth_on_install: true` and subscribes to `repository` (trade-off from [`wave2-reconciliation.md`](../design/wave2-reconciliation.md), which replaces choices C7 and §8 of the infrastructure plan). Installation tokens are limited to **a single repository**, valid for 1 h at most, kept in memory only.
12. **`SEC-10` — isolation between tenants.** Every cache key starts with the workspace; one josh process and one cache folder per workspace.

### Blocking CI gates

13. Every pull request and every push to `main` go through, without `continue-on-error`: `trivy` (Docker and `infra/` configuration, image, secrets in layers), `zizmor` and `actionlint` (workflow analysis), `cargo-audit` and `cargo-deny` (vulnerabilities, licenses, sources of Rust dependencies), `npm audit`, inventory of components in CycloneDX format (SBOM), and the attack suite `tests/e2e/run-security.sh` (75 scenarios). Every exception is dated, justified and limited to one path.

### SaaS josh pool (`JoshPool`, issue #15)

14. **Port rotation over 64 slots.** josh-proxy does not enable address reuse (`SO_REUSEADDR`): a released port stays unusable for about a minute. Each launch takes the next free port in a range of 64 starting at `JOSH_POOL_BASE_PORT`.
15. **`--require-auth` on each josh.** Without it, josh relays an anonymous request to the upstream with its own credentials. The option mitigates point O4 (josh ports reachable by the other services of the Railway project) without removing it.
16. **No process as root.** The `joshproject/josh-proxy` image has no tool to switch user (point V4): the SaaS image installs `su-exec`. The container starts as root just long enough to give the `/cache/josh` volume to the `git` user (UID 2001), then replaces itself with `su-exec 2001:2001 tini -- gitfacet-saas`. `tini`, process no. 1 without privileges, reaps orphan `git` processes. The `trivy` rule `DS-0002` ("the image does not declare a non-root user") is ignored **only** for `dist/Dockerfile.saas`, with justification and review date, in [`.trivyignore.yaml`](../../.trivyignore.yaml).

## Consequences

- The stricter defaults (mandatory domain or organization, 1 h token, mandatory `PUBLIC_URL`, 256 MiB) require setting the Railway variables before every deployment: the demo receives them from OpenTofu ([ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md)).
- An anonymous client receives `401` (and no longer `404`) on a repository that is not served ([ADR-007](ADR-007-pipeline-multi-locataire.md)).
- The revocation delay for a member in SaaS is at most 60 s (membership cache of the gateway).
- Accepted risks for version 1: josh ports reachable by the Railway private network (O4, mitigated by `--require-auth`); a single `gateway` instance (volume not shareable).
- Still to settle in issue #26 (safe defaults already in place): format of identities in SaaS (O1, [ADR-006](ADR-006-revue-pr1.md) point 5), signed internal request or token issuance inside the gateway (`SEC-07`, target), link between commit author and identity (`SEC-26`), who can connect repositories (O2), minimal image (`SEC-18`).

## Rejected alternatives

- **Fix `cd-dist` while keeping a single job with write access**: the repository script would still run next to the write token.
- **Accept any email verified by the issuer**: any account from the same issuer becomes `etienne` (`SEC-02`).
- **Keep a fixed port per slot**: `Busy` for a minute after each slot reuse.
- **Global `trivy` exception on `DS-0002`**: would hide a regression of the OSS image, which already runs without root.
- **Not checking both rights when linking the GitHub App**: a mere administrator of one repository would capture repositories added later to the installation.

## References

- [`threat-model.md`](../security/threat-model.md), [`audit-findings.md`](../security/audit-findings.md), [`remediation-plan.md`](../security/remediation-plan.md)
- [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §3.1–3.2 and §4.3–4.5, [`wave2-reconciliation.md`](../design/wave2-reconciliation.md)
- Implementation deltas: [`saas-josh-pool/design.md`](../../openspec/changes/archive/2026-12-14-saas-josh-pool/design.md), [`saas-web-github-app/design.md`](../../openspec/changes/saas-web-github-app/design.md), [`passe2-coeur-modulaire/design.md`](../../openspec/changes/passe2-coeur-modulaire/design.md)
- [`ci.yml`](../../.github/workflows/ci.yml), [`cd-dist.yml`](../../.github/workflows/cd-dist.yml), [`dist/Dockerfile.saas`](../../dist/Dockerfile.saas)
- Issues #15, #26


**2026-12-22 note.** The `cd-dist` write workflow was removed. Live E2E now follows `ci` directly with read-only permissions and a verified marker artifact.
