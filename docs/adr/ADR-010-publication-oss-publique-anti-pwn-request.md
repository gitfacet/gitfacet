# ADR-010 — Open source publishing in `gitfacet/gitfacet-server`, protected against booby-trapped pull requests

**Status:** accepted, December 10, 2026. **Implementation planned: `gitfacet/gitfacet-server` publishing pipeline.** Nothing is built yet: neither the public repository, nor `cd-public-pr.yml`, nor `verify-public-sync.sh`. Replaces point 2 of [ADR-004](ADR-004-packaging-docker-railway.md) ("private image only, no public registry") for the open source image; the SaaS images stay private.

## Context

The gateway core and the `gfct` CLI must become open source (issue #12), while the `eltonio450/git-acl` repository also contains the SaaS, the infrastructure and the security audit. Opening this repository as is would publish the SaaS code and the audit findings.

A public repository receives pull requests from anyone. Finding `SEC-01` ([`audit-findings.md`](../security/audit-findings.md)) showed how a request coming from a fork of the repository can get its code executed with write rights and then deploy to production: this is a so-called *pwn request* attack (booby-trapped pull request). The `pull_request_target` and `workflow_run` triggers are the usual cause, because they run with the secrets and rights of the target repository.

## Decision

1. **A new public repository, `gitfacet/gitfacet-server`, under the MIT license.** It only receives the open source core (the `git-acl-gateway` gateway, its OSS modules, `dist/Dockerfile` and its assembly) and the `gfct` CLI. **Strictly excluded**: `tenant-saas`, `josh-pool`, `crates/saas`, `dist/Dockerfile.saas`, `dist/saas/`, `web/`, `infra/`, `docs/security/`. The `eltonio450/git-acl` repository stays private and remains the source.
2. **Synchronization through a pull request, human merge required.** A workflow of the private repository, `cd-public-pr.yml`, prepares the open source tree and opens a pull request on the public repository. Its token has **no** write right on `.github/workflows/**` of the public repository: the public workflows only change through a human modification. `main` is protected on the public repository; a person reviews and merges each synchronization.
3. **Public check workflow, `ci.yml`.** Triggered only by `pull_request` and `push`. `permissions: contents: read`. No secret, no `environment:`. Never `pull_request_target` nor `workflow_run`. An external pull request can therefore neither read nor write anything other than the result of its own tests.
4. **Public publishing workflow, `publish.yml`.** Triggered only by a `push` on `main` or on a `v*.*.*` version tag, hence never by a pull request. The publishing job runs in the protected GitHub environment `release`, the only one holding `DOCKERHUB_TOKEN`. Rights: `packages: write` (image `ghcr.io/gitfacet/gitfacet-server` on the GitHub registry), `id-token: write` and `attestations: write` (SLSA provenance attestations: signed proof of which commit and which workflow produced the image). The image is also published on Docker Hub.
5. **Alignment check, on the private repository side.** `verify-public-sync.sh` runs at the end of the delivery pipeline and at regular intervals. It checks that the public repository and the images published on GHCR and Docker Hub match the latest open source code of the private repository, and fails otherwise.

## Consequences

- The split into modules ([ADR-003](ADR-003-architecture-modulaire.md), [ADR-007](ADR-007-pipeline-multi-locataire.md)) makes the extraction possible: the OSS binary already embeds neither `tenant-saas` nor `josh-pool` (checked in CI). The exclusion list must stay aligned with the file tree; a forgotten exclusion would publish SaaS code, hence the human review and the alignment check.
- Point O3 of the SaaS plan ("are the SaaS modules shipped in `dist/release/`?") remains open for the private distributable folder, but it is settled for the public repository: no.
- The test fixtures (test RSA keys flagged by `SEC-28`) go to the public repository: they must stay declared as exceptions of the secret detectors.
- Still to do by Antoine before the first publication: create the public repository, protect its `main` branch, create the `release` environment and the Docker Hub token, provide a synchronization token without rights on the public workflows.

## Rejected alternatives

- **Make `eltonio450/git-acl` public**: would publish the SaaS, the infrastructure and the audit, and would expose `cd-dist`, `cd-railway` and `cd-saas` (triggered by `workflow_run`, carrying secrets) to external pull requests.
- **Push directly to `main` of the public repository from the private repository**: a token able to write to `main` could also modify the public workflows; no human review before publication.
- **`pull_request_target` to give feedback to contributors** (comments, labels): it runs with the target repository's secrets on code provided by a stranger.
- **Publishing secrets at the repository level**: readable by any workflow; the `release` environment limits them to the sole publishing job on `main` or a tag.

## References

- [ADR-004](ADR-004-packaging-docker-railway.md), [ADR-009](ADR-009-securite-durcissement-et-saas-pool.md) (`SEC-01`)
- [`threat-model.md`](../security/threat-model.md) §4.3 (build pipeline)
- [`saas-multitenant-blueprint.md`](../design/saas-multitenant-blueprint.md) §6 (O3)
- Issue #12
