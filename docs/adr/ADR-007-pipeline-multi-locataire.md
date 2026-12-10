# ADR-007 — Multi-tenant processing pipeline

**Status:** accepted, December 10, 2026. Implemented by batch A of pass 2 (OSS image); batch B plugs `tenant-saas` and `JoshPool` into it without changing the pipeline.

## Context

[ADR-003](ADR-003-architecture-modulaire.md) set up a core and pluggable modules. To serve several organizations from the same gateway (GitFacet SaaS), we also need to fix **the order** of the decisions of a request, and what the gateway reveals at each step: a client must never learn that a repository exists if they are not entitled to it. Several josh-proxy instances (one per workspace) must also be maintainable without getting in each other's way. Detailed plan: `docs/design/saas-multitenant-blueprint.md`, §2.4 and §2.7.

## Decision

1. **Fixed order** for every Git request:
   1. fixed routes (`/healthz`, `/ready`, CLI discovery);
   2. repository path, validated without any external call (`404` if malformed);
   3. identity (`IdentityProvider`): identical `401` whatever the path, or `503` without `WWW-Authenticate`;
   4. served repository (`TenantResolver`): `404` "repository not found or access denied", the same for a non-existent repository and a repository of another organization; `503` if the resolver is down;
   5. lease on josh (`JoshRuntime`): `503` with `Retry-After: 5` if maintenance is in progress beyond the hard threshold, `503` if josh is not hardened;
   6. permissions (`PolicyStore` then `acl`) and relay.
2. **Identity before repository.** An anonymous client receives `401` without the repository being looked up: the cost and the answer do not depend on whether the repository exists.
3. **Josh lease.** Each request takes a lease from `JoshRuntime` (`StaticJosh` for the OSS image, `JoshPool` in SaaS). The lease carries the josh address, its hardening status and, if it is maintained, a `PackMaintenance` guard.
4. **Per-workspace maintenance.** `PackMaintenance` holds a readers/writer lock per workspace: pushes take it shared, repacking takes it exclusive; reads only wait for it beyond the hard threshold. Repacking one workspace never delays another.
5. **Upstream refusals reported to the resolver.** A `401`/`403` from the upstream, on read as on write, calls `tenants.upstream_denied(&tenant)`: in SaaS, the cached token is forgotten; in the OSS image, a log line is enough.
6. **Generic wiring.** `gitacl_gateway::Gateway<T, I, P, J>` and `serve` are generic; each binary (`git-acl-gateway`, future `gitfacet-saas`) chooses its modules. No dynamic object.

## Consequences

- An anonymous client now receives `401` (and not `404`) on a repository the gateway does not serve.
- The shell repacking loop in `dist/entrypoint.sh` goes away: the gateway maintains josh, and `/ready` answers `503` at the hard threshold.
- `gitacl-core` depends on no module, nor on `axum`, nor on `jsonwebtoken`; the OSS binary embeds neither `tenant-saas` nor `josh-pool` (checked in CI by `cargo tree`).

## Rejected alternatives

- **Resolve the repository before the identity**: an anonymous client could tell a served repository (`401`) from an unknown repository (`404`).
- **Dynamic objects (`dyn Trait`)** for the modules: rejected as in ADR-003; the delegation enums in `main.rs` cover the choice at startup.
- **Repacking by a separate process** (shell loop): cannot exclude in-progress pushes, and does not extend to several josh instances.

## References

- [ADR-003](ADR-003-architecture-modulaire.md), [`docs/architecture-modules.md`](../architecture-modules.md)
- Specification deltas: `openspec/changes/passe2-coeur-modulaire/`
- Issues #15, #16, #22, #23
