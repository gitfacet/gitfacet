# Project upstream merges and recover rewritten facets

## Why

A legitimate merge after a grant can make a facet unavailable. Applying the grant to the
entire merged history would expose earlier versions through a side parent. Revocations,
exact moves and retention cuts also strand existing clones. A generic pull can confuse old
remote history with local work, especially after someone has already fetched.

[ADR-023](../../../docs/adr/ADR-023-dag-merges-and-rewrite-recovery.md) connects these two
problems through one observable contract. For a fixed graph and policy, a facet has exactly
one history. When policy must replace that history, a client can recover without guessing.

## What Changes

- Support authoritative DAGs across grants, revocations, moves and adoption (P-04, P-49).
  Require byte-identical cold and incremental projections (P-05) and fast-forward pure grants
  (P-29). Keep the revocation fence and bounded failure (P-30, P-34, P-38).
- Keep client pushes linear and preserve the ordinary pusher invariant (P-24, P-26).
  Use the authorized Git tip and a uniform stale response, plus a bounded check for replay
  of visible files and additions based only on visible ancestors (P-14).
- Add `gfct sync` with pre-fetch evidence, isolated replay, durable quarantine, stable JSON
  and explicit best-effort cleanup. Move P-32 from Partial to Guaranteed only at release
  after the recovery tests pass. The guarantee includes safe pauses and excludes remote erasure.

## Capabilities

### Modified Capabilities

- `vue-filtree` — replace the linear cut and manual recovery assumptions.
- `facet-engine` — define projection, checkpoint proofs, budgets and shared ancestry.
- `reference-repository` — distinguish invalid boundary evidence from legitimate merges.
- `controle-push` — separate client writes from upstream merges and define safe recovery signals.
- `cli` — specify automatic realignment for people and agents.

## Impact

Implementation touches ACL history, native projection and storage validation, gateway routing,
the Rust CLI, tests and user documentation. This proposal ships no runtime changes. The CLI
specification's existing multi-profile section moves below the validation requirement so
OpenSpec can apply the delta without changing either section's text. Existing Git clients can continue fetching and pushing. Older servers cannot attest replay eligibility.

## Out of scope

No new import transport, host ruleset changes, client merge replay, branch or tag exposure,
permission format, pull requests, automation integration or disk-erasure guarantee. Foundation 2
will add main-governed branches (P-33), Foundation 3 filtered pull requests and Foundation 4
generic CI/CD on a single repository.
