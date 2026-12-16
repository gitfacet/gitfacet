# Design

## Alignment

This change implements [`docs/design/materialized-facets/spec.md`](../../../docs/design/materialized-facets/spec.md),
sections 3–9. The production data path is native Rust and Git-only. Josh is linked only by the
oracle comparison tests.

## Boundaries and contracts

- `server/crates/facet-engine` owns `MainRepository`, `FacetRepository`, `NativePolicyStore`,
  `FacetStore`, `FacetProjector`, storage layout, metadata refs and native maintenance.
- `Gateway<T, I, P, F>` receives `FacetStore` as `F`; `JoshRuntime` is removed from production
  traits. Existing `AclStore` and `acl::push_policy` semantics remain authoritative.
- `GF-FACET-PERIODS\0v1\0` is the canonical binary periods blob. `f2m` and `m2f` are immutable
  Git fan-out trees. Branch, `upstream`, periods and both mapping roots publish in one ref
  transaction.
- The Freshness Gate reads the current remote head, rules and identity before exposing a facet.
  The push path adds the pre-unlock revocation fence, `cmd.old` check, deterministic replay, CAS,
  read-back and pusher-tip check.
- `facets.git` uses one-way alternates to `main.git`. Namespace scoping, hardened upload-pack
  settings and exact gateway wants remain independent security barriers.
- Native commit-graph, MIDX, repack, prune grace and explicit budgets replace Josh maintenance.
  V1 updates all impacted facets and measures K=1/10/100/500.
- Docker Alpine ships the Rust gateway and Git helpers only. `tests/facet-engine/` runs the
  three-way property suite and 500-facet Git-only benchmark. `run-facet-live-github.sh` exercises
  a real GitHub `identity-dev` repository without making the web/MCP cut-over part of this wave.

## Verification model

The implementation is accepted only when incremental and from-scratch OIDs match, every native
facet tree matches the Josh oracle, arbitrary wants cannot cross the three barriers, recovery can
rebuild `facets.git`, and the objective Go/No-Go thresholds in the facet-engine and load-robustness
specifications pass.
