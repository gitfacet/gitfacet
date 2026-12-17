# ADR-021 — Native materialized FacetEngine

## Status

Accepted, December 16, 2026. This decision is a clean break before launch. It replaces the
runtime `josh-proxy`, `josh-pool`, `policy-josh`, `mirror/` storage and the Josh 32-pack
maintenance model. Josh remains available only as a test oracle.

## Context

The gateway currently computes caller views through a runtime Josh process. That adds a process
pool, pinned filter URLs, duplicate object storage and a serialized fetch path. It also makes the
runtime depend on Josh's pack ceiling. The implementation specification
[`docs/design/materialized-facets/spec.md`](../design/materialized-facets/spec.md) defines a native
Rust projection with deterministic Git objects, durable metadata and a freshness decision before
any object is served.

There are no production users and no client SHA migration requirement. Existing clients re-clone
at cut-over. GitHub remains authoritative for upstream history and the local repositories are
rebuildable working state.

## Decision

1. Create `server/crates/facet-engine` around `gix`, with `MainRepository`, `FacetRepository`,
   `NativePolicyStore`, `FacetStore` and `FacetProjector` boundaries.
2. Store `/cache/<tenant>/<repo>/main.git` and `facets.git` on persistent local block storage.
   `facets.git` uses one-way `objects/info/alternates` to `main.git/objects`; it never exposes the
   alternate path to clients.
3. Keep branch facets under `refs/namespaces/facets/<filter_hash>/refs/heads/<branch>`. Store the
   canonical `GF-FACET-PERIODS\0v1\0` blob and the `upstream`, `f2m` and `m2f` metadata refs in
   the same atomic ref transaction as the facet branch.
4. Serve local namespaced `git-upload-pack` through `Gateway<T, I, P, F>`. Namespace scoping,
   hardened upload-pack settings and exact gateway want checks are three independent barriers.
5. Preserve ACL, branch, push, tenant and refusal semantics. The push path acquires the latest
   upstream `H`, checks `cmd.old` against the caller facet tip, replays deterministically, writes
   once with `--force-with-lease`, reads back, then projects the pusher and all impacted facets in
   V1.
6. Apply the Freshness Gate and the pre-unlock revocation fence before serving or authorizing a
   write. A stale, revoked, malformed or rebound identity is never served. `facets.git` can be
   deleted and rebuilt from `main.git` without correctness loss.
7. Replace Josh maintenance with native commit-graph, MIDX, repack and grace-period pruning.
   Remove the 32-pack ceiling and use explicit history, rule-size, period and wall-time budgets.
8. Ship a single native Rust Docker image with Git helpers. Do not ship Josh runtime binaries,
   Josh environment variables, leases, URLs or health checks. Keep Josh fixtures only under the
   oracle test toolchain.
9. Start Railway with the existing 20 GiB persistent volume and 4–8 GiB RAM. Scale only from the
   deterministic 500-facet Git-only benchmark. The web repository-content and MCP reader cut-over
   in §6.6 of the design specification is deferred to the immediate follow-up wave.

## Consequences

Reads become ordinary Git Smart HTTP streams against prebuilt namespaces. Hidden objects remain
physically present through alternates but are unreachable through three independent controls.
Projection work is deterministic and recoverable, and V1 fan-out has an explicit K=1/10/100/500
benchmark. The cut-over requires fresh clones because facet commit IDs are new. Native storage,
metadata validation and crash recovery add implementation work, while removing Josh's runtime
process, pool and pack ceiling simplifies deployment.

## Rejected alternatives

- Keeping Josh as a compatibility runtime would retain the serialized process and pack ceiling.
- Copying blobs into every facet would multiply storage and make rebuilds slower.
- A metadata database would add a second consistency system and prevent reconstruction from Git.
- Serving directly from `main.git` would make alternates and namespace checks ineffective.

## References

- [`docs/design/materialized-facets/spec.md`](../design/materialized-facets/spec.md)
- [`openspec/changes/replace-josh-with-facet-engine/proposal.md`](../../openspec/changes/replace-josh-with-facet-engine/proposal.md)
- [`openspec/specs/facet-engine/spec.md`](../../openspec/specs/facet-engine/spec.md)
- [`ADR-007`](ADR-007-pipeline-multi-locataire.md), runtime Josh portions superseded
- [`ADR-014`](ADR-014-josh-pool-oss.md), superseded
