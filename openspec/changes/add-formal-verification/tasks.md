# Implementation tasks

## 1. Lean kernel and vectors

- [ ] 1.1 Pin Lean 4 v4.36.0 under `formal/lean/` with no external dependencies and CI checks for
  zero `sorry`, zero custom axioms and reproducible builds. The local runner verifies the pin, dependency
  manifest, theorem dependencies and vector reproducibility. Dedicated CI is pending (5.2).
- [x] 1.2 Implement canonical paths, role lattice, user/service identities, directory binding,
  `.permissions` resolution, inheritance severance and root-derived administrators.
- [x] 1.3 Implement tree projection, history periods, revocation/grant cuts, invalid-ACL fail
  closed, rename retention, old-path masking and DAG merge active-parent semantics.
- [x] 1.4 Implement replay splice and sequential multi-commit push policy with ADR-024 side-branch
  policy freeze.
- [x] 1.5 Prove non-interference, existence hiding, service-account exclusion, historical
  monotonicity, hidden-subtree preservation, write confinement, no self-elevation, policy
  immutability and root-admin liveness.
- [x] 1.6 Emit deterministic canonical JSON vectors in `formal/vectors/*.json` and add a drift test.

## 2. Exhaustive Rust protocol models

- [x] 2.1 Create the standalone `formal/rust/` Cargo workspace with Stateright and path imports of
  the real `acl` and `gitacl-core` crates. Keep production manifests and public-export checks
  unchanged.
- [x] 2.2 Implement M1 freshness/revocation/singleflight/CAS/purge-generation model and invariant.
- [x] 2.3 Implement M2 tenant collision model using `tenant\\0repo` namespacing.
- [x] 2.4 Implement M3 advertisement, concurrent policy mutation and 300-second want validation.
- [x] 2.5 Implement M4 push-lock, force-with-lease, external-writer and main-governed branch race,
  including the hardened cross-branch TOCTOU protocol.
- [x] 2.6 Implement M5 SaaS membership/token fetch, purge and HMAC nonce saturation model.
- [x] 2.7 Implement M6 coherent web/MCP tree-then-blob reads pinned to `facet_commit`.

## 3. Conformance and differential verification

- [x] 3.1 Add `formal/rust/tests/lean_conformance.rs` against the real ACL and core crates.
- [x] 3.2 Add `web/lib/acl.formal.test.ts` consuming the same canonical vectors.
- [x] 3.3 Add `formal/rust/tests/proptest_differential.rs` over generated trees, policies,
  histories and pushes, with reproducible shrinking seeds.
- [ ] 3.4 Reject unknown vector schema versions and report Rust/TypeScript parity drift in CI.
  Both consumers enforce schema v1 locally. The web suite runs in CI, while the combined
  Rust and Lean gates still need the dedicated job (5.2).

## 4. Structural all-paths-covered enforcement

- [x] 4.1 Generate and check `web/security/route-manifest.json` for every `route.ts`, `page.tsx`
  and `"use server"` file under `web/app/**`.
- [x] 4.2 Implement `web/lib/route-manifest.test.ts` for auth, tenant, ACL and origin gates,
  duplicate/omitted paths and the ban on raw GitHub/blob calls from `web/app/**`.
- [x] 4.3 Add Rust structural and behavior checks for branch validation, UTF-8/OID validation,
  group versions and `periods.rs::cell_of` termination.
- [x] 4.4 Require `checkOrigin` in `web/app/api/org/repos/[id]/permissions/route.ts`.

## 5. Documentation and later waves

- [x] 5.1 Add ADR-027 and the formal assurance README with trust boundaries, assumptions and
  rejected alternatives.
- [ ] 5.2 Wire dedicated CI jobs and document exact toolchain versions and failure artifacts.
- [ ] 5.3 Add Wave 2 Kani harnesses, web blob snapshot pinning, gateway route completeness and
  SaaS purge-generation token.
- [ ] 5.4 Extend the formal boundary to Foundation 3 Filtered Pull Requests and Foundation 4 CI
  Secrets after their production contracts stabilize.
- [x] 5.5 Run `npx -y @fission-ai/openspec validate add-formal-verification --strict` and
  `git diff --check`.
