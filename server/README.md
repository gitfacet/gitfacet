# git-acl server

This directory contains the Git Smart HTTP gateway and the native materialized-facet engine. The
engine keeps a complete upstream mirror in `main.git` and caller-specific projections in
`facets.git`. Rules are evaluated at the upstream commit being served, then the projection is
published before its ref is advertised.

```text
git client -> git-acl-gateway -> native FacetEngine -> local Git objects
                                      |
                                      +-> configured upstream repository
```

| Crate | Role |
|---|---|
| `crates/acl` | Permission parsing, identity resolution, native facet periods, and push policy. |
| `crates/core` | Shared types, policy interfaces, rule cache, safe Git execution, and secret handling. |
| `crates/facet-engine` | Native `main.git` and `facets.git` storage, projection, freshness, and revocation fences. |
| `crates/gateway` | HTTP routing, protocol validation, read streaming, and controlled pushes. |
| `modules/*` | Tenant, identity, and upstream adapters. |

## Local run

The gateway reads the upstream directly. A local bare repository can be selected with the
`upstream-local-git` feature and `GITACL_UPSTREAM_URL=file:///path/to/repository.git`.

```bash
IDENTITY_PROVIDER=dev \
GITACL_REPO=owner/repository \
GITACL_UPSTREAM_URL=file:///tmp/upstream.git \
GITACL_CACHE_DIR=/tmp/git-acl-cache \
GITACL_STATE_DIR=/tmp/git-acl-state \
cargo run -p git-acl-gateway --no-default-features \
  --features tenant-single,identity-dev,upstream-local-git
```

The development identity uses the HTTP Basic username. It is intended for loopback testing only.
OIDC deployments use the `identity-oidc` feature and the OIDC variables documented by that module.

## Configuration

| Variable | Default | Role |
|---|---|---|
| `GITACL_REPO` | `GITHUB_REPO` | Repository served by the single-tenant adapter. |
| `GITACL_UPSTREAM_URL` | `https://github.com` | Upstream base URL used by the native policy store. |
| `GITACL_CACHE_DIR` | `GITACL_STATE_DIR` | Native cache root containing `<tenant>/<repo>/{main.git,facets.git}`. |
| `GITACL_STATE_DIR` | `$TMPDIR/git-acl` | Private state for push workspaces and upload staging. |
| `GITACL_LISTEN` | `0.0.0.0:8080` | Listen address. |
| `GITACL_BRANCH` | `main` | Default branch. |
| `GITACL_MAX_FILE_BYTES` | `104857600` | Maximum pushed file size. |
| `GITACL_MAX_PUSH_BYTES` | `268435456` | Maximum received push size. |
| `GITACL_MAX_CONCURRENT_PUSHES` | `8` | Concurrent pushes per repository. |
| `GITACL_MAX_TAGS` | `5000` | Maximum tags per repository. Above it no tag is served (branches still are) and none can be created. |
| `GITACL_MAX_CONNECTIONS` | `256` | Concurrent HTTP requests, excluding health probes. |
| `GITACL_GIT_TIMEOUT_SECS` | `120` | Maximum Git subprocess duration. |
| `GITACL_UPSTREAM_TIMEOUT_SECS` | `60` | Upstream read timeout. |
| `GITACL_PUSH_KEEPALIVE_SECS` | `5` | Push side-band keepalive interval. Set to `0` to disable. |
| `GITACL_DRAIN_SECS` | `30` | Graceful shutdown deadline. |
| `IDENTITY_PROVIDER` | `oidc` | `dev` or `oidc`. |

All responses use `Cache-Control: no-store, private` and `Vary: Authorization`.

## Read security

The gateway speaks upload-pack protocol v0 and advertises only validated materialized tips. It
rejects protocol v2 and the three SHA-1-in-want capabilities. A requested object must be either a
current visible tip or a recently announced tip whose branch and permissions are unchanged.
Historical or cross-identity objects are refused with `403`. Mixed-filter requests are served from
an isolated staging repository whose refs contain only the validated wants. Staging, reader guards,
and subprocesses remain alive until streaming ends.

## Push contract

Pushes are validated against the caller's native view. The gateway preserves hidden subtrees while
replaying visible changes, enforces write policy and size limits, and performs one direct upstream
`--force-with-lease` write. It reads the resulting upstream tip back within bounded ancestry and
publishes the updated facet while the repository push lock is still held. Permission changes arm a
revocation fence before the lock is released. A view that differs from the pushed commit is accepted
with the fixed `VIEW_DIFFERS` warning. The author and committer of pushed commits are replaced by the
authenticated identity, and so is the tagger of a pushed annotated tag; when that changes a commit or a
tag, the client gets a warning with the recorded name and email.

## Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The hermetic integration tests are in `crates/gateway/tests/push_native_tests.rs`. The optional
`tests/e2e.sh` script targets a configured upstream and requires the corresponding credentials.
