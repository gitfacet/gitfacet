# ADR-001 — Permission model: folder granularity, built-in `@all`, reserved `.org/`, no agents

**Status:** accepted, December 9, 2026. Replaces the corresponding sections of [`docs/archive/permissions-spec.md`](../archive/permissions-spec.md) (v2 format).

## Context

The historical v2 format (`files:`, `push_mode`, `history_on_grant`, `owners`, `@all` group defined by a file, `agent-*` accounts) showed several flaws during the PR #1 review ([archive](../archive/decisions-a-trancher.md), points 1 to 4):

1. A folder `admin` could delete a `.permissions` and make a hidden file public.
2. A file-only `admin` could not see the `.permissions` they had to modify.
3. `push_mode: pr` was accepted but ignored: an admin believed they were protecting a folder when they were not.
4. `@all` defined by a file could be emptied or hijacked.

The demo repository `etdej/git-acl-demo` still uses this v2 format.

## Decision

1. **Folder granularity only.** A `.permissions` describes a folder; to hide a file, you put it in a subfolder with `inherit: false`. The `files:` key is **refused at push time** with the `format` code (scenario M12c).
2. **Removed keys.** `push_mode`, `history_on_grant` and `owners` are refused at push time with the `format` code. The history shown after a grant is always cut at the date of the grant.
3. **Read compatibility.** The gateway keeps **reading** an existing v2 state (including `etdej/git-acl-demo`) without declaring it invalid. Only a push that adds or modifies these keys is refused.
4. **Built-in `@all`.** `@all` means any authenticated person. No file defines it; `.org/groups/all.yaml` is refused at push time (scenario A15c).
5. **Reserved `.org/`.** Only super-admins (`.org/admins.yaml`) modify `.org/`. `.org/` is readable by whoever reads the root `/`, and is never served alone: a view without any other folder answers 403.
6. **Folder without a local admin accepted.** A folder with `inherit: false` may have no local `admin` as long as `.org/admins.yaml` is not empty: the super-admins administer it.
7. **No agents for this batch.** The `agent-` prefix is reserved; `.org/agents.yaml` is refused at push time.

## Consequences

- The parser in `server/crates/acl` must distinguish "read" (tolerant to v2) from "accept at push time" (strict). Today, it still accepts `files:` and the removed keys, and treats `@all` as a file-defined group: these points remain to be done with the push.
- The editor schema ([`docs/permissions.schema.json`](../permissions.schema.json)) describes the strict format; the old one is archived ([`permissions-v2.schema.json`](../archive/permissions-v2.schema.json)).
- Specifications: [`format-permissions`](../../openspec/specs/format-permissions/spec.md), [`resolution-droits`](../../openspec/specs/resolution-droits/spec.md).

## Rejected alternatives

- **Keep `files:` while fixing the rules** (option B of point 1): semantic YAML diff, Git conflicts and more expensive josh filters, for a need covered by a subfolder.
- **Accept `push_mode: pr` with a warning**: the protection remains illusory as long as change requests do not exist.
- **`@all` defined by a file**: a super-admin could empty it by mistake and close the whole repository.
