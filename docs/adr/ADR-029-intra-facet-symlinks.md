# ADR-029 — Opt-in strictly intra-facet symbolic links

## Status

**Accepted, December 22, 2026.** Proposed on December 21, 2026. Links to a folder were added on
December 23, 2026. Links stay refused in every repository whose root `.permissions` does not opt in.

## Context

OVRSEA repositories use relative symbolic links extensively. The observed `themis` repository has
28 symlinks, all relative and intra-repository. `ops-agent` has 17, including 16 relative
intra-repository links and one absolute escape from `.pdf-venv/bin/python3` to `/usr/bin/python3`.
Many of them lead to a folder, so that several coding agents share one set of skills: this
repository has seven, such as `.claude/skills/openspec -> ../../.agents/skills/openspec`.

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
| Hops | each one is a regular file, a valid link or the folder described below; a submodule or a missing path is refused |
| Chain | at most 8 links, no cycle |
| Readers | `readers(link) ⊆ readers(hop)` for every hop |

A link is never followed through a folder: a target such as `linked-folder/file.md` is a missing
path.

### Links to a folder

What is behind a link to a folder changes with each file added there, without the link changing. So
a folder must meet stricter rules than a file, chosen so that no later change below it can go
unnoticed:

| Rule | Bound |
| --- | --- |
| Chain | the link leads straight to the folder, never through another link |
| Content | the folder is not empty, and everything below it, at any depth, is a regular file |
| Refused below it | a symbolic link, a submodule, a `.permissions` (even one that changes nothing), a `.gitfacet/ci.yaml`, a GitHub workflow file, in any case or Unicode form |
| Rules | no `.permissions` in force at the folder or below it; on another branch than `main`, those of `main` count |
| Readers | `readers(link) = readers(folder)`: exactly the same people, not only a subset |
| Written form | no trailing slash, and the target ends with a name: `.`, `..` and `skills/` are refused |

Without a `.permissions` inside, one set of readers covers the whole folder, including the files
still to come. Without a link inside, walking the folder cannot loop or leave it, and a link cannot
lead to a folder that holds it.

### Push

- Links are checked against the full tree each commit produces, not only the files the pusher sees.
- On `main`, the setting of the tree the commit produces decides, so one push can turn it on and add
  the first links. On another branch, both `main` and that branch must have it on.
- A badly written target is refused with its reason. A target that is missing, hidden, neither a file
  nor an accepted folder, looping, too far or readable by other people always gets the same sentence,
  so a refusal never says whether a hidden path exists.
- A commit that breaks a link the pusher can see (hop moved, deleted or narrowed) is refused until
  the link is updated or removed. For a linked folder, this includes emptying it, adding a
  `.permissions`, a link, a submodule or a CI file below it, and changing the readers of one side
  only. If the pusher cannot see that link, the push goes through without mentioning it and the link
  leaves the facets that can no longer resolve it.
- Changing, replacing or deleting a link masked for the pusher is refused as `unauthorized`, like any
  hidden path. A pusher whose facet shows the link can change it, even if other readers cannot see it.
- Merging a filtered pull request applies the same checks to the target branch.

### Projection, replay and reads

- A facet holds a link only when its whole chain resolves inside that same facet, under the root
  setting of the same upstream commit. Otherwise the link is absent, in the very commit that hides,
  moves or deletes the target. The mode `120000` and the target bytes are never rewritten.
- A link to a folder also needs the rule of the facet to select that whole folder, whatever it may
  hold: nothing at or below it is excluded, even a path that does not exist yet. The engine reads
  this from the rule, not by comparing the facet with the upstream tree. A commit that only touches
  hidden paths is not projected, so such a comparison would depend on which commits were skipped.
- A push replays onto the full upstream tree, so masked links stay there untouched.
- The tree and file read APIs show a link as the file it leads to, resolved inside the caller's
  facet. A link that does not resolve gets the answer of a missing path.
- These APIs do not list a link to a folder, and answer for it and for any path through it as for a
  missing path. The folder is listed once, under its own name: the only place where its files can be
  edited or given other rights. A Git clone or fetch does hold the link.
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
- `themis` can keep its 28 links if each leads to a file with wide enough readers, or to a folder that
  meets the rules above. `ops-agent` must remove its absolute `.pdf-venv/bin/python3` link and create
  that environment during setup.
- A folder that itself holds a link cannot be linked, even when that inner link is valid. Such a
  repository must link its entries one by one, or replace the inner link by the files.
- Refusing a link to a folder the pusher can partly read may suggest that something in it is hidden,
  since what they see looks acceptable. The refusal names nothing, and is the same as for a missing
  target. Accepting the link instead would show some readers an incomplete folder as if it were whole.
- Giving a linked folder rules of its own takes two steps for someone who sees the link: remove the
  link, then add the `.permissions`.

## Verification

- Unit tests of the contract in `acl`, among them an exhaustive comparison of "this rule selects the
  whole folder" with the paths the rule selects one by one; tests of masking and replay in
  `server/crates/facet-engine/tests/symlink_tests.rs`, and end-to-end push and read tests in the
  gateway. Every test name contains `symlink`.
- Three bounded Kani proofs in `symlink.rs`: an accepted target is relative, clean and ends with a
  name (4-byte targets); resolution never leaves the repository (5-byte targets); a chain is
  bounded and free of cycles (up to 3 links between 5 nodes). They do not prove the readers rule, the
  policy paths or the content of a linked folder, which tests cover.

## Rejected alternatives

- **Accepting relative links in `push_policy.rs` alone.** Replay, projection and later rights
  changes would disagree and could expose a hidden target.
- **Absolute links, or links that leave the repository.** They break repository isolation.
- **A setting per folder.** A link's target may sit in another folder, governed by someone else.
- **Rewriting a broken link's target.** The upstream content would no longer be what was pushed.
- **Links to a folder with wider readers than the link**, as for files. The link would stay valid
  while the two sides drift apart, and each later rule would have to be compared at every depth.
- **Valid links inside a linked folder.** Accepting them means checking for cycles across folders and
  comparing readers for every nested target, for a rare case.
- **Listing a linked folder a second time in the read APIs.** Each link would multiply the entries, and
  editors would offer to change rights at a path where no `.permissions` can exist.

## References

- [`controle-push`](../../openspec/specs/controle-push/spec.md)
- [`facet-engine`](../../openspec/specs/facet-engine/spec.md)
- [`format-permissions`](../../openspec/specs/format-permissions/spec.md)
