# Improve CLI history-rewrite recovery UX

## Why

`gfct sync` already has a guarded Foundation 1 recovery contract, but users with more than one
local branch, linked worktrees, interrupted Git operations or dirty files still have to assemble a
safe recovery procedure themselves. History rewrites caused by permissions changes also need one
predictable server explanation that points directly to `gfct sync` without revealing which private
DAG condition was observed.

## Prerequisites and archive order

This change builds on the already-implemented, unarchived OpenSpec changes
`add-dag-merges-and-rewrite-recovery` (Foundation 1) and `add-main-governed-branches`
(Foundation 2). It MUST be archived after both prerequisite changes so archive reconciliation folds
its superseding CLI defaults (multi-branch default mode, default verified autostash, scoped reflog
expiration) and updated `controle-push` wording into canonical specs without requirement collisions.

## What changes

- Make an unqualified `gfct sync` synchronize every local branch in deterministic topological order,
  while retaining `--current` for the Foundation 1 single-branch JSON contract and `--all` as a
  compatible alias. Update CLI and web agent documentation to match the new default.
- Make verified autostash the default (`--no-autostash` opt-out), with explicit protection for
  active Git operations, interrupted recovery journals and conflicts after a branch moves.
- Rebase stacked local-only branches from their closest local ancestor without replaying duplicate
  commits, and synchronize clean linked worktrees in place.
- Add a pre-rebase guard, idempotent `gfct setup` and `gfct clone` integration so raw rebases stop
  before they touch files when a remote rewrite is proven.
- Add a local-first `gfct status` view and `gfct quarantine list|show|drop` commands.
- Scope `--purge-local` reflog expiration to synchronized refs and `HEAD` (never `--all` or
  `refs/stash`) while keeping the exclusive-clone (no additional worktrees) and quarantine safety
  guards.
- Use fixed, caller-independent push refusal and warning text (`run gfct sync and push again (shallow clone: git pull --rebase)` / `run gfct sync before your next push`) that preserves P-14, keeps shallow-clone recovery usable and never points full-clone rewritten checkouts back at a blocked `git pull --rebase`. Leave `Code::Merge` unchanged because `gfct sync` quarantines local merge commits.

## Capabilities

### Modified capabilities

- `cli` — multi-branch default synchronization, extended batch JSON vocabulary, verified autostash,
  stacked local-only branch replay, clean linked worktree sync, pre-rebase guard/setup/clone,
  local-first status, quarantine management and targeted purge.
- `controle-push` — uniform `gfct sync` wording for fast-forward, concurrent-head and changed-view
  outcomes while preserving P-14 opacity and leaving `Code::Merge` unchanged.

## Out of scope

This change does not alter ACL authorization, projection semantics, GitHub write predicates,
identity storage, token formats, or server-side branch policy. It does not make `gfct sync` push,
expose local paths or credentials in JSON, or promise physical erasure of objects retained by other
clones, refs or backups.
