# Deploying git-acl on Railway

Railway builds and runs the standalone distributable folder `dist/release/` in all-in-one
mode: a single container holds hardened josh-proxy (listening locally on port 18000) and the
gateway, listening on Railway's `PORT`. No public image is published.

3-stage CI/CD pipeline:

1. **CI (`.github/workflows/ci.yml`)**: runs Rust tests (`server/`, `cli/`), E2E harnesses
   (`phase0`, `idp`, `e2e-core`), verification assembly via `dist/assemble.sh`, `docker build`,
   and container smoke test, without publishing or deploying anything.
2. **CD stage 1 (`.github/workflows/cd-dist.yml`)**: after `ci` passes on `main`, assembles the
   standalone distributable directory (isolated `server/`, `Dockerfile`, `entrypoint.sh`,
   `railway.toml`, `versions.env`, `docker-compose.yml`, `git-acl.example.env`,
   `DIST_MANIFEST.txt`), verifies its Docker build, publishes the `dist-release` artifact, and
   syncs `dist/release/` on `main` (simulating the private release repository).
3. **CD stage 2 (`.github/workflows/cd-railway.yml`)**: after `cd-dist` succeeds on `main`
   (or manually via `workflow_dispatch`), deploys **only** that standalone folder to Railway
   via `railway up --ci --path-as-root ... dist/release`.

## 1. Create the service

1. New Railway service attached to the project, with `dockerfilePath = "Dockerfile"` (at the
   root of the standalone `dist/release/` folder; no external registry credentials required).
2. **Healthcheck**: `/ready` (60 s timeout, `restartPolicyType = "ON_FAILURE"`), already set
   in `dist/release/railway.toml` generated from `dist/railway/railway.toml`.
3. Expose the service on a public domain (Settings -> Networking); Railway provides `PORT`.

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
| `GITHUB_TOKEN` or `GITACL_UPSTREAM_TOKEN` | yes if private repo or push | Service token on that repository with read access (and `contents: write` to allow `git push` upstream). |
| `JOSH_REMOTE` | no | josh-proxy upstream, default `https://github.com`. |

Fine-tuning (rarely needed): `GITACL_BRANCH` (rules branch, default `main`),
`JOSH_INTERNAL_PORT` (local josh port, default 18000, must differ from `PORT`),
`RUST_LOG` (log level, default `info`), limits `GITACL_MAX_PUSH_BYTES`,
`GITACL_MAX_CONCURRENT_PUSHES`, `GITACL_PUSHES_PER_MINUTE`, `GITACL_GIT_TIMEOUT_SECS`,
`GITACL_DRAIN_SECS`. Full list in `server/README.md`.

Stopping and redeploying: on SIGTERM the gateway stops accepting connections, lets the requests
in flight finish for at most `GITACL_DRAIN_SECS` (default 30 s), exits, and only then is
josh-proxy stopped. Railway's delay before a forced stop (`drainingSeconds` in `railway.toml`,
"Draining seconds" in the service settings) must be at least `GITACL_DRAIN_SECS` plus a few
seconds: the template sets 40. With Docker, use `docker stop -t 40` or `stop_grace_period: 40s`.

Disk: josh-proxy's cache (`/tmp/josh-data`) and gateway state (`/tmp/git-acl`) are ephemeral;
they rebuild at startup. If you mount a Railway volume to keep the cache, it must be writable
by user `git` (UID 2001).

## Image hardening

- Numeric `git` user (UID 2001), no setuid binaries, Alpine packages upgraded at build time;
  `/healthz` and `/ready` respond without authentication and with no-store caching.
- josh-proxy is only contacted over `127.0.0.1`; only the gateway port is exposed.
- With `docker compose` (`dist/docker-compose.yml`): read-only root filesystem, noexec in-memory
  `/tmp`, all Linux capabilities dropped, `no-new-privileges`, process and memory limits. For a
  large repository, mount a named volume on `/tmp/josh-data`.
- The `dist-release` artifact includes `DIST_SHA256SUMS`; `cd-railway` verifies every checksum
  before deploying and never re-assembles anything.

## 3. Healthcheck: `/ready` rather than `/healthz`

- **`/ready`** (configured in `railway.toml`) returns 200 only when the gateway can actually
  serve: josh-proxy reachable and verified hardened, identity provider keys loaded. Otherwise
  503. Railway waits for this 200 (up to 60 s) before routing traffic to the new deployment;
  the old one stays live until the new one is ready.
- **`/healthz`** only means "the process is alive", even if josh-proxy or the identity provider
  is unavailable. It fits a liveness probe, which Railway does not run: its probe only gates
  rollout readiness, hence `/ready`.

If either the gateway or josh-proxy exits, the container exits with an error and Railway
restarts it (`ON_FAILURE`, 10 retries).

## 4. GitHub Actions secrets

Create in the repository (Settings -> Secrets and variables -> Actions):

| Secret | Used by | Role |
|---|---|---|
| `RAILWAY_API_TOKEN` | `cd-railway.yml` | Workspace token: IDs are resolved by name (`RAILWAY_PROJECT_NAME` variable, default `gitfacet-oss-demo`). Takes precedence over the next three. |
| `RAILWAY_TOKEN` | `cd-railway.yml` | Railway Project Token (used by `railway up --ci`). |
| `RAILWAY_SERVICE_ID` | `cd-railway.yml` | Service ID (Service Settings, or `Ctrl/Cmd+K` -> "Copy Service ID"). |
| `RAILWAY_ENVIRONMENT_ID` | `cd-railway.yml` | Environment ID (e.g. `production`). |

Secrets live in the GitHub `production` environment (the `deploy` job targets it, so manual
approval can be required). Without `RAILWAY_API_TOKEN` or the other three, `cd-railway.yml`
prints a notice and exits successfully without deploying.

## 5. Manual deployment

- **Rebuild and publish `dist/release/`**: Actions -> `cd-dist` -> Run workflow (from `main` only).
- **Deploy `dist/release/` to Railway**: Actions -> `cd-railway` -> Run workflow, from `main`
  only (with an optional deployment `message`).
