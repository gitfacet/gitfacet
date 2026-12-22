# Four-pillar formal assurance architecture

## Why

GitFacet's security policy is implemented across Rust ACL and facet code, gateway and SaaS
modules, and Next.js/TypeScript web and MCP callers. Example-based tests cannot establish
unbounded non-interference, enumerate the races between authorization and Git protocols, or detect
a newly added route that forgot a tenant, ACL or origin gate. A Rust-only proof also leaves the
TypeScript policy helper and the web route surface exposed to parity drift.

## What changes

- Add a dependency-free Lean 4 v4.36.0 kernel under `formal/lean/` with zero `sorry` and zero
  custom axioms. Freeze the 62 audited model theorems, emit 40 canonical JSON scenarios
  and build a persistent NDJSON executable for live policy evaluation.
- Add a standalone Stateright Cargo workspace under `formal/rust/`, importing the real ACL and
  core crates by path while leaving the production Cargo workspace and public-export checks
  untouched. It exhaustively explores six protocol and concurrency models.
- Add Lean-to-Rust and Lean-to-TypeScript conformance tests plus generated `proptest` differential
  suites over trees, policies, histories and pushes against the compiled Lean oracle.
- Run bounded symbolic Rust harnesses through `formal/scripts/verify-kani.sh` and the
  dedicated `.github/workflows/formal-kani.yml` workflow.
- Add a web route manifest and structural tests for all `web/app/**` route, page and server-action
  paths, and structural Rust/web hardening checks for the listed invariants.
- Record trust boundaries, assumptions, rejected methods and remaining work in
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

## Trusted Computing Base (TCB) & Scope Limitations

Lean proves properties of the mathematical model. Stateright explores bounded interleavings
and Kani checks bounded Rust harnesses. Canonical vectors and live differential testing are
evidence of agreement on specific inputs. `DagEngine.lean` treats commit messages, author
names and emails, timestamps and commit DAG topology as shared.

The unproven TCB includes the YAML parser (`yaml-serde`), Git object and pack plumbing
(`gix` and `git` subprocesses), PostgreSQL, Better Auth, runtime caches, Axum HTTP router
and TLS, HMAC middleware, the Next.js `web/` BFF and the GitHub upstream API.
**End-to-end confidentiality is therefore not mathematically proven.**
