# ADR-027 — Four-pillar formal assurance architecture

## Status

**Proposed, December 21, 2026.** This decision launches the formal verification program for
GitFacet. It complements [ADR-021](ADR-021-materialized-facets-engine.md)'s materialized facet
engine and [ADR-024](ADR-024-main-governed-branches.md)'s main-governed branch policy. The
architecture covers the Rust `acl`, `facet-engine`, gateway and modules surfaces together with
the Next.js/TypeScript web and MCP surfaces.

## Trusted Computing Base (TCB) & Scope Limitations

The 92 audited Lean 4 theorems hold for the modeled functions under their stated premises.
Stateright exhaustively checks finite protocol models. Kani proves bounded symbolic properties
of selected Rust harnesses. The link to the production implementation consists of 40 canonical
vectors, 153 CI and merge protection cases, and randomized differential tests against the compiled Lean `eval-oracle`. These tests
sample inputs and cannot establish general implementation equivalence.

**Shared metadata assumption.** `DagEngine.lean` treats commit messages, author names and
emails, timestamps and commit DAG topology as shared. The projection guarantee does not
hide those fields or information a user includes in them.

**Unproven TCB.** The YAML parser (`yaml-serde`), Git object and pack plumbing (`gix` and
`git` subprocesses), PostgreSQL and Better Auth, runtime caches, Axum HTTP router and TLS,
HMAC middleware, Next.js `web/` BFF and the GitHub upstream API remain trusted.
**End-to-end confidentiality is therefore not mathematically proven.**

**CI and merge protection boundary.** The CI theorems start after authentication and stop at the
grant of a claim. Trusted and outside every proof here: OIDC verification, the derivation of
runner names and SHA-256, the secret store and GitHub sealed secrets, PostgreSQL's compare-and-swap,
the Fly machine or GitHub runner, and the executor that runs the commands and captures their output.
A multi-provider runner protocol (Runner Protocol v1, or any later P2 executor) is not in
production; its `(workspace, pool)` identity is an input of the model, and its transport,
attestation and sandbox would join the trusted base. An authorized job can print the secrets it
receives: the guarantee is about who can cause that and who can read the log.

Kani runs separately via the dedicated GitHub Actions workflow
`.github/workflows/formal-kani.yml` or locally via `formal/scripts/verify-kani.sh`.
A result is limited to the harnesses and bounds of that run. The frozen inventory holds 19
harnesses, two of them on the CI workflow code. Workflow folder confinement, case variants, job ID
bounds and secret folder symmetry are too expensive for Kani and are enumerated natively instead.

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
(`hidden_path_absent_from_projection`), service-account admin exclusion, ancestor severance from
`inherit: false`, historical revocation and monotonicity, hidden-subtree preservation during
replay, push write confinement, no self-elevation across commits, side-branch policy immutability,
and root-admin liveness.

`CiPolicy.lean` covers [ADR-026](ADR-026-ci-secrets-and-isolated-runners.md): a `secrets.ci`
declaration requires a closed folder with an effective human admin; an edit of a workflow on
`main` requires admin rights on its folder and on every secret folder named by a changed job, and
is refused before its format is examined (P-14); a job starts only if its trigger and all pushers
can read everything its agent can; a claim repeats that decision on current `main`, for the exact
dispatched job, runner and deadline; logs do not distinguish a hidden run from a missing one.
`MergeProtection.lean` proves that a protected merge needs distinct approvals of the current
revision, green checks on the exact commits, and resolved inline threads when the policy asks for
them, and that either side of a rename, or any commit of the range, turns protection on.

The Lean exporter emits deterministic, versioned JSON vectors under `formal/vectors/*.json`.
The live NDJSON adapter calls the same kernel functions. Both executables sit outside the
theorem statements. The verification script checks fixture drift and theorem dependencies.

### Pillar 2 — Exhaustive protocol and concurrency model checking

`formal/rust/` is a standalone Cargo workspace using Stateright. It stays outside
`server/Cargo.toml`, so public assembly, public-export verification, `server/Cargo.lock`, and
`cargo deny` remain unchanged. The workspace imports the real `acl` and `gitacl-core` crates by
path and uses small explicit adapters for state-machine actions.

Stateright explores seven bounded model families.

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
5. **M5 SaaS purge and nonce state.** M5a uses per-tenant, per-repository `purge_gen` values
   to reject stale fetches while preserving unrelated caches and in-flight generations. M5b
   checks nonce replay under saturation and eviction.
6. **M6 Web/MCP coherence.** A tree-then-blob read under concurrent revocation is coherent when
   both reads pin the same `facet_commit`.
7. **M7 CI lifecycle.** From branch push to log read, with concurrent revocations on `main` and
   racing claims from two tenants. A job starts at most once, on its own runner, with no secret
   revoked from the `main` that its claim read. Two residual windows are kept reachable and
   documented in the [formal README](../../formal/README.md#model-and-implementation-checks).

### Pillar 3 — Code-to-proof conformance and differential verification

Rust consumes all 40 canonical scenarios. TypeScript checks the same five ACL scenarios
through `web/lib/acl.formal.test.ts`. The remaining vectors cover periods, projections and
pushes in Rust. `formal/rust/tests/proptest_differential.rs` shares one persistent Lean child
across six properties with 256 cases each. It checks nested ACL resolution, revocation
periods, projections with hidden mutations, sequential default/side-branch pushes, CI dispatch
with log rights, and the secret folders exposed by a workflow edit. The CI and merge protection
cases also run in `ci_conformance.rs`, `ci-formal.test.ts` and `merge-protection.formal.test.ts`.
Live CI dispatch, claim and log access are authorized only by `web/lib/ci-dispatch.ts`,
`web/lib/ci-claim-service.ts` and `web/lib/ci-runs-service.ts`, which match every dispatch, claim and
log vector. `server/crates/acl/src/workflow.rs` holds reusable Rust primitives tested on the same
vectors: the gateway uses its parser and changed-secret-folder check at push, while its dispatch and
log functions have no production caller. M7 models the concurrent protocol with those primitives and
does not execute the web service. No divergence is pinned in the tests.
A missing binary, decoding error or discrepancy fails the test.

### Pillar 4 — Structural all-paths-covered enforcement

`web/security/route-manifest.json` enumerates every `route.ts`, `page.tsx`, and `"use server"`
file under `web/app/**`. `web/lib/route-manifest.test.ts` requires each entry to declare the
applicable authentication, tenant, ACL and origin gates. It inspects the AST for origin checks and direct
raw GitHub/blob access. The bootstrap route may only inject its existing policy reader into
onboarding. Manifest coverage alone cannot establish that a declared gate works at runtime.

Rust structural tests enforce local branch validation in `refs.rs`, strict UTF-8 and SHA-1 object
ID validation in `replay.rs`, group-version validation in `parse.rs`, and a termination guard in
`periods.rs::cell_of`. The route
`web/app/api/org/repos/[id]/permissions/route.ts` must call `checkOrigin`.

### Remaining work

The bounded models allow testing candidate protocols independently of rollout. Pinning
Web reads in production, validating deployment behavior, and assuring the CI executor and secret
store require separate evidence. Production now has its own approval count and resolved
threads rules, which apply to every merge and are not compared with the generalized merge policy of the
model. Per-commit paths are proven in the model and not implemented in production. The filtered-pull model checks visibility of supplied revision
images. It assumes correct extraction and reachability information.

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
