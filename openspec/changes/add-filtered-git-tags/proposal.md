# Filtered Git tags

## Why

The gateway hides every tag and refuses every tag push. Teams that mark releases have to use the
upstream host directly, where folder permissions do not apply. Branches are already filtered under the
policy of `main` (`add-main-governed-branches`), so tags can follow the same authority.

## What changes

- Show a tag only to people who can see a change its commit brought, through a branch they already see.
- Rewrite annotated tags for each view, without their signature.
- Accept tag creation from people who could have written the commit, and tag moves and deletions from
  repository admins only.
- Bound the number of tags with `GITACL_MAX_TAGS` (default `5000`).
- List tags in the web API, the MCP connector (`list_tags`) and the CLI (`gfct tag list`).

**Behavior change:** `git clone` and `git fetch` now receive visible tags. The refusal hint for
unsupported refs now names both branches and tags.

## Capabilities

### Modified capabilities

- `vue-filtree` — tag visibility, projection, limit, web and MCP reads.
- `controle-push` — tag creation, move, deletion and accepted content.
- `facet-engine` — tag inputs and mappings shared across branches.
- `cli` — `gfct tag list`.

## Out of scope

Releases and their files, signature verification, permissions on tag names, several tags in one push,
`refs/notes/*`, a tag page in the web app, and tags for CI jobs.
