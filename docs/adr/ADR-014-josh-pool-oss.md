# ADR-014 — JoshPool in the OSS image

**Status:** accepted, December 13, 2026. Option A approved by Antoine. This record amends
ADR-007 and ADR-010 without rewriting their accepted historical text.

## Context

The single-tenant OSS image previously started one `josh-proxy` from `dist/entrypoint.sh` and
used `StaticJosh` in the gateway. The `JoshPool` module already provides process lifecycle,
hardening, pack maintenance, cache management, and clean shutdown. Keeping two launch paths made
the image and the SaaS implementation behave differently and left the public export unable to
reuse the tested lifecycle code.

## Decision

The OSS gateway selects `JoshPool` when `GITACL_JOSH_URL` is unset. Its default
`JOSH_POOL_MAX_WORKERS=1` preserves single-tenant behavior. `GITACL_JOSH_URL` explicitly selects
`StaticJosh` for composed deployments and external-josh test suites. The gateway calls the
runtime shutdown hook after draining requests.

The all-in-one entrypoint creates a UID 2001-owned cache, sets `JOSH_POOL_CACHE_DIR` and the
single-worker default, then replaces itself with `git-acl-gateway`. `dist/Dockerfile` keeps the
non-root user and writable `/tmp/josh-data` path. The composed mode remains unchanged.

`server/modules/josh-pool` is part of the public OSS allowlist. `server/crates/saas` and
`server/modules/tenant-saas` remain private and are rejected by assembly and export checks.

## Consequences

The OSS image has one lifecycle implementation and the same shutdown behavior as the multi-process
runtime. The cache uses workspace directories even though the OSS resolver exposes one workspace.
Operators can still run a separate josh by setting `GITACL_JOSH_URL`.

## Rejected alternatives

- Keep launching josh in the shell and maintain a second process supervisor.
- Export the SaaS resolver or SaaS binary together with the generic pool.

## References

- [ADR-007](ADR-007-pipeline-multi-locataire.md)
- [ADR-010](ADR-010-publication-oss-publique-anti-pwn-request.md)
- [saas-multitenant-blueprint.md §3.7](../design/saas-multitenant-blueprint.md#37-integration-step-after-merging-packages-a-and-b)
