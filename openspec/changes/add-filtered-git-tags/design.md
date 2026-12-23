# Design

[ADR-031](../../../docs/adr/ADR-031-filtered-git-tags.md) records the decision, the accepted signals and
the rejected alternatives. This document maps it to the code.

## Code map

| Part | File |
| --- | --- |
| Visibility, rewriting, listing, fetching | `server/crates/facet-engine/src/tags.rs` |
| Access to the upstream listing | `PolicyStore::tags` and `fetch_tag_objects` in `server/crates/core/src/traits.rs` |
| Caller's tags, upload staging, signed endpoint | `server/crates/gateway/src/tags.rs` |
| Push rules | `server/crates/gateway/src/push/tags.rs` |
| Advertisement lines | `server/crates/gateway/src/pktline.rs` |
| Limit | `max_tags` in `server/crates/gateway/src/limits.rs` |
| Web API | `web/app/api/v1/workspaces/[workspace]/repos/[repoId]/tags/route.ts` |
| MCP tool | `list_tags` in `web/lib/mcp.ts` |
| CLI | `cli/src/tags.rs` |

## Reading

1. Resolve the caller and their visible branches, as every request already does.
2. List the upstream tags, including the commit each annotated tag peels to. No object is fetched.
3. Above `GITACL_MAX_TAGS`, stop: no tag is served.
4. Keep the tags whose commit is in `main.git` and reachable from a visible branch. Look up the facet
   commit (`m2f`), drop it when it equals the first parent's, when it has no file, or when no advertised
   facet tip reaches it.
5. Fetch the missing annotated tag objects of visible tags only, by id, under
   `refs/gitfacet/tag-objects/` in `main.git`.
6. Rewrite. An object that is missing, corrupt, too long, or does not lead to the listed commit hides
   its tag.

An upload that asks for a tag runs in a temporary repository that contains only the requested tips. A
separate pool of 64 slots serves these uploads, because an ordinary `git clone` asks for every tag.

## Writing

Under the repository write lock: read the policy, answer non-admins for a move or deletion before
looking at the tag, list the upstream tags, then check the pack (at most one object). The facet commit is
translated by walking back to the upstream commit that produced it, then goes through the same visibility
function as a read. The changed paths are compared with every parent, without rename detection, and each
needs `write`. Only then are the name and the limit checked.

The tag object is rebuilt in a second repository that never contains client objects, and pushed from
there with an exact lease. The policy head is read again just before the write. A tag has no history, so
a read-back value other than the expected one never proves success: the answer is a refusal when the
upstream rejected the write, otherwise "push outcome unknown".

## Failures

| Failure | Reads | Pushes |
| --- | --- | --- |
| Upstream tag listing fails | Branches served, no tag, alert | 503 |
| Some tag objects cannot be fetched | Their tags are missing, alert | Same rule for the tag being moved |
| More tags than the limit | Branches served, no tag, alert | Creation refused |
| Policy unavailable | 503, as today | 503, as today |

The signed endpoint and the web route report a failure as an error, never as an empty list.
