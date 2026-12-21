# Four-pillar formal assurance architecture

## Why

GitFacet's security policy is implemented across Rust ACL and facet code, gateway and SaaS
modules, and Next.js/TypeScript web and MCP callers. Example-based tests cannot establish
unbounded non-interference, enumerate the races between authorization and Git protocols, or detect
a newly added route that forgot a tenant, ACL or origin gate. A Rust-only proof also leaves the
TypeScript policy helper and the web route surface exposed to parity drift.

## What changes

- Add a dependency-free Lean 4 v4.36.0 kernel under `formal/lean/` with zero `sorry` and zero
  custom axioms. It models the complete pure security kernel, proves the listed unbounded
  confidentiality, history and push theorems, and emits canonical JSON vectors.
- Add a standalone Stateright Cargo workspace under `formal/rust/`, importing the real ACL and
  core crates by path while leaving the production Cargo workspace and public-export checks
  untouched. It exhaustively explores six protocol and concurrency models.
- Add Lean-to-Rust and Lean-to-TypeScript conformance tests plus generated `proptest` differential
  suites over trees, policies, histories and pushes.
- Add a web route manifest and structural tests for all `web/app/**` route, page and server-action
  paths, and structural Rust/web hardening checks for the listed invariants.
- Record trust boundaries, assumptions, rejected methods and a Wave 1 versus Wave 2+ roadmap in
  ADR-027 and the formal verification documentation.

## Capabilities

### New capabilities

- `formal-verification` — machine-checked kernel semantics, protocol model checking,
  cross-language conformance and structural coverage enforcement.

## Impact

Formal verification adds Lean and Stateright toolchains to dedicated CI jobs and creates canonical
vectors consumed by Rust and TypeScript tests. The production Rust dependency graph, public image
assembly and `server/Cargo.lock` remain unchanged because `formal/rust/` is a separate workspace.
The manifest makes a missing web gate a test failure and therefore requires a manifest update when a
new application path is intentional.

## Out of scope

- Proof of Git's binary implementation, the OS kernel, filesystem atomicity, TLS, OIDC provider
  honesty, cryptographic primitive correctness or external GitHub behavior.
- A replacement for integration, end-to-end, fuzz, load or deployment tests.
- Formal verification of all future Foundation 3 or Foundation 4 behavior in Wave 1. Those are
  extension points for later waves.
