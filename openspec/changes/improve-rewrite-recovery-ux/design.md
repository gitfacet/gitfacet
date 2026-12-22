# History-rewrite recovery UX design

## Scope, prerequisites and invariants

This change builds on the shipped, unarchived `add-dag-merges-and-rewrite-recovery` and
`add-main-governed-branches` changes and must be archived after both. It never changes ACL
authorization, projection semantics, identity storage or the gateway's conditional write. Six
invariants govern the design:

1. A sync run snapshots all local branch tips before any branch is changed and uses one common lock.
2. A branch is installed only from a candidate that passed replay, ancestry, authorization and
   quarantine checks. A failed verification leaves the original ref recoverable.
3. Dirty work is preserved by an exact stash OID. No failed, conflicting or unverified stash is
   dropped.
4. JSON is a stable, enumerated protocol. Current mode keeps the Foundation 1 object; all mode uses
   the batch envelope with explicit batch statuses; neither mode leaks filesystem paths or secrets.
5. A pre-rebase guard makes a proven remote rewrite fail before Git mutates an index or worktree.
6. Push wording is selected from fixed outcome constants without a write-lock DAG-cause walk.

## Sync mode selection, status vocabulary and branch graph

The parser treats no mode as `all`. `--all` is accepted as a compatible no-op alias. `--current`
selects only the checked-out branch and emits the Foundation 1 single-branch object:
`version`, `status`, `exit`, `transition`, `old_remote`, `new_remote`, `replayed`,
`quarantine_ref`, `action` and `purge`.

Default (`all`) `--json` emits `{version: 1, mode: "all", status, exit, purge, branches: [...]}`.
Because flipping no-mode `gfct sync --json` changes the top-level JSON shape for existing callers,
`cli/README.md`, `web/lib/docs/agent-skill.ts`, `web/lib/docs/llm-guide.ts` and
`web/lib/docs/agent-skill.test.ts` are updated in lockstep to document `--current --json` for the
single-branch contract and `gfct sync --json` for the batch envelope.

Closed status, exit and action vocabulary:
- Single-branch (`--current`) preserves Foundation 1 exits 0–9 and statuses (`unchanged`, `ahead`,
  `fast_forwarded`, `realigned`, `rebased` -> 0; `error` -> 1; `unsupported` -> 2; `dirty` -> 3;
  `quarantined` -> 4; `base_unknown` -> 5; `access_unavailable` -> 6; `retry_later` -> 7;
  `recovery_required` -> 8; `purge_incomplete` -> 9). When an autostash conflict leaves changes in
  `refs/stash`, status is `dirty` (exit 3) with `action: "apply_stash"` (instead of `save_work`).
- All-mode (`mode: "all"`) top-level `status` is `"ok"` (exit 0), `"incomplete"` (one or more
  branch items exited non-zero without a global pre-flight failure), or the global failure status
  from the single-branch vocabulary. Batch `exit` is the maximum numeric exit across all branch
  items and any global failure.
- All-mode per-branch `status` uses the single-branch vocabulary plus exactly two batch-only
  statuses, both exit 2:
  - `skipped_worktree` (`exit: 2`, `action: "sync_in_worktree"`) when a branch is checked out in
    another linked worktree that is missing, dirty, has an active Git operation or collides with
    ignored files.
  - `skipped_parent` (`exit: 2`, `action: "fix_parent"`) when a stacked local-only branch's
    selected local parent did not exit 0.

Before work begins, sync records `pre_tips` for every local branch and parses
`git worktree list --porcelain -z`. Tracked branches use their configured merge ref. A local-only
branch has neither `branch.<B>.remote` nor `branch.<B>.merge`. If its pre-sync tip strictly
descends from another local branch `P` (or equals `P` when `P` is tracked or the default branch),
it selects the closest ancestor `P` minimizing commits in `P..B`, breaking ties by tracked,
default, then lexical order. Parent branches run first. A successful parent transition from `P_old`
to `P_new` against fresh remote tip `N` lets the child replay only `P_old..B_old` onto `P_new` in
an isolated detached worktree, running `replay-check` against `N`, `verified_candidate` and full
quarantine checks. Check additions for collisions and edit/delete sources for presence
against `P_new`, which may include files just created by the parent. Send both sides of
renames together to the gateway using only the published tip `N`. Absent destinations
use the nearest visible directory's rights and readers as in Foundation 1.
A failed parent leaves the child unchanged with `skipped_parent` (exit 2,
`action: "fix_parent"`). With no local ancestor, `<common>/gitfacet/rewrites.json` remains the
fallback against the default branch.

A linked worktree is an in-place installation target only when it exists on disk, is clean, has no
active Git operation and has no ignored-file collision. Otherwise its branch receives
`skipped_worktree` (exit 2, `action: "sync_in_worktree"`). Human guidance may include
`cd <path> && gfct sync`; JSON omits all filesystem paths.

## Verified autostash protocol

Sync always detects active Git markers before stashing or fetching: `rebase-merge`, `rebase-apply`,
`MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG`, `sequencer` and `index.lock`. An
active marker returns exit 3 (`dirty`, `action: "save_work"`) with operation-specific abort
guidance (`git rebase --abort && gfct sync`, `git merge --abort && gfct sync`,
`git cherry-pick --abort && gfct sync`, `git revert --abort && gfct sync`). A pending recovery
journal also prevents automatic stashing. `--no-autostash` refuses any staged, unstaged or
untracked changes before fetch with exit 3 (`dirty`, `action: "save_work"`) and creates no stash.

For eligible dirty work under default `--autostash`, sync creates one tagged stash with
`--include-untracked` and records its exact commit OID. If the checked-out branch does not move
(unchanged, ahead, or stopped before installation), sync applies `git stash apply --index <oid>`
and drops only that exact verified stash entry. When the checked-out branch moves to candidate `C`,
sync first tests an indexed apply in an isolated detached worktree at `C` (falling back to a
non-index apply only if the staged index cannot be represented cleanly without conflicts). Only a
clean isolated dry-run may be applied in the user's checkout and dropped by exact OID. If the
isolated apply conflicts (for example on a revoked tracked file), sync leaves the checkout clean at
`C`, keeps the stash intact in `refs/stash`, exits 3 (`dirty`, `action: "apply_stash"`), and prints
`git stash show -p` and `git stash pop`. No failure path drops the stash.

## Guard, setup, clone and status

`gfct internal pre-rebase-guard [upstream] [branch]` exits 0 immediately when
`GITFACET_ALLOW_RAW_REBASE=1`, or when `origin` is not a configured GitFacet gateway origin unless
`gitfacet.guard=true` is set. It resolves `target` from `upstream` and `source` from `branch`
(defaulting to `HEAD`). Before Git mutates the index or worktree, it exits 1 when `git merge-base`
finds no common ancestor, or when the tracking reflog or saved sync anchor proves a
non-fast-forward remote transition `old -> new` (`!is_ancestor(old, new)`) where `source` descends
from `old` and `old` is not an ancestor of `target`. On block it prints three exact stderr lines:
`gitfacet: remote history was rewritten (permissions changed).`,
`Rebase stopped before touching your files.`, and `Run: gfct sync`. Ordinary linear pulls and local
rebases exit 0.

`gfct setup [--force]` installs `<common>/hooks/pre-rebase` (marker
`# managed-by: gfct pre-rebase-guard`, Unix mode `0755`). To avoid breaking IDEs, GUIs or cron
environments where `gfct` is not on `PATH`, the hook embeds the shell-quoted absolute path of the
running `gfct` binary (just like the credential helper), falls back to `command -v gfct` if the
binary moved, and exits `0` if neither is executable so a missing binary never aborts ordinary Git
rebases. If `core.hooksPath` is configured to a custom directory, or if an unowned `pre-rebase`
hook already exists without `--force`, `gfct setup` does not overwrite it and instead prints the
exact one-line manual snippet to add. It never modifies Husky, pre-commit or other user hooks.
`gfct clone <url> [directory] [-- <git-clone-args>...]` runs `git clone` and then runs `gfct setup`
in the new checkout.

`gfct status [--remote] [--json]` is local-first and network-free by default. It reports active
operation markers, dirty working-tree counts, guard status (`installed`, `missing` or
`custom_hooks_path`), auth binding status, active quarantines and each local branch's state
(`up_to_date`, `ahead`, `behind`, `diverged`, `rewrite_suspected`, `local_only`, `quarantined`,
`worktree`, `unsupported`). `--remote` runs read-only `git ls-remote --heads origin` without
fetching or mutating any ref. JSON contains no secrets or local filesystem paths.

## Quarantine and targeted purge

New quarantine manifests add optional `"branch"` (full ref name, e.g. `refs/heads/feat/hr-fix`);
readers remain backward-compatible with older manifests lacking `"branch"`. `gfct quarantine list`
shows short ID, branch when known, commit count, human-readable reason, blocked positions and a
`show` hint. `gfct quarantine show <target> [--patch] [--json]` resolves exact ID, unique ID prefix
or unique branch name, prints old/new tips, commits with `[BLOCKED]` markers and changed paths,
recovery commands (`git cherry-pick`, `git branch private-review`, `gfct quarantine drop`), and
restricts `--patch` to human output. `gfct quarantine drop <target> [--all]` removes only verified
`refs/gitfacet/quarantine/<id>`, `refs/gitfacet/quarantine-base/<id>`, `<id>.json` and matching
`pause-*.json`, never removing any `refs/heads/*` branch.

`--purge-local` keeps Foundation 1's exclusive-clone safety guard: it exits 9 (`purge_incomplete`)
whenever any additional linked worktree exists (`worktree count > 1`), or whenever an unresolved
quarantine, recovery journal, shared object store (`alternates`, symlinked objects, or object-dir
env override), dirty worktree or un-restored autostash remains. Retaining the single-worktree guard
is required because `git gc --prune=now` operates on the shared object store across all worktrees.
When allowed, purge releases only verified `refs/gitfacet/backup/*` pins, runs
`git reflog expire --expire-unreachable=now` scoped strictly to `HEAD`, synchronized local branch
refs and their `origin` tracking refs (never `--all`, never touching `refs/stash` or unrelated
user reflogs), then runs `git gc --prune=now`. Erasure of already-downloaded blobs remains
cooperative and best effort.

## Gateway wording and P-14

The `controle-push` delta adds `Uniform sync refusal and warning wording` without replacing
`Fast-forward only` clauses from canonical specs or `add-main-governed-branches`, changing only
fixed explanation constants without a write-lock DAG-cause walk or P-14 weakness:
- `Code::FastForward`: `run gfct sync and push again (shallow clone: git pull --rebase)`
- `MAIN_MOVED`: `main changed during the push: run gfct sync and push again (shallow clone: git pull --rebase)`
- `VIEW_DIFFERS`: `git-acl: warning: push accepted, but your view of the written commit differs from the commit you pushed (for example after a permissions change): run gfct sync before your next push`

`Code::Merge` intentionally stays `redo your work with git pull --rebase`: `gfct sync` quarantines
local merge commits (`unsupported_local_history`), whereas `git pull --rebase` linearizes them when
upstream was not rewritten and is safely intercepted by `pre-rebase-guard` if upstream was
rewritten. Naming `(shallow clone: git pull --rebase)` keeps shallow-clone recovery usable (since
`gfct sync` exits 2 `unsupported` on shallow clones and prints shallow-specific guidance) while
never recommending raw `git pull --rebase` for full clones.

## Verification plan

- Validate the OpenSpec change in strict mode and run `git diff --check`.
- Exercise `--current --json` and default `all` `--json` across every exit code 0–9 plus
  `skipped_worktree`, `skipped_parent` and `apply_stash`, verifying zero path/secret leaks.
- Cover active Git markers, exact stash-OID restoration, isolated conflict dry-runs, stacked branch
  tie-breaking, parent failure, clean linked worktree sync and dirty linked worktree skips.
- Cover `pre-rebase-guard` (unrelated roots, partial rewrites via reflog/anchor, normal linear
  pulls, `GITFACET_ALLOW_RAW_REBASE=1`, non-GitFacet origins), `gfct setup` (`--force`,
  `core.hooksPath`, unowned hooks), `gfct clone`, `gfct status` (local and `--remote`),
  `gfct quarantine` (including legacy manifests without `branch`), and targeted `--purge-local`
  (preserving `refs/stash` and unrelated reflogs, refusing additional worktrees and quarantines).
- Assert updated gateway strings and P-14 equivalence across Rust unit/integration tests,
  `tests/e2e/core/`, `web/lib/server/repo-write.test.ts` and updated CLI/web agent docs.
