# ADR-029 — Opt-in strictly intra-facet symbolic links

## Status

**Proposed, December 21, 2026.** The current gateway continues to reject all symbolic links.

## Context

OVRSEA repositories use relative symbolic links extensively. The observed `themis` repository has
28 symlinks, all relative and intra-repository. `ops-agent` has 17, including 16 relative
intra-repository links and one absolute escape from `.pdf-venv/bin/python3` to `/usr/bin/python3`.
The gateway currently receives only the entry mode, object id, size, and text for policy paths.
`facet-engine` materialization, replay, reads, and ACL narrowing would all need to agree on target
resolution before a link could be safely accepted.

## Decision

Keep the fail-closed `format` refusal for `MODE_SYMLINK` in `push_policy.rs` and `validate.rs`.
Do not add a partial compatibility rule. A future opt-in implementation MUST require all of the
following invariants before import and on every later ACL or path change:

- the target is relative, contains no NUL or control character, and has no `.git` component under
  case-insensitive comparison
- normalized resolution stays inside the facet root and cannot resolve to `.org/`, `.permissions`,
  `.gitfacet/ci.yaml`, or `.github/workflows/**`
- the target and every link in a chain are regular files or approved relative links, with bounded
  depth and cycle detection
- the target's readers are at least as wide as the link's readers (`readers(link) ⊆ readers(target)`),
  and ACL narrowing or a move invalidates the link atomically rather than exposing a newly hidden target
- gateway import, `facet-engine` projection, replay, and read APIs use the same resolved target
  contract and preserve the original link mode on write-back

The implementation must include cross-crate tests, formal policy coverage, and invalidation tests
for target moves and permission narrowing before the opt-in flag is enabled.

## Consequences

Current pushes remain safe and deterministic, while repositories that depend on links need a
pre-import migration. For `themis`, replace its 28 relative links with regular files or generated
copies, preserving the intended content and updating references. For `ops-agent`, replace its 16
relative links similarly, and remove or replace the absolute `.pdf-venv/bin/python3` escape and
the related virtual-environment links with an environment created during setup. Run the repository
test suite and a no-symlink tree check before importing either repository.

## Rejected alternatives

Accepting relative links in `push_policy.rs` alone would leave replay, materialization, and ACL
narrowing with inconsistent views and could expose a hidden target. Accepting absolute links or
links that escape the facet would violate repository isolation.

## References

- [`controle-push`](../../openspec/specs/controle-push/spec.md)
- [ADR-026 — CI secrets and isolated runners](ADR-026-ci-secrets-and-isolated-runners.md)
