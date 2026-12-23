# ADR-029 — Opt-in strictly intra-facet symbolic links

## Status

**Accepted, December 22, 2026.** Proposed on December 21, 2026. Links stay refused in every
repository whose root `.permissions` does not opt in.

## Context

OVRSEA repositories use relative symbolic links extensively. The observed `themis` repository has
28 symlinks, all relative and intra-repository. `ops-agent` has 17, including 16 relative
intra-repository links and one absolute escape from `.pdf-venv/bin/python3` to `/usr/bin/python3`.

A link is a path written in a file: accepting one without checking its target could tell a member
that a hidden path exists, or make a later change expose it. The push check, the projection of a
facet (the filtered copy of the repository a member receives), the replay of a push onto the
upstream and the read APIs must therefore agree on what a link leads to.

## Decision

### The setting

The root `.permissions` accepts an optional `symlinks` key:

```yaml
version: 2
symlinks: intra-facet # or forbid, the default
grants:
  "alice": admin
```

It exists in the root file only and applies to the whole repository. A null or unknown value, a
file that is not `version: 2`, or the key in any other `.permissions` is a `format` error, and an
unreadable root file counts as `forbid`.

### What a valid link is

`server/crates/acl/src/symlink.rs` holds the only definition, used by every other component.

| Rule | Bound |
| --- | --- |
| Target text | relative, not empty, UTF-8, at most 4096 bytes, no control character (NUL included) |
| `.git` component | refused in any case |
| Resolution | from the link's folder, `.` and `..` applied; never above the repository root |
| Policy paths | no hop is `.org`, `.org/**`, `**/.permissions`, `**/.gitfacet/ci.yaml`, `.github/workflows` or `.github/workflows/**`, in any case or Unicode form |
| Hops | each one is a regular file or a valid link; a folder, a submodule or a missing path is refused |
| Chain | at most 8 links, no cycle |
| Readers | `readers(link) ⊆ readers(hop)` for every hop |

A link to a folder is refused: what is behind it would change with each file added there.

### Push

- Links are checked against the full tree each commit produces, not only the files the pusher sees.
- On `main`, the setting of the tree the commit produces decides, so one push can turn it on and add
  the first links. On another branch, both `main` and that branch must have it on.
- A badly written target is refused with its reason. A target that is missing, hidden, not a file,
  looping, too far or readable by fewer people always gets the same sentence, so a refusal never
  says whether a hidden path exists.
- A commit that breaks a link the pusher can see (hop moved, deleted or narrowed) is refused until
  the link is updated or removed. If the pusher cannot see that link, the push goes through
  without mentioning it and the link leaves every facet.
- Changing, replacing or deleting a link masked for the pusher is refused as `unauthorized`, like any
  hidden path. A pusher whose facet shows the link can change it, even if other readers cannot see it.
- Merging a filtered pull request applies the same checks to the target branch.

### Projection, replay and reads

- A facet holds a link only when its whole chain resolves inside that same facet, under the root
  setting of the same upstream commit. Otherwise the link is absent, in the very commit that hides,
  moves or deletes the target. The mode `120000` and the target bytes are never rewritten.
- A push replays onto the full upstream tree, so masked links stay there untouched.
- The tree and file read APIs show a link as the file it leads to, resolved inside the caller's
  facet. A link that does not resolve gets the answer of a missing path.
- Pull request diffs show any change to a link as `Symbolic link change`, like submodules, without its
  target: a stored diff is served to every reader, also after later rights changes.
- `gfct validate` applies the same rules to a local folder.

## Consequences

- Without the setting, pushes behave exactly as before.
- Links already present upstream, which used to reach facets as they were, are now masked unless
  they satisfy the contract. This applies to commits projected from now on; a facet rebuilt from
  scratch also masks them in older commits, which gives those facet commits new identifiers.
- Changing the setting counts as a rights change, and applies from the commit that changes it.
- An existing rule still applies: one commit cannot change paths with different readers. A link and
  a target with different readers go in separate commits, the target first.
- `themis` can keep its 28 links if each leads to a file with wide enough readers. `ops-agent` must
  remove its absolute `.pdf-venv/bin/python3` link and create that environment during setup.

## Verification

- Unit tests of the contract in `acl`, of masking and replay in
  `server/crates/facet-engine/tests/symlink_tests.rs`, and end-to-end push and read tests in the
  gateway. Every test name contains `symlink`.
- Three bounded Kani proofs in `symlink.rs`: an accepted target is relative, clean and ends with a
  file name (4-byte targets); resolution never leaves the repository (5-byte targets); a chain is
  bounded and free of cycles (up to 3 links between 5 nodes). They do not prove the readers rule or
  the policy paths, which tests cover.

## Rejected alternatives

- **Accepting relative links in `push_policy.rs` alone.** Replay, projection and later rights
  changes would disagree and could expose a hidden target.
- **Absolute links, or links that leave the repository.** They break repository isolation.
- **A setting per folder.** A link's target may sit in another folder, governed by someone else.
- **Rewriting a broken link's target.** The upstream content would no longer be what was pushed.

## References

- [`controle-push`](../../openspec/specs/controle-push/spec.md)
- [`facet-engine`](../../openspec/specs/facet-engine/spec.md)
- [`format-permissions`](../../openspec/specs/format-permissions/spec.md)
