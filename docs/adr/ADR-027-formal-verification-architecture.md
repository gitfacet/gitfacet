# ADR-027 — Four-pillar formal assurance architecture

## Status

**Proposed, December 21, 2026.** This decision launches the formal verification program for
GitFacet. It complements [ADR-021](ADR-021-materialized-facets-engine.md)'s materialized facet
engine and [ADR-024](ADR-024-main-governed-branches.md)'s main-governed branch policy. The
architecture covers the Rust `acl`, `facet-engine`, gateway and modules surfaces together with
the Next.js/TypeScript web and MCP surfaces.

## Context

GitFacet has security behavior split across a pure permission kernel, Git history and replay,
concurrent gateway protocols, SaaS modules, and web/MCP callers. Unit tests cover many examples,
but they cannot establish unbounded non-interference, enumerate protocol interleavings, or prevent a
new route from bypassing an existing authorization gate. A proof that models only Rust also misses
TypeScript parity and route-level regressions.

The assurance program therefore needs one executable semantic source, exhaustive bounded protocol
models, differential checks against production implementations, and a structural inventory that
fails when an application path is omitted. Each layer must have a reproducible CI boundary and a
clear statement of what it does not prove.

## Decision

GitFacet adopts a four-pillar formal assurance architecture.

### Pillar 1 — Mechanized mathematical kernel

`formal/lean/` is a standalone Lean 4 project pinned to **v4.36.0**. It has zero external
dependencies, zero `sorry`, and zero custom axioms. The kernel models canonical paths, the ordered
roles `none < read < write < admin`, human and service identities, directory binding by `(iss, sub)`
with the verified-email pending fallback, and strict machine/user segregation. It formalizes
`.permissions` resolution, including `inherit: false`, `@all`, groups, `files:` overrides, and
root-derived `repoAdmins`.

The model also covers tree filtering and pruning, historical access periods with revocation and
grant cuts, invalid-ACL fail-closed behavior, exact rename retention and old-path masking, the DAG
merge active rule, push replay splicing, and sequential multi-commit push policy. The latter
includes ADR-024's side-branch policy freeze. Lean proves unbounded theorems for confidentiality
and non-interference (`projection_noninterference`), existence hiding
(`hidden_path_never_in_projection`), service-account admin exclusion, ancestor severance from
`inherit: false`, historical revocation and monotonicity, hidden-subtree preservation during
replay, push write confinement, no self-elevation across commits, side-branch policy immutability,
and root-admin liveness.

Lean is the executable verified oracle. It emits canonical JSON vectors under
`formal/vectors/*.json`; the vector format is versioned, deterministic and checked for zero drift.

### Pillar 2 — Exhaustive protocol and concurrency model checking

`formal/rust/` is a standalone Cargo workspace using Stateright. It stays outside
`server/Cargo.toml`, so public assembly, public-export verification, `server/Cargo.lock`, and
`cargo deny` remain unchanged. The workspace imports the real `acl` and `gitacl-core` crates by
path and uses small explicit adapters for state-machine actions.

CI exhaustively explores six models.

1. **M1 Freshness and purge.** `FreshnessGate`, revocation fences, the `singleflight` leader,
   atomic reference compare-and-swap, and purge generations cannot serve a stale authorization.
2. **M2 Tenant isolation.** Colliding principals, repositories and SHAs remain separated by the
   `tenant\\0repo` key domain.
3. **M3 Advertisement-to-want.** An `info/refs` advertisement followed by concurrent ACL,
   revocation or person reassignment cannot make `git-upload-pack` accept a want outside the
   300-second window.
4. **M4 Push races.** Local `push_lock`, `--force-with-lease`, an external upstream writer and
   main-governed feature-branch pushes are explored together. The model records the
   cross-branch external-writer TOCTOU risk and verifies the hardened protocol that closes it.
5. **M5 SaaS purge and nonce state.** An in-flight membership or token fetch races with
   `/internal/cache-purge`; HMAC nonce saturation and eviction cannot resurrect invalid state.
6. **M6 Web/MCP coherence.** A tree-then-blob read under concurrent revocation is coherent when
   both reads pin the same `facet_commit`.

### Pillar 3 — Code-to-proof conformance and differential verification

Lean vectors are checked against both real Rust ACL behavior and the real TypeScript ACL helper.
`formal/rust/tests/lean_conformance.rs` consumes `formal/vectors/*.json` and exercises
`server/crates/acl`; `web/lib/acl.formal.test.ts` consumes the same vectors for `web/lib/acl.ts`.
This follows the existing `person_id_vectors.json` pattern and makes Rust-to-TypeScript parity a
release check. `formal/rust/tests/proptest_differential.rs` adds `proptest` suites over generated
trees, policies, histories and pushes, comparing the production Rust crates with the oracle
normalization and each other.

### Pillar 4 — Structural all-paths-covered enforcement

`web/security/route-manifest.json` enumerates every `route.ts`, `page.tsx`, and `"use server"`
file under `web/app/**`. `web/lib/route-manifest.test.ts` requires each entry to declare the
applicable authentication, tenant, ACL and origin gates. The same test forbids direct raw
GitHub/blob calls from `web/app/**`, preventing SEC-29-class regressions by construction.

Rust structural tests enforce local branch validation in `refs.rs`, strict UTF-8 and SHA-1 object
ID validation in `replay.rs`, group-version validation in `parse.rs`, and a termination guard in
`periods.rs::cell_of`. The route
`web/app/api/org/repos/[id]/permissions/route.ts` must call `checkOrigin`.

### Trust boundaries and assumptions

Lean proves the mathematical kernel and its stated theorems over the modeled inputs. Stateright
exhaustively checks the declared finite state spaces and interleavings, including the hardened
TOCTOU protocol. Differential tests show that the production Rust and TypeScript implementations
agree with canonical vectors and generated cases. Structural tests show that enumerated web paths
carry declared gates and that selected Rust invariants remain present.

The assurance boundary excludes Git's binary internals, the OS kernel and filesystem atomicity,
TLS and OIDC provider honesty, cryptographic primitive correctness, deployment configuration,
resource exhaustion outside modeled bounds, timing and other side channels, and behavior of
external GitHub services. These remain operational, dependency or defense-in-depth assumptions.

### Delivery waves

**Wave 1, implemented in this change**, establishes the directory layout, Lean kernel skeleton and
proof obligations, canonical vector contract, six Stateright model interfaces, Rust and TypeScript
conformance harnesses, the route manifest contract, structural checks, CI jobs, and this trust
boundary documentation. It also hardens the listed Rust and web paths.

**Wave 2 and later** add Kani harnesses for bounded Rust kernels, web blob snapshot pinning,
gateway route-completeness checks, a SaaS purge-generation token, and formal extensions for
Foundation 3 Filtered Pull Requests and Foundation 4 CI Secrets.

## Consequences

The repository gains a reproducible formal toolchain and a shared vector contract. A policy change
may require synchronized Lean, Rust and TypeScript updates, and CI becomes stricter. Model checking
is intentionally bounded by explicit state spaces, while Lean carries the unbounded kernel claims.
The standalone Rust workspace adds a maintenance surface but keeps production dependency graphs and
public exports stable. The trust-boundary record prevents the proofs from being presented as a
claim about external systems they do not model.

## Rejected alternatives

- **TLA+/TLC alone.** TLC requires a JVM in CI and its abstract state is disconnected from the
  Rust and TypeScript types that enforce GitFacet's production policy.
- **Kani or Verus alone.** Rust-only verification misses the web/MCP surface, route coverage and
  protocol interactions that cross service boundaries.
- **A standalone paper specification.** A paper model without an executable oracle permits drift
  between prose, Rust and TypeScript and cannot produce shared conformance vectors.
- **Only example-based integration tests.** They do not prove unbounded non-interference or
  exhaustively explore the concurrent protocol races.

## References

- [ADR-021 — materialized facet engine](ADR-021-materialized-facets-engine.md)
- [ADR-024 — main-governed multi-branch support](ADR-024-main-governed-branches.md)
- [Formal verification OpenSpec change](../../openspec/changes/add-formal-verification/)
- [Canonical specifications](../../openspec/specs/README.md)
