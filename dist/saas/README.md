# SaaS Image `gitfacet-saas`

Multi-tenant Git gateway for GitFacet SaaS: a single instance serves repositories across
multiple Clerk organizations. For each request, it asks the `web` control plane which
workspace owns the repository, whether the user is a member, and which GitHub token to use.
It spawns one `josh-proxy` per active workspace (the "josh pool"), each with its own on-disk
cache.

| File | Role |
|---|---|
| `../Dockerfile.saas` | image (build context: repository root) |
| `entrypoint.sh` | prepares the volume as root, then runs the gateway as user `git` |
| `railway.toml` | Railway configuration for the `gateway` service |
| `gitfacet-saas.example.env` | variable template, no secrets |

## 1. Railway topology

One Railway project per environment (staging, production), each with its own GitHub App and
its own secrets.

| Service | Built from | Public domain | Storage | Healthcheck |
|---|---|---|---|---|
| `gateway` | `dist/Dockerfile.saas` | `git.gitfacet.com` (staging: `git-staging.gitfacet.com`) | volume mounted at `/cache` (`/cache/josh` + `/cache/reference`) | `/ready` |
| `web` | `web/Dockerfile` | `gitfacet.com` (staging: `staging.gitfacet.com`) | none | `/api/health` |
| Postgres | Railway-managed | none | managed | — |

- `gateway` calls `web` over private networking: `http://web.railway.internal:3000`. `web` must
  listen on `::` (Railway private networking uses IPv6).
- `gateway` stays at **one instance**: a Railway volume cannot be shared.
- `DATABASE_URL` is given only to `web`. `INTERNAL_API_SECRET` is given to both services with
  the same value.
- Railway service config for `gateway`: config file path `dist/saas/railway.toml`, root directory
  = repository root.
- SaaS continuous deployment workflows are tracked under issue #13.

## 2. Startup and permissions

1. The container starts as root.
2. `entrypoint.sh` creates `/cache/josh`, `/cache/reference`, and `/tmp/git-acl` if needed and chowns them to user
   `git` (UID/GID 2001) if not already owned by `git`: a fresh Railway volume is owned by root.
   Only the volume root is chowned. When upgrading an existing volume previously mounted at
   `/cache/josh` to the `/cache` mount, `entrypoint.sh` moves legacy top-level workspace cache
   directories into `/cache/josh` on startup before dropping privileges.
3. It drops root via `su-exec` (a small utility installed in the image, since the josh image has
   no tool that can switch users) and execs `tini`, which runs `gitfacet-saas`. `tini` stays
   PID 1 and reaps orphaned `git` processes left behind by stopped `josh-proxy` instances. No
   process remains root.

Started directly with `--user 2001:2001`, the script launches the gateway without setup. The
container runs with `--cap-drop=ALL` plus only `CHOWN`, `SETUID`, and `SETGID` (needed for
steps 2 and 3).

## 3. Environment variables

Full template: `gitfacet-saas.example.env`. Any missing required variable stops startup with a
message naming the variable, never printing any secret.

### Identity (GitFacet web app)

| Variable | Default | Role |
|---|---|---|
| `IDENTITY_PROVIDER` | `oidc` | only `oidc` is accepted. `dev` exits with "module not included in this image: identity-dev" |
| `OIDC_ISSUER` | required | the web app's `/api/auth`, https |
| `OIDC_CLI_CLIENT_ID`, `OIDC_AUDIENCES` | at least one required | accepted token audiences |
| `GITFACET_TOKEN_ENDPOINT` | unset | the web app's `/api/oauth/token`, https. Advertised to `gfct` for service accounts; unset, client credentials are not offered |
| `OIDC_ORG_ID` | **empty** | must stay empty in SaaS: the gateway refuses to start otherwise |
| `OIDC_USER_CLAIM`, `OIDC_MAX_LIFETIME_SECS` | `email`, 3600 | same as the OSS image (`dist/railway/README.md`) |
| `PUBLIC_URL` | required | public URL of the gateway |

### Control plane `web`

| Variable | Default | Rule |
|---|---|---|
| `GITFACET_CONTROL_URL` | required | origin only (no path). https required, except `.railway.internal`, loopback, or `GITFACET_CONTROL_ALLOW_HTTP=1` |
| `INTERNAL_API_SECRET` | required | at least 32 characters, no whitespace; same value as `web` |
| `GITFACET_CONTROL_TIMEOUT_MS` | 3000 | 1 to 60,000; single retry on network error |
| `GITFACET_MEMBERSHIP_TTL_SECS` | 60 | 1 to 300: maximum delay before member removal takes effect |
| `GITFACET_TOKEN_TTL_SECS` | 2700 | 60 to 2700: maximum lifetime of a GitHub token in memory (never on disk) |

### Josh pool

| Variable | Image default | Role |
|---|---|---|
| `JOSH_POOL_MAX_WORKERS` | 4 | maximum concurrent `josh-proxy` processes (1 to 64) |
| `JOSH_POOL_CACHE_DIR` | `/cache/josh` | one subdirectory per workspace |
| `GITACL_REFERENCE_DIR` | `/cache/reference` | private bare reference repository per tenant and repository |
| `GITACL_REFERENCE_PORT` | `18001` | loopback-only read-only Git service used by the managed JoshPool (`0` for tests) |
| `JOSH_POOL_IDLE_SECS` | 600 | idle time before stopping a `josh-proxy` (directory remains) |
| `JOSH_POOL_BASE_PORT` | 18000 | recommended start of the 64-port local range for `josh-proxy`; keeping it below 32768 avoids overlap with Linux's usual ephemeral range and self-connects in the readiness probe. The ephemeral range is an operating-system setting. |
| `JOSH_POOL_DISK_HIGH_PCT`, `_LOW_PCT`, `_CRITICAL_PCT` | 80, 60, 95 | evict oldest caches between high and low thresholds; above critical, refuse new workspaces |
| `JOSH_POOL_SPAWN_TIMEOUT_SECS`, `_ACQUIRE_TIMEOUT_SECS`, `_STOP_GRACE_SECS` | 30, 20, 10 | spawn, slot-wait, and shutdown timeouts |
| `JOSH_REMOTE` | `https://github.com` | upstream for `josh-proxy` |
| `GITACL_REPACK_SOFT_PACKS`, `GITACL_REPACK_HARD_PACKS` | 20, 28 | pack maintenance thresholds for each josh cache |

## 4. Operations

- **Health.** `/healthz`: process responds. `/ready`: identity ready, `web` responds on
  `/api/health`, pool ready (writable cache, executable `josh-proxy`, disk below critical
  threshold). No `josh-proxy` needs to be running.
- **Log alerts** (`ALERT` lines): shared secret rejected by `web` (401), disk at critical
  threshold, no free port for `josh-proxy`.
- **Revocation.** Member removed, repo disabled, GitHub installation suspended: reflected
  within `GITFACET_MEMBERSHIP_TTL_SECS` at most (60 s default).
- **Volume loss.** No functional impact: the first clone of each workspace rebuilds its cache.
- **Known risk.** `josh-proxy` listens on all container interfaces: other services in the same
  Railway project can reach its ports over private networking (open point O4 in the master plan).

## 5. Verification

| Command | Role |
|---|---|
| `docker build -f dist/Dockerfile.saas -t gitfacet-saas:test .` | build |
| `bash tests/e2e/run-multitenant-e2e.sh` | hermetic harness: isolation between two orgs (M01 to M12) |
| `bash tests/e2e/run-saas-live-smoke.sh` | check a deployed instance (`GITFACET_LIVE_URL`, `GITFACET_LIVE_TOKEN_A`, `GITFACET_LIVE_TOKEN_B`); without them: `SKIP` |
