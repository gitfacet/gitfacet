## Why

The GitFacet SaaS must serve several Clerk organizations from a single gateway, without any organization being able to read another's repository or guess its existence. The OSS image only serves a fixed repository, with a single josh-proxy launched by `entrypoint.sh`. The master plan (`docs/design/saas-multitenant-blueprint.md`, §3 and §5) and batch B of `docs/design/opus-work-packages.md` (§4) set the target: a tenant resolver backed by the `web` control plane, a pool of josh-proxy instances (one per active workspace) and a dedicated image.

## What Changes

- **`tenant-saas` module** (`ClerkSaasResolver`, name `saas`): for each request, calls `web` (`POST /api/internal/repo-token`, interface I4) to know which workspace the repository belongs to, whether the person is a member and with which GitHub token to read it. Two in-memory caches (memberships 60 s / 10 s, tokens 45 min at most), a single network call for simultaneous requests, `"refresh": true` after an upstream refusal. No token on disk or in the log.
- **`josh-pool` module** (`JoshPool`, name `pool`): one `josh-proxy` per active workspace, at most `JOSH_POOL_MAX_WORKERS`, each in its own process group and its own cache folder; stop on inactivity (folder kept), takeover of the least recently used, disk cleanup by thresholds, pack maintenance through `PackMaintenance`.
- **`gitfacet-saas` binary**: wires `ClerkSaasResolver`, `Oidc` (multi-organization, `OIDC_ORG_ID` refused), `JoshPolicy` and `JoshPool`. `identity-dev` only through a Cargo feature, for the test suite.
- **`dist/Dockerfile.saas` image** and **`dist/saas/`**: starts as root to prepare the `/cache/josh` volume, drops privileges through `su-exec`, `tini` as process no. 1 with UID 2001; Railway template (`gateway` + `web` + Postgres).
- **Test suites**: `tests/e2e/run-multitenant-e2e.sh` (hermetic, scenarios M01 to M12) and `tests/e2e/run-saas-live-smoke.sh` (deployed instance, `SKIP` without variables).

## Capabilities

### New Capabilities

- `pool-josh`: pool of josh-proxy per workspace (plan §3.2).
- `locataires-saas`: resolution of repositories by the control plane, caches, isolation and answers (plan §3.1, §3.3, table of §2.4).

### Modified Capabilities

- `image-deployable`: "No durable state" and "Unprivileged process" remain true for the OSS image; the SaaS image has a cache volume and starts as root just long enough to prepare it.

## Impact

- Code: `server/modules/tenant-saas`, `server/modules/josh-pool`, `server/crates/saas`; no change in `gitacl-core`, the gateway, the OSS modules, `Cargo.toml` or `Cargo.lock`.
- Image: new `gitfacet-saas` image; the OSS image is unchanged.
- Operations: new variables (`GITFACET_*`, `INTERNAL_API_SECRET`, `JOSH_POOL_*`), a Railway volume on `/cache/josh`, `gateway` service with a single instance.
- Continuous integration: the `e2e-multitenant` job runs `bash tests/e2e/run-multitenant-e2e.sh`.
