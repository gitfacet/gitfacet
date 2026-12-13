# Deploying git-acl on Railway

The demo runs the image of the standalone distributable folder `dist/release/` in all-in-one
mode: a single container runs the gateway and its one-worker `JoshPool`. The image is published only to the private registry image
`ghcr.io/gitfacet/gitfacet-gateway-oss`; no public image is published.

3-stage CI/CD pipeline:

1. **CI (`.github/workflows/ci.yml`)**: runs Rust tests (`server/`, `cli/`), E2E harnesses
   (`phase0`, `idp`, `e2e-core`), verification assembly via `dist/assemble.sh`, `docker build`,
   and container smoke test, without publishing or deploying anything.
2. **CD stage 1 (`.github/workflows/cd-dist.yml`)**: after `ci` passes on `main`, assembles the
   standalone distributable directory (isolated `server/`, `Dockerfile`, `entrypoint.sh`,
   `railway.toml`, `versions.env`, `docker-compose.yml`, `git-acl.example.env`,
   `DIST_MANIFEST.txt`), verifies its Docker build, publishes the `dist-release` artifact, and
   syncs `dist/release/` on `main` (simulating the private release repository).
3. **CD stage 2 (`.github/workflows/cd-railway.yml`)**: after `cd-e2e-live` succeeds on `main`
   (or manually via `workflow_dispatch`), builds the image of **only** that standalone folder,
   pushes it to `ghcr.io/gitfacet/gitfacet-gateway-oss`, checks that an anonymous pull is
   refused (`infra/scripts/ghcr-assert-private.sh`), then runs
   `tofu apply -var gateway_image=<image by digest>` on `infra/envs/oss-demo`. OpenTofu waits for
   the Railway deployment to answer `/ready` and fails the job otherwise.

## 1. The demo service

The demo's project, service, variables, domain and DNS are declared in `infra/envs/oss-demo`
(OpenTofu): nothing is set by hand in Railway. The service takes its source from the image above,
pulled with the registry credentials `GHCR_PULL_USERNAME` (repository variable) and
`GHCR_PULL_TOKEN` (secret), with the `/ready` healthcheck (60 s timeout, restart on failure).

To run `dist/release/` on your own Railway service instead, `dist/release/railway.toml` builds
`Dockerfile` with the same healthcheck.

## 2. Service variables

| Variable | Required | Role |
|---|---|---|
| `IDENTITY_PROVIDER` | yes | `oidc`. (`dev` accepts anyone without verification: never use in production.) |
| `OIDC_ISSUER` | yes | https URL of the identity provider, e.g. `https://accounts.google.com`. |
| `OIDC_AUDIENCES` | yes (or `OIDC_CLI_CLIENT_ID`) | Comma-separated list of accepted token audiences (`aud` claim). |
| `OIDC_CLI_CLIENT_ID` | no | OAuth client ID for the `gfct` CLI; automatically added to `OIDC_AUDIENCES`. |
| `ORG_DOMAIN` | one of the two | Allowed email domain (required with Google). |
| `OIDC_ORG_ID` | one of the two | Clerk: only accept tokens for this organization. Without `ORG_DOMAIN` or `OIDC_ORG_ID`, the gateway refuses to start. |
| `PUBLIC_URL` | yes | Public URL of the gateway (e.g. `https://git-acl.up.railway.app`), advertised to the CLI. |
| `GITHUB_REPO` or `GITACL_REPO` | yes | Protected repository, `owner/repo` (a full GitHub URL is also accepted). |
| `GITHUB_TOKEN` or `GITACL_UPSTREAM_TOKEN` | yes if private repo or push | Service token on that repository with read access (and `contents: write` to allow `git push` upstream). Demo: from the `DEMO_GITHUB_TOKEN` secret; while that secret is absent, the value set in Railway is kept. |
| `JOSH_REMOTE` | no | josh-proxy upstream, default `https://github.com`. |

Fine-tuning (rarely needed): `GITACL_BRANCH` (rules branch, default `main`),
`JOSH_POOL_CACHE_DIR` (managed josh cache, default `/tmp/josh-data`),
`JOSH_POOL_MAX_WORKERS` (managed worker count, default `1`),
`RUST_LOG` (log level, default `info`), limits `GITACL_MAX_PUSH_BYTES`,
`GITACL_MAX_CONCURRENT_PUSHES`, `GITACL_PUSHES_PER_MINUTE`, `GITACL_GIT_TIMEOUT_SECS`,
`GITACL_DRAIN_SECS`, `GITACL_PUSH_KEEPALIVE_SECS` (keepalive during a long push, default 5 s). Full list in `server/README.md`.

Stopping and redeploying: on SIGTERM the gateway stops accepting connections, lets the requests
in flight finish for at most `GITACL_DRAIN_SECS` (default 30 s), then stops the managed josh
workers before exiting. Railway's delay before a forced stop (`drainingSeconds` in `railway.toml`,
"Draining seconds" in the service settings) must be at least `GITACL_DRAIN_SECS` plus a few
seconds: the template sets 40. With Docker, use `docker stop -t 40` or `stop_grace_period: 40s`.

Disk: josh-proxy's cache (`/tmp/josh-data`) and gateway state (`/tmp/git-acl`) are ephemeral;
they rebuild at startup. If you mount a Railway volume to keep the cache, it must be writable
by user `git` (UID 2001).

## Image hardening

- Numeric `git` user (UID 2001), no setuid binaries, Alpine packages upgraded at build time;
  `/healthz` and `/ready` respond without authentication and with no-store caching.
- managed josh-proxy workers are only contacted over `127.0.0.1`; only the gateway port is exposed.
- With `docker compose` (`dist/docker-compose.yml`): read-only root filesystem, noexec in-memory
  `/tmp`, all Linux capabilities dropped, `no-new-privileges`, process and memory limits. For a
  large repository, mount a named volume on `/tmp/josh-data`.
- The `dist-release` artifact includes `DIST_SHA256SUMS`; `cd-railway` verifies every checksum
  before building the image and never re-assembles anything.

## 3. Healthcheck: `/ready` rather than `/healthz`

- **`/ready`** (configured in `railway.toml`) returns 200 only when the gateway can actually
  serve: josh-proxy reachable and verified hardened, identity provider keys loaded. Otherwise
  503. Railway waits for this 200 (up to 60 s) before routing traffic to the new deployment;
  the old one stays live until the new one is ready.
- **`/healthz`** only means "the process is alive", even if josh-proxy or the identity provider
  is unavailable. It fits a liveness probe, which Railway does not run: its probe only gates
  rollout readiness, hence `/ready`.

If either the gateway or josh-proxy exits, the container exits with an error and Railway
restarts it (`ON_FAILURE`, Railway's default of 10 retries).

## 4. GitHub Actions secrets and variables

| Name | Kind | Role |
|---|---|---|
| `RAILWAY_API_TOKEN` | secret | "Git Facet" workspace token, read by OpenTofu (and the state database). |
| `GHCR_PULL_USERNAME`, `GHCR_PULL_TOKEN` | variable, secret | Account and classic `read:packages` token Railway uses to pull the private image. |
| `DEMO_GITHUB_TOKEN` | secret (optional) | The demo gateway's `GITHUB_TOKEN`. Absent: the value set in Railway is kept as is. |
| `CLOUDFLARE_API_TOKEN`, `CLERK_SECRET_KEY`, `DEMO_*` | secrets, variables | Same as the `apply-oss-demo` job of `infra-ci.yml` (`infra/README.md`). |

The `build` job (pushes the image, needs `packages: write`) targets the GitHub `production`
environment; the `deploy` job (`tofu apply`) targets none, so it reads the repository-level Clerk
key of the demo, like `infra-ci`.

## 5. Manual deployment

- **Rebuild and publish `dist/release/`**: Actions -> `cd-dist` -> Run workflow (from `main` only).
- **Deploy `dist/release/` to Railway**: Actions -> `cd-railway` -> Run workflow, from `main`
  only.
- **Go back to an earlier image**: `infra-ci` keeps the image recorded in the state; revert the
  change on `main` and let the chain deploy again.
