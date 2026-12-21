# Spec Delta

## ADDED Requirements

### Requirement: Multi-branch default synchronization
Extending unarchived Foundation 1 and Foundation 2 sync contracts (reconciled at archive after both
prerequisites), unqualified `gfct sync` SHALL synchronize all local branches in deterministic
topological order while keeping single-lock serialization, origin/profile binding, bounded waits and
no-push behavior. `--current` SHALL sync only the checked-out branch, and `--all` SHALL remain a
compatible no-op alias.

#### Scenario: default mode synchronizes every local branch
- **GIVEN** the repository has tracked branches `main` and `feat/a` plus local-only `feat/b`
- **WHEN** the user runs `gfct sync` without a mode flag
- **THEN** sync snapshots all three tips, orders their work deterministically and reports one result for each branch without pushing

#### Scenario: current mode synchronizes only the checked-out branch
- **GIVEN** the checkout is on `feat/a`
- **WHEN** the user runs `gfct sync --current --json`
- **THEN** only `feat/a` is synchronized and the output keeps the Foundation 1 single-branch JSON object (`version`, `status`, `exit`, `transition`, `old_remote`, `new_remote`, `replayed`, `quarantine_ref`, `action`, `purge`)

#### Scenario: shallow clone gives targeted unsupported guidance
- **GIVEN** the repository is a shallow clone (`--depth=1`)
- **WHEN** the user runs `gfct sync`
- **THEN** it exits 2 (`unsupported`) and human guidance suggests `git fetch --unshallow && gfct sync` (or `git pull --rebase --depth=1` when history was not rewritten)

#### Scenario: all flag remains a compatible alias
- **WHEN** the user runs `gfct sync --all --json`
- **THEN** it behaves identically to `gfct sync --json`

### Requirement: Batch JSON recovery envelope and extended exit statuses
`--json` SHALL imply `--non-interactive` and omit filesystem paths, credentials, identities and raw
Git/server text. `--current --json` SHALL preserve Foundation 1 fields and exits 0–9 (adding
`action: "apply_stash"` under exit 3 `dirty`). All-mode `--json` SHALL emit
`{version: 1, mode: "all", status, exit, purge, branches: [...]}` with top-level `"ok"`,
`"incomplete"` or global failure status, and batch-only exit-2 statuses `skipped_worktree` and
`skipped_parent`.

#### Scenario: batch envelope reports enumerated statuses without path leaks
- **GIVEN** `main` succeeds, `feat/a` is quarantined, local-only `feat/b` depends on `feat/a`, and `feat/wt` is dirty in another linked worktree
- **WHEN** an agent runs `gfct sync --json`
- **THEN** top-level JSON has `version: 1`, `mode: "all"`, `status: "incomplete"`, `exit: 4`, `branches` containing `feat/b` with `status: "skipped_parent"`, `exit: 2`, `action: "fix_parent"` and `feat/wt` with `status: "skipped_worktree"`, `exit: 2`, `action: "sync_in_worktree"`, and zero filesystem paths, credentials, identities or raw Git/server text

### Requirement: Verified autostash recovery
Before stashing or fetching, `gfct sync` MUST refuse active Git operations or pending recovery
journals with exit 3 (`dirty`). `--no-autostash` SHALL refuse dirty work before fetch. Otherwise,
default `--autostash` SHALL save staged, unstaged and untracked work as one tagged stash by OID,
test moved-branch restoration in an isolated detached worktree first, and never drop a failed or
conflicting stash.

#### Scenario: active rebase is refused with exact abort command
- **GIVEN** any active operation marker (`rebase-merge`, `rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG`, `sequencer` or `index.lock`) exists in the Git directory
- **WHEN** `gfct sync` starts
- **THEN** it exits 3 (`dirty`, `action: "save_work"`) before stashing or fetching and prints operation-specific abort guidance (`git rebase --abort && gfct sync`; similarly `git merge --abort`, `git cherry-pick --abort` or `git revert --abort` for the corresponding markers)

#### Scenario: no-autostash preserves dirty refusal
- **GIVEN** staged, unstaged or untracked changes exist
- **WHEN** the user runs `gfct sync --no-autostash`
- **THEN** it exits 3 before fetch, creates no stash and leaves the checkout unchanged

#### Scenario: clean restoration after an unchanged or moved branch
- **GIVEN** the checkout has staged, unstaged and untracked changes
- **WHEN** default `gfct sync` completes without conflict (whether `HEAD` stayed unmoved or moved cleanly to candidate `C` after isolated detached-worktree verification)
- **THEN** the exact tagged stash is applied with its index (`--index`, falling back to non-index only if index metadata cannot be represented cleanly) and dropped by exact OID, restoring all changes intact

#### Scenario: stash conflict leaves checkout clean and stash preserved
- **GIVEN** a revoked tracked file causes the isolated detached-worktree stash apply to conflict at candidate `C`
- **WHEN** default `gfct sync` finishes restoring local changes
- **THEN** the checkout remains clean at `C`, the exact stash stays in `refs/stash`, exit is 3 (`dirty`, `action: "apply_stash"`), and human output prints `git stash show -p` and `git stash pop`

### Requirement: Stacked local-only branch replay
Sync SHALL snapshot all local branch tips before mutation. Each local-only branch descending from
another local branch `P` (or equal when `P` is tracked or default) SHALL select the closest parent
`P` and run after `P`. If `P` exits 0, `B` replays `P_old..B_old` onto `P_new` with `replay-check`
and verification; if `P` fails, `B` reports `skipped_parent`. Without a local ancestor,
`rewrites.json` remains the fallback.

#### Scenario: stacked branches avoid duplicate parent commits
- **GIVEN** `main -> feat/a -> feat/b` where `feat/a` and `feat/b` have neither `branch.<B>.remote` nor `branch.<B>.merge` and select the closest parent minimizing `P..B` commits (tie: tracked, default, lexical)
- **WHEN** `main` is rewritten and `gfct sync` runs
- **THEN** `main` runs first, `feat/a` replays its commits onto `main`'s new tip, and `feat/b` replays only `feat/a_old..feat/b_old` onto `feat/a`'s new tip in an isolated detached worktree with `replay-check` against the fresh remote tip without duplicating `feat/a`'s commits

#### Scenario: failed parent leaves stacked child untouched
- **GIVEN** parent `feat/a` is quarantined during synchronization
- **WHEN** synchronization reaches local-only child `feat/b`
- **THEN** `feat/b` remains at its original tip and reports `status: "skipped_parent"`, `exit: 2`, `action: "fix_parent"`

### Requirement: Clean linked worktree synchronization
Sync SHALL discover linked worktrees via `git worktree list --porcelain -z`. When a branch is
checked out in another linked worktree `W`, sync SHALL install into `W` under the common lock ONLY
when `W` exists on disk, is clean, has no active Git operation and has no ignored-file collision.
Otherwise sync MUST skip that branch with `skipped_worktree` (exit 2, `action: "sync_in_worktree"`);
human guidance may suggest `cd <path> && gfct sync`, while JSON MUST omit all filesystem paths.

#### Scenario: clean linked worktree is synchronized in place
- **GIVEN** `feat/review` is checked out in an existing, clean, operation-free, collision-free linked worktree
- **WHEN** default `gfct sync` runs from the main worktree
- **THEN** `feat/review` and its linked worktree are updated in place under the common lock

#### Scenario: dirty linked worktree is skipped without leaking paths in JSON
- **GIVEN** `feat/review` has uncommitted changes in another linked worktree
- **WHEN** `gfct sync --json` runs from the main worktree
- **THEN** `feat/review` reports `status: "skipped_worktree"`, `exit: 2`, `action: "sync_in_worktree"` with no filesystem path in stdout

### Requirement: Pre-rebase rewrite guard, setup and clone
Hidden `gfct internal pre-rebase-guard [upstream] [branch]` SHALL exit 0 for non-GitFacet origins
(unless `gitfacet.guard=true`), `GITFACET_ALLOW_RAW_REBASE=1`, or ordinary linear rebases, and MUST
exit 1 before index/worktree mutation when `merge-base`, tracking reflog or sync anchor proves a
remote rewrite. `gfct setup [--force]` SHALL safely install an owned mode-0755 `pre-rebase` hook
without clobbering custom `core.hooksPath` or unowned hooks. `gfct clone` SHALL chain `gfct setup`.

#### Scenario: partial rewrite with shared ancient commit is blocked before touching files
- **GIVEN** a partial revocation rewrites commits above an older shared commit so `merge-base` is non-empty, while the tracking reflog or saved sync anchor records `!is_ancestor(old, new)` where `source` descends from `old` and `old` is not an ancestor of `target`
- **WHEN** Git invokes the `pre-rebase` hook during `git pull --rebase`
- **THEN** `gfct internal pre-rebase-guard` exits 1 before any file is modified and prints three exact stderr lines: `gitfacet: remote history was rewritten (permissions changed).`, `Rebase stopped before touching your files.`, and `Run: gfct sync`

#### Scenario: unrelated roots are blocked before touching files
- **GIVEN** `target` (`upstream`) and `source` (`branch`, default `HEAD`) share no common ancestor (`git merge-base` exits 1) on a GitFacet origin
- **WHEN** Git invokes the `pre-rebase` hook
- **THEN** `gfct internal pre-rebase-guard` exits 1 before modifying any file and prints the three exact stderr lines directing the user to `gfct sync`

#### Scenario: custom hooksPath and unowned hooks are never silently clobbered
- **GIVEN** a repository defines a custom `core.hooksPath` or has a non-gfct `.git/hooks/pre-rebase`
- **WHEN** the user runs `gfct setup` without `--force`
- **THEN** `gfct setup` leaves existing hooks untouched and prints the safe absolute-path + fallback manual snippet (`GFCT='<abs-path>'; if [ -x "$GFCT" ]; then "$GFCT" internal pre-rebase-guard "$@"; elif command -v gfct >/dev/null 2>&1; then gfct internal pre-rebase-guard "$@"; fi`); otherwise it writes `# managed-by: gfct pre-rebase-guard` with Unix mode `0755` using that same absolute-path + fallback invocation

#### Scenario: installed hook works outside PATH and degrades safely if removed
- **GIVEN** a user runs `gfct setup` and later triggers `git pull --rebase` from an IDE or GUI whose `PATH` does not contain `gfct`
- **WHEN** Git executes `.git/hooks/pre-rebase`
- **THEN** the hook invokes the embedded shell-quoted absolute `gfct` binary path (falling back to `command -v gfct` and exiting 0 if neither executable exists so an uninstalled binary never breaks ordinary rebases)

#### Scenario: clone installs the guard automatically
- **WHEN** the user runs `gfct clone <url> [directory] [-- <git-clone-args>...]`
- **THEN** `gfct` runs `git clone` and automatically runs `gfct setup` inside the new clone

### Requirement: Local status overview
`gfct status [--remote] [--json]` SHALL be local-first and network-free unless `--remote` is given.
It SHALL report active Git operations, working-tree dirt, guard state (`installed`, `missing`,
`custom_hooks_path`), auth binding, active quarantines and per-branch sync states. `--remote` SHALL
use read-only `git ls-remote --heads origin` without mutating any ref. `--json` MUST omit all
tokens, secrets and local filesystem paths.

#### Scenario: local status runs offline without mutating refs
- **GIVEN** the repository has uncommitted files, an installed guard and no network connectivity
- **WHEN** the user runs `gfct status --json`
- **THEN** it exits 0 with operation, dirty, guard, auth, quarantine and branch states (`up_to_date`, `ahead`, `behind`, `diverged`, `rewrite_suspected`, `local_only`, `quarantined`, `worktree`, `unsupported`) without making a network request or leaking secrets or filesystem paths

#### Scenario: remote status inspects origin read-only
- **WHEN** the user runs `gfct status --remote --json`
- **THEN** it queries `git ls-remote --heads origin` to classify remote advances or suspected rewrites and leaves every local and remote-tracking ref unchanged

### Requirement: Quarantine management
New quarantine manifests SHALL record the full `branch` ref when known while readers remain
compatible with older manifests lacking `branch`. `gfct quarantine list`, `show <target> [--patch]`,
and `drop <target> [--all]` SHALL resolve exact IDs, unique prefixes or unique branch names, display
structured recovery guidance, restrict `--patch` to human output, and delete only verified
quarantine refs, manifests and pause markers without ever removing user `refs/heads/*` branches.

#### Scenario: legacy manifest without branch remains readable
- **GIVEN** an existing quarantine manifest on disk has no `branch` key
- **WHEN** the user runs `gfct quarantine list --json`
- **THEN** it succeeds with `branch: null` and shows short ID, commit count, human-readable reason, blocked positions and a `show` hint

#### Scenario: quarantine show and drop resolve unambiguously and protect user branches
- **GIVEN** one quarantine record matches branch `feat/hr-fix`
- **WHEN** the user runs `gfct quarantine show feat/hr-fix` and later `gfct quarantine drop feat/hr-fix`
- **THEN** `show` prints old/new tips, commits with `[BLOCKED]` positions, changed paths and recovery commands (`git cherry-pick`, `git branch private-review`, `gfct quarantine drop`), and `drop` removes only verified `refs/gitfacet/quarantine/<id>`, `refs/gitfacet/quarantine-base/<id>`, its manifest and matching `pause-*.json` while leaving `refs/heads/feat/hr-fix` intact

### Requirement: Targeted local purge
Superseding Foundation 1's repository-wide `--all` reflog expiration, `--purge-local` SHALL retain
the exclusive-clone guard (exit 9 `purge_incomplete` on any additional linked worktree, quarantine,
journal, shared object store, dirty worktree or un-restored stash). When allowed, it SHALL release
verified `refs/gitfacet/backup/*`, expire unreachable reflogs only for `HEAD` and synchronized refs
(never `--all` or `refs/stash`), and run `git gc --prune=now`.

#### Scenario: additional linked worktree or quarantine blocks purge safely
- **GIVEN** alignment succeeds while either an additional linked worktree or an unresolved quarantine remains
- **WHEN** the user runs `gfct sync --purge-local`
- **THEN** sync exits 9 (`purge_incomplete`) without expiring any reflog, deleting any quarantine or touching `refs/stash`

#### Scenario: scoped purge preserves stash and unrelated reflogs
- **GIVEN** an exclusive clean clone with no quarantines, journals, shared stores or un-restored stashes
- **WHEN** `gfct sync --purge-local` succeeds
- **THEN** verified `refs/gitfacet/backup/*` refs are removed, `git reflog expire --expire-unreachable=now` runs strictly on `HEAD`, synchronized local branch refs and their `origin` tracking refs, `git gc --prune=now` runs, `refs/stash` and unrelated user reflogs remain intact, and documentation notes that local blob erasure remains cooperative and best effort
