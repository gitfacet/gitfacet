# Implementation tasks

## 1. Lean kernel and vectors

- [x] 1.1 Pin Lean 4 v4.36.0 under `formal/lean/` with no external dependencies. Check all
  project Lean sources and the exact set of 92 theorem audits in the verification script.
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
- [x] 1.7 Build `eval-oracle` by default and flush one response for every NDJSON request.
- [x] 1.8 Prove the CI policy (21 theorems in `CiPolicy.lean`) and the merge protections (9 theorems
  in `MergeProtection.lean`), and export `ci_policy.json` and `merge_protection.json`.

## 2. Exhaustive Rust protocol models

- [x] 2.1 Create the standalone `formal/rust/` Cargo workspace with Stateright and path imports of
  the real `acl` and `gitacl-core` crates. Keep production manifests and public-export checks
  unchanged.
- [x] 2.2 Implement M1 freshness/revocation/singleflight/CAS/purge-generation model and invariant.
- [x] 2.3 Implement M2 tenant collision model using `tenant\\0repo` namespacing.
- [x] 2.4 Implement M3 advertisement, concurrent policy mutation and 300-second want validation.
- [x] 2.5 Implement M4 push-lock, force-with-lease, external-writer and main-governed branch race,
  including the hardened cross-branch TOCTOU protocol.
- [x] 2.6 Implement M5a with per-tenant, per-repo generation checks and a no-unrelated-invalidation
  invariant. Check M5b nonce replay at capacity.
- [x] 2.7 Implement M6 coherent web/MCP tree-then-blob reads pinned to `facet_commit`.
- [x] 2.8 Implement M7 CI dispatch, claim, revocation, expiry and log-access lifecycle with a
  negative control for each guard.

## 3. Conformance and differential verification

- [x] 3.1 Add `formal/rust/tests/lean_conformance.rs` against the real ACL and core crates.
- [x] 3.2 Add `web/lib/acl.formal.test.ts` consuming the same canonical vectors.
- [x] 3.3 Add `formal/rust/tests/proptest_differential.rs` over generated trees, policies,
  histories and pushes, with 256 cases per property against one live Lean process.
- [x] 3.4 Enforce schema v1 for 40 Rust scenarios and the five shared Web ACL scenarios.
- [x] 3.5 Check the CI and merge vectors against the production Rust and Web code, and pin every
  known divergence in the tests.

## 4. Structural all-paths-covered enforcement

- [x] 4.1 Generate and check `web/security/route-manifest.json` for every `route.ts`, `page.tsx`
  and `"use server"` file under `web/app/**`.
- [x] 4.2 Implement `web/lib/route-manifest.test.ts` for auth, tenant, ACL and origin gates,
  duplicate/omitted paths and the ban on raw GitHub/blob calls from `web/app/**`.
- [x] 4.3 Add Rust structural and behavior checks for branch validation, UTF-8/OID validation,
  group versions and `periods.rs::cell_of` termination.
- [x] 4.4 Require `checkOrigin` in `web/app/api/org/repos/[id]/permissions/route.ts`.

## 5. Documentation and verification

- [x] 5.1 Document shared metadata, the unproven TCB, and the distinction between proofs,
  bounded models, conformance checks and runtime behavior in ADR-027 and the formal README.
- [x] 5.2 Provide the local Kani runner and document the dedicated GitHub Actions workflow.
- [x] 5.3 Verify the combined Rust, Lean, Web and gateway gates after integrating the server changes.
- [ ] 5.4 Verify the dedicated Kani workflow and its individual bounded proof results.
  The local run covers only the two `workflow_kani.rs` harnesses. The full inventory of 19 runs in
  GitHub Actions (`formal-kani`), so this stays open until that run is reviewed.
- [x] 5.5 Validate the OpenSpec change in strict mode and check whitespace.
