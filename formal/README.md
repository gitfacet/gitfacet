# GitFacet formal assurance

This directory is the home of GitFacet's four-pillar formal assurance program. The architecture is
defined by [ADR-027](../docs/adr/ADR-027-formal-verification-architecture.md) and its OpenSpec
change at [`openspec/changes/add-formal-verification/`](../openspec/changes/add-formal-verification/).

## Verification

Run `npm run formal` at the repository root after installing the web dependencies with
`npm ci --ignore-scripts --prefix web`. The gates were exercised with Lean 4.36.0 (via Elan),
Rust 1.99.0 with Clippy and rustfmt, and Node 24.22.1. A local Lake installation for the
pinned toolchain also works without Elan.

The runner audits each kernel theorem, regenerates the four schema-v1 files in a temporary
directory, and fails on any diff before testing consumers. To refresh the fixtures after a
reviewed kernel or scenario change, run `(cd formal/lean && lake exe export-vectors ../vectors)`.
Review the JSON diff together with the Lean change. A parity failure identifies the scenario
or probe in the test output. Reproduce generated Rust cases with the seed in the Proptest
regression file.

## Layout

- `lean/` contains the dependency-free Lean 4 v4.36.0 mathematical kernel. It is the verified
  oracle for the pure security policy and must build with zero `sorry` and zero custom axioms.
- `rust/` is a separate Cargo workspace for Stateright protocol and concurrency models. It imports
  production `acl` and `gitacl-core` by path and must remain outside `server/Cargo.toml`.
- `vectors/` contains deterministic JSON emitted by Lean. Rust consumes all four suites and
  TypeScript shares the ACL suite. The exporter computes expected values from typed scenarios
  and emits the corresponding YAML inputs.

## Assurance contract

The Lean kernel proves unbounded properties for paths, roles, identities, directory binding,
permissions, projections, history and sequential push policy. The Stateright workspace explores the
six declared finite protocol models, covering freshness and purge generations, tenant isolation,
advertisement-to-want authorization, push races, SaaS cache purge and web/MCP read coherence.
`formal/rust/tests/lean_conformance.rs` and `web/lib/acl.formal.test.ts` compare the production
resolvers with Lean. Unlisted callers use the empty login at the visibility boundary. The web
directory helper returns a human name or null, while Rust checks the detailed resolution status.
History probes use zero-based states. The ACL period starts before retained moves are applied
to visibility. A native root rule starts at zero and an invalid head must fail closed.
`formal/rust/tests/proptest_differential.rs` separately exercises generated Rust inputs.

The web route manifest covers every `route.ts`, `page.tsx` and `"use server"` file under
`web/app/**`. Structural tests require authentication, tenant, ACL and origin gates and reject raw
GitHub/blob calls from application paths. Rust structural checks cover branch validation, replay
input validation, group versions and `periods.rs::cell_of` termination.

## Trust boundaries and assumptions

Lean theorems apply to the modeled kernel. Stateright is exhaustive only over each declared finite
state space. Differential tests cover generated inputs and the vector corpus. The route manifest
checks inventory and declared gate presence, while behavior tests remain responsible for gate
correctness.

Git's binary internals, OS and filesystem atomicity, TLS and OIDC provider honesty, cryptographic
primitive correctness, external GitHub behavior, deployment configuration, side channels and
unmodeled resource exhaustion are outside this formal boundary. Integration, end-to-end, load and
operational tests remain required.

## Delivery waves

Wave 1 establishes the Lean/vector contract, six protocol models, conformance and differential
harnesses, route-manifest enforcement, structural hardening and CI wiring. Later waves add Kani
harnesses for bounded Rust kernels, web blob snapshot pinning, gateway route completeness, a SaaS
purge-generation token, and formal extensions for Foundation 3 Filtered Pull Requests and
Foundation 4 CI Secrets.
