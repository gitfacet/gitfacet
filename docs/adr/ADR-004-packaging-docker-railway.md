# ADR-004 — Private Docker image, Railway deployment, separate E2E suite

**Status:** accepted, December 9, 2026. Replaces the "a serverless container on Cloud Run or Fly" assumption of [`docs/archive/architecture.md`](../archive/architecture.md). Point 2 superseded for the open source image by [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md); Railway project and demo pipeline detailed by [ADR-008](ADR-008-infra-iac-railway-godaddy-clerk.md).

## Context

The gateway must run next to hardened josh-proxy, in front of the company's GitHub repository, with a real company sign-in (OIDC). The E2E suite, on the other hand, must stay hermetic: no real OIDC, no GitHub, no secret. The project is private: no image must be published publicly.

## Decision

1. **A generic image, assembled from `dist/Dockerfile` via `dist/assemble.sh`**: gateway built in release mode and pinned, hardened josh-proxy (`uploadpack.allow*SHA1InWant=false`). The same image is used everywhere; only the configuration changes.
2. **Private image only (no public registry).** The CD workflow prepares a self-contained distributable folder (`dist/release/`, containing only the isolated `server/` source code and the Docker/Railway files, simulating the future private publishing repository), then Railway builds this private image directly.
3. **Railway for the real deployment**: `IDENTITY_PROVIDER=oidc` with the real OIDC application (`OIDC_ISSUER`, `OIDC_AUDIENCES`, `OIDC_CLI_CLIENT_ID`… and `ORG_DOMAIN` depending on the provider), in front of the real GitHub repository (`GITACL_REPO`, `GITACL_UPSTREAM_TOKEN`). Secrets are host variables, never in the repository. The deployment waits for `/ready` to answer 200.
4. **Separate E2E suite**: `IDENTITY_PROVIDER=dev` in front of a local Git repository in a container, built from `tests/e2e/passerelle.Dockerfile`; no secret, no access to Railway or GitHub.
5. **3-stage CI/CD pipeline** (`.github/workflows/`):
   - **`ci.yml`**: checks the Rust tests (`server/`, `cli/`), the E2E suites (`phase0`, `idp`, `e2e-core`), the `dist/assemble.sh` assembly and the Docker build + smoke test on every PR and push to `main`, without publishing;
   - **`cd-dist.yml`**: after `ci` succeeds on `main`, assembles and publishes the self-contained `dist/release/` folder (and the `dist-release` artifact) after the Docker build is validated;
   - **`cd-demo.yml`**: after `cd-dist` succeeds on `main`, deploys only `dist/release/` to Railway (`railway up --ci --path-as-root ... dist/release`).

## Consequences

- A Railway instance must never run in `dev`: the gateway already refuses to start in `dev` if an `OIDC_*` or `ORG_DOMAIN` variable is present ([ADR-005](ADR-005-authentification-duale.md)).
- The contents of `dist/` and `.github/` are maintained separately from the documentation; their expected behavior is in [`image-deployable`](../../openspec/specs/image-deployable/spec.md) and [`banc-e2e`](../../openspec/specs/banc-e2e/spec.md).

## Rejected alternatives

- **Public image** (Docker Hub, public GitHub registry): would expose a private project.
- **E2E suite on the Railway instance**: would depend on the network and on secrets, not reproducible.
- **Cloud Run or Fly without disk**: costly cold start for josh (repository cache), not measured outside a local workstation.


**2026-12-22 note.** The generated `dist/release` tree and the `cd-dist`/`cd-demo` chain were removed. `cd-e2e-live` assembles an ephemeral directory, tests one image, and the SaaS workflow remains the delivery path.
