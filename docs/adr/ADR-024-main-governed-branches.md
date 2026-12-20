# ADR-024 — Main-governed multi-branch support

## Status

**Proposed, December 20, 2026.** Foundation 2 implements P-13, P-14 and P-33 on top of
[ADR-023](ADR-023-dag-merges-and-rewrite-recovery.md) at `origin/main` commit `7ce0851`.

## Decision

The configured default branch is the sole policy authority. Every visible branch uses the fresh
main policy snapshot for identity resolution, ACLs, history boundaries and retained moves. Hidden-
only and suspended branches are opaque. Branch content is projected through the shared Foundation
1 DAG and canonical writer, with shared source vertices receiving shared facet objects.

The gateway supports bounded head synchronization, visible branch advertisement, linear branch
creation and updates, a constrained non-default force-with-lease rewrite, and safe branch
deletion. Every write has one exact lease and one bounded uncached read-back. Non-default policy
files are ordinary content and cannot grant access. Branch failures stay isolated from healthy
main readiness. Pull requests, CI/CD, host merge buttons and automatic merge commits remain out
of scope.

The implementation map, safety predicates, storage model, cache invalidation rules, `gfct sync`
contract and Foundation 3 handoff are specified in
[`openspec/changes/add-main-governed-branches/design.md`](../../openspec/changes/add-main-governed-branches/design.md).

## Consequences

Revocations on main apply to every branch before the next operation. Branches survive a main
rewrite when a visible common anchor remains and become suspended when it does not. The service
fetches more refs and maintains bounded branch checkpoints. Mixed visible and hidden branches
reveal their names only to callers who can see visible content. The shared ref namespace retains two documented create-only operational signals for authorized
writers: name collision on an occupied ref and reaching the repository-wide `GITACL_MAX_BRANCHES`
head ceiling (default `1000`), both returning fixed redacted refusals without revealing hidden
names, OIDs, paths or identities.

## References

- [ADR-023 — deterministic projection and rewrite recovery](ADR-023-dag-merges-and-rewrite-recovery.md)
- [Foundation 2 design](../../openspec/changes/add-main-governed-branches/design.md)
- [P-13, P-14 and P-33](../../blueprint/hard-problems.md)
