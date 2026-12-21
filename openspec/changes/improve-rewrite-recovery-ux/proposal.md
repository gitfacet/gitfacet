# Improve CLI history-rewrite recovery UX

## Why

`gfct sync` already has a guarded Foundation 1 recovery contract, but users with more than one
local branch, linked worktrees, interrupted Git operations or dirty files still have to assemble a
safe recovery procedure themselves. History rewrites caused by permissions changes also need one
predictable server explanation that cannot reveal which private DAG condition was observed.

## What changes

- Make an unqualified `gfct sync` synchronize every local branch in deterministic topological order,
  while retaining `--current` and the compatible `--all` alias.
- Make verified autostash the default, with explicit protection for active Git operations,
  interrupted recovery journals and conflicts after a branch moves.
- Rebase stacked local-only branches from their closest local ancestor without replaying duplicate
  commits, and synchronize clean linked worktrees in place.
- Add a pre-rebase guard, idempotent setup and clone integration so raw rebases stop before they
  touch files when a remote rewrite is known.
- Add a local-first status view and quarantine list/show/drop commands.
- Keep purge local targeted and best effort, and preserve the closed Foundation 1 JSON and exit
  contracts.
- Use fixed, caller-independent push refusal and warning text that preserves P-14.

## Capabilities

### Modified capabilities

- `cli` — multi-branch synchronization, verified autostash, branch recovery, setup, status,
  quarantine management and targeted purge.
- `controle-push` — fixed wording for fast-forward, merge, concurrent-head and changed-view
  outcomes.

## Out of scope

This change does not alter ACL authorization, projection semantics, GitHub write predicates,
identity storage, token formats, or server-side branch policy. It does not make `gfct sync` push,
expose local paths or credentials in JSON, or promise physical erasure of objects retained by other
clones, refs or backups.
