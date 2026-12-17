# Proposal

## Why

GitFacet currently computes each caller view through a runtime Josh process. The process pool,
pinned filter URLs, duplicate repository storage and 32-pack maintenance create a serialized read
path and make push freshness difficult to prove. The product has zero production users, so the
migration can be a clean break before launch.

## What Changes

Replace runtime Josh with a native Rust `FacetEngine` using `gix` and plain Git repositories on
persistent local block storage. `main.git` is the authoritative local upstream cache and
`facets.git` stores deterministic filtered commits while borrowing blobs through `alternates`.
The gateway serves namespaced local `git-upload-pack`, applies the Freshness Gate and revocation
fence, and keeps the existing ACL, push, branch and tenant guarantees. V1 updates every impacted
facet at write time and measures fan-out K=1, 10, 100 and 500.

The change aggressively deletes the runtime Josh pool, policy URLs, mirror, leases, Josh image
layers, Josh environment variables and 32-pack maintenance. Josh is retained only as a test-only
oracle. Existing clients re-clone because facet commit IDs are newly deterministic.

The web repository-content and MCP reader cut-over described in §6.6 of
[`docs/design/materialized-facets/spec.md`](../../../docs/design/materialized-facets/spec.md) is deferred
out of scope for this wave and is scheduled for the immediate follow-up wave. The gateway Git
read and push path, native storage, Docker image, benchmarks and test gates are in scope.

## Capabilities

### New

- `facet-engine`: native storage, period codec, projection, metadata, freshness and recovery.

### Modified

- `vue-filtree`: namespaced native facets, exact want authorization and semantic freshness.
- `controle-push`: latest-H replay, CAS, revocation fence and native pusher-tip invariant.
- `reference-repository`: `MainRepository` and local Git synchronization.
- `image-deployable`: native Rust image, persistent `/cache` and no Josh runtime.
- `banc-e2e`: Git-only native engine, Josh oracle comparison and live GitHub gate.
- `load-robustness`: native budgets and 500-facet fan-out measurements.

### Removed or retired

- `pool-josh`: retired as a production capability. Josh remains only under test/oracle fixtures.

## Impact

The implementation adds `server/crates/facet-engine`, refactors gateway and reference-repository
boundaries, and removes runtime Josh modules and deployment configuration. It adds
`tests/facet-engine/` property and synthetic benchmark suites and the native
`run-facet-live-github.sh` gate. Railway starts with a 20 GiB persistent volume and 4–8 GiB RAM,
then scales only from measured 500-facet Git-only results. A damaged `facets.git` causes a bounded
rebuild from `main.git`, never a wider view.

## Retirement audit

Before removing the canonical `pool-josh` capability, the read-only audit ran:

```text
grep -R "openspec/specs/pool-josh" tests scripts
```

The command returned no matches. A second read-only search for `pool-josh` in `tests/` and
`scripts/` also returned no matches. The directory is therefore retired without a script or test
catalog reference needing migration.
