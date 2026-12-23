# ADR-031 — Filtered Git tags governed by the default branch

## Status

**Proposed, December 22, 2026.** Implemented by the change
[`add-filtered-git-tags`](../../openspec/changes/add-filtered-git-tags/proposal.md), on top of
[ADR-024](ADR-024-main-governed-branches.md).

## Context

The gateway hid every tag and refused every tag push. Teams that mark releases had to use the
upstream host directly, where the folder permissions do not apply.

A tag is harder to filter than a branch. It can point at any object: a commit nobody else may see, a
commit no branch reaches, a file, a folder. Its name, its message and its mere existence are
information. An annotated tag is an object of its own that contains the id of the upstream commit,
and its signature covers that id. And a tag has no history, so moving one leaves no trace.

"Main" below means the configured default branch.

## Decision

### Visibility

The permissions on main are the only authority. A caller sees a tag when all of these hold:

1. The tag finally points at a commit present in the reference repository. Tags on files, folders,
   and missing or corrupt objects are ignored.
2. That commit is reachable from a branch the caller already sees.
3. The commit has a facet commit in the caller's view, with at least one visible file.
4. The commit brought a change the caller can see: its facet commit differs from the one of its
   first parent. Otherwise the tag would announce that a hidden commit exists.
5. The facet commit is reachable from a branch tip advertised to the caller.

Points 2 and 5 mean that a tag never makes an object reachable that the visible branches do not
already expose. A tag that fails any point is absent: not advertised, and its object id gets the same
refusal as an id that does not exist. A revocation on main applies to tags on the next request.

### Projection

- A lightweight tag points directly at the facet commit.
- An annotated tag becomes a new tag object: `object` is the facet commit, `type` is `commit`, `tag`
  is the ref name, then the original `tagger` line and message. The same input always gives the same
  bytes, hence the same id for all readers who share the same view.
- PGP and SSH signatures are removed. They cover the upstream commit id, so they cannot be valid once
  the target changes. Serving a broken signature would be worse than serving none.
- A message longer than 64 KiB hides the tag, instead of cutting the message silently.

Facet repositories still hold no tag ref. The gateway writes the visible tags into the temporary
repository of each upload that asks for one.

### Pushes

One ref command per push, as for branches. The name must be a valid Git ref name.

| Operation | Who | Conditions |
|---|---|---|
| Create | A root administrator, or someone with `write` on every path the commit changed | The commit is visible to the caller, the name is free, and the repository is below the limit |
| Move, delete | Root administrators only | The old value equals the tag the caller currently sees |

The gateway translates the facet commit back to the upstream commit that produced it. It never
forwards an object from the client: it builds the upstream tag object itself, from the validated
message and the date of the tagger line. A push may carry the tag object and nothing else, so a commit
must be on a visible branch before it can be tagged. If the client signed the tag, the push succeeds
with a warning that the signature was removed.

The name and email of the tagger are declared by the client, like the author of a commit. The gateway
replaces them with the authenticated identity, by the same rule as for commits (Q-67), and keeps the
date. When that changes the tag, its id changes too, and the push succeeds with a warning that gives
the recorded identity and the command that replaces the local copy. A tag already upstream keeps its
tagger. A lightweight tag has no tagger: the audit event of the gateway log
([observability](../observability.md#audit-event)) says who created it, and who moved or deleted any
tag.

Each upstream write uses an exact expected value, then an uncached read-back, exactly like a branch
write. `refs/notes/*` and all other namespaces stay refused.

### Limit

`GITACL_MAX_TAGS` (default `5000`) bounds the cost of a listing. At the limit, creation is refused.
Above it, which only a direct upstream write can cause, no tag is served and an alert is logged.
Branches are not affected. Serving the first 5000 would make the visible set depend on hidden names.

### Other readers

The signed endpoint `POST /internal/facet/tags` returns the caller's tags to the web app. The web route
`GET /api/v1/workspaces/<workspace>/repos/<repoId>/tags` and the MCP tool `list_tags` use it, and never
read tags from GitHub. `gfct tag list` reads the Git advertisement, which is already filtered. CI job
credentials receive no tag.

## Consequences

Clones and fetches receive the visible tags with standard Git commands. Each advertisement needs one
more upstream request, because a cached list would delay the effect of a deletion. If that request
fails, branches are still served without tags and an alert is logged.

People should know these limits:

- `git push --tags` with several tags is refused: push them one by one.
- A tag's id differs between people with different views, and from the upstream id.
- When hidden commits follow the visible tip, a tag pushed on that tip lands on the upstream commit
  that produced it, not on the later hidden ones.
- A tag on a commit with no change, or only hidden changes, is not listed, even for an administrator
  who cannot see those changes.
- Someone whose clone is behind main after a permission change must fetch before tagging.

### What tags still reveal

These signals are accepted. None gives a hidden path, id, message or identity.

- **Name collision.** Creating a tag whose name is already used by a hidden tag answers "this tag name
  cannot be used". Tag names share one upstream namespace, so this cannot be avoided. Only a caller who
  could have created the tag gets this answer, and creations are limited per hour.
- **Files the caller cannot write.** Refusing a tag on a visible commit tells the caller that the commit
  also changed something they cannot write, possibly hidden. The refusal does not say which case applies:
  the same text covers an unknown commit.
- **Tag count.** "Tag limit reached" reveals the total number of tags, once, to an authorized caller.
  The disappearance of all tags tells every reader that the limit was exceeded.
- **Words chosen by the author.** The name and message of a visible tag are shown as written, along with
  the tagger's name and email. A release note that quotes a hidden document is visible to everyone who
  sees the tag.
- **Timing.** Hidden tags add some work to a listing. Response time is not constant.

## Rejected alternatives

- **Advertise every tag name, filter only the objects.** Names such as `acquisition-acme` are themselves
  confidential.
- **Keep the signature.** It would never verify, and it would contain a value derived from the upstream
  commit.
- **Let writers move tags.** Nothing records the previous value, so a mistake or an abuse would be
  invisible. Administrators keep that power.
- **Permissions on tag names.** A second permission system beside folders, with no request for it.
- **Store projected tags in facet repositories.** They would need invalidation on each permission change.
  Computing them per request keeps revocation immediate.

## References

- [ADR-024 — Main-governed multi-branch support](ADR-024-main-governed-branches.md)
- [ADR-019 — Repository admins from root permissions](ADR-019-repository-admins-from-root-permissions.md)
- [`add-filtered-git-tags` design](../../openspec/changes/add-filtered-git-tags/design.md)
