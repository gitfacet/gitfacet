# History-rewrite recovery UX design

## Scope and invariants

This change extends the Foundation 1 recovery protocol and the main-governed branch contract. It
never changes ACL authorization, projection semantics, identity storage or the gateway's conditional
write. The design has six invariants.

1. A sync run snapshots all local branch tips before any branch is changed and uses one common lock.
2. A branch is installed only from a candidate that passed replay, ancestry, authorization and
   quarantine checks. A failed verification leaves the original ref recoverable.
3. Dirty work is preserved by an exact stash OID. No failed, conflicting or unverified stash is
   dropped.
4. JSON is a stable protocol. Current mode keeps the Foundation 1 object, all mode adds only the
   documented version, mode, batch and branch envelope, and neither mode leaks paths or secrets.
5. A pre-rebase guard makes a proven remote rewrite fail before Git mutates an index or worktree.
6. Push wording is selected from fixed outcome constants without a write-lock DAG-cause walk.

## Sync mode selection and branch graph

The parser treats no mode as `all`. `--all` is accepted and has no additional behavior. `--current`
selects the checked-out branch and serializes the Foundation 1 fields
`version`, `status`, `exit`, `transition`, `old_remote`, `new_remote`, `replayed`,
`quarantine_ref`, `action` and `purge`. All mode emits
`{version: 1, mode: "all", status, exit, purge, branches: [...]}`. A branch item uses the same
closed status and exit vocabulary and is redacted before serialization.

Before work begins, sync records `pre_tips` for every local branch and parses
`git worktree list --porcelain -z`. Tracked branches use their configured merge ref. A local-only
branch has neither `branch.<B>.remote` nor `branch.<B>.merge`. If its pre-sync tip descends from a
local parent, the closest parent minimizes `P..B` and breaks ties by tracked, default, then lexical
name. Parent branches run first. A successful parent transition from `P_old` to `P_new` against
fresh tip `N` lets the child replay only `P_old..B_old` in an isolated detached worktree. The child
runs `replay-check` against `N`, requires `verified_candidate`, and retains quarantine protections.
A failed parent leaves the child unchanged and gives it a waiting result. With no local ancestor,
the existing `<common>/gitfacet/rewrites.json` ledger remains the fallback.

A linked worktree is a direct target only when it exists, is clean, has no active Git operation and
has no ignored-file collision. Otherwise its branch gets `skipped_worktree`, exit 2 and
action `sync_in_worktree`. Human output may give `cd <path> && gfct sync`. JSON removes the path.

## Verified autostash protocol

Unless `--no-autostash` is supplied, sync detects active markers before fetching. The markers are
`rebase-merge`, `rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG`,
`sequencer` and `index.lock`. An active marker always returns exit 3 with status `dirty` and
operation-specific abort guidance. A pending recovery journal also prevents automatic stashing.
`--no-autostash` returns the same exit before fetch for staged, unstaged or untracked work and
creates no stash.

For eligible dirty work, sync creates one tagged stash with `--include-untracked` and records its
exact commit OID. An unchanged or ahead branch, or a run that stops before installation, applies
`git stash apply --index <oid>` and drops only that exact entry. When the current branch moves to
candidate, sync first tests an indexed apply in an isolated detached worktree at candidate. A
non-index apply is a fallback only when the index cannot be represented. Only a clean dry-run may
be applied in the user's checkout. A conflict leaves the checkout clean at candidate, retains the
stash in `refs/stash`, returns exit 3 with `action: "apply_stash"` or another explicit non-zero
result, and prints `git stash show -p` and `git stash pop`. No failure path drops the stash.

## Guard, setup and status

`gfct internal pre-rebase-guard [upstream] [branch]` returns immediately when
`GITFACET_ALLOW_RAW_REBASE=1`, or when `origin` is not a GitFacet gateway origin unless
`gitfacet.guard=true` is set. It resolves `target` from upstream and source from branch, defaulting
source to `HEAD`. Before index or worktree access, it blocks when `git merge-base` has no common
ancestor, or when tracking reflog or a saved sync anchor proves `old -> new` is non-fast-forward,
source descends from old and old is not an ancestor of target. It writes the three-line fixed
message to stderr and exits 1. Ordinary linear pulls and local rebases exit 0.

`gfct setup [--force]` resolves the common hooks directory through `core.hooksPath`, writes an
idempotent executable `pre-rebase` hook with marker `# managed-by: gfct pre-rebase-guard` and Unix
mode `0755`, and invokes `gfct internal pre-rebase-guard "$@"`. It refuses an unowned hook without
force and prints the one-line manual snippet. It never replaces Husky, pre-commit or other user
hooks. `gfct clone <url> [directory] [-- <git-clone-args>...]` runs Git clone and setup in the new
checkout.

`gfct status` reads local state only by default. It reports operation markers, dirty summary,
guard status, auth binding, active quarantines and branch states. `--remote` uses read-only
`git ls-remote --heads origin` and never fetches or mutates refs. JSON contains no secrets or local
paths.

## Quarantine and purge

New quarantine manifests may include a full `branch` ref. Readers accept old manifests without it.
List exposes short ID, branch when known, commit count, reason, blocked positions and a show hint.
Show resolves exact ID, unique prefix or unique branch, includes old/new tips, `[BLOCKED]` commits,
changed paths and recovery commands, and allows `--patch` only for human output. Drop removes only
verified `refs/gitfacet/quarantine/<id>`, `refs/gitfacet/quarantine-base/<id>`, the manifest and
matching `pause-*.json`. It never removes a user branch.

`--purge-local` first rejects unresolved quarantines, a recovery journal, alternates, symlinked or
environment-overridden object stores, dirty worktrees or an un-restored stash with exit 9. On
success it releases verified `refs/gitfacet/backup/*`, expires unreachable reflogs only for
`HEAD`, synchronized local refs and their origin tracking refs, then runs `git gc --prune=now`.
It never uses `--all`, touches `refs/stash`, expires unrelated user reflogs or deletes a
quarantine. Erasure of downloaded blobs is cooperative and best effort because other clones, refs
or backups may retain them.

## Gateway wording and P-14

The `controle-push` delta retains the fast-forward-only default branch and constrained non-default
force-with-lease predicate. It changes only fixed explanation text. `Code::FastForward` uses
`run gfct sync (or git pull --rebase) and push again`. `Code::Merge` uses
`redo your work with gfct sync (or git pull --rebase)`. `MAIN_MOVED` uses
`main changed during the push: run gfct sync (or git pull --rebase) and push again`.
`VIEW_DIFFERS` uses
`git-acl: warning: push accepted, but your view of the written commit differs from the commit you
pushed (for example after a permissions change): run gfct sync before your next push`.

The gateway does not distinguish an ordinary advance, revocation rewrite or non-default rewrite
rejection in protocol text. It does not walk a cause-specific DAG under the write lock. Existing
lease, authorization, read-back and uncertainty rules remain authoritative.

## Verification plan

- Validate the OpenSpec change in strict mode and run `git diff --check`.
- Exercise current and all JSON schemas with every Foundation 1 exit from 0 through 9.
- Cover active Git markers, exact stash restoration, isolated conflict dry-runs and purge refusal.
- Cover stacked branch tie-breaking, parent failure, linked worktree skips and path redaction.
- Cover guard installation, guard blocks for unrelated roots and partial rewrites, setup force rules,
  status local/remote behavior and quarantine backward compatibility.
- Assert all four gateway strings and P-14 equivalence across ordinary, rewritten, concurrent and
  permissions-changed outcomes.
