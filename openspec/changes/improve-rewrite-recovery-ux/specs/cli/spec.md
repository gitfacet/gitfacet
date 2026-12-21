# Spec Delta

## ADDED Requirements

### Requirement: Machine-readable recovery outcomes
`--json` SHALL imply `--non-interactive`. Current mode SHALL keep the Foundation 1 single-branch object. All mode SHALL emit version 1 with `mode`, batch status, exit, purge and branch outcomes. JSON SHALL omit paths, credentials, identities and raw Git/server text, and retain the Foundation 1 exit vocabulary.

#### Scenario: all-mode result is structured and redacted
- **GIVEN** one branch succeeds and another is waiting on a failed parent
- **WHEN** an agent reads `gfct sync --json`
- **THEN** it receives `{version: 1, mode: "all", status, exit, purge, branches: [...]}` with one
  Foundation 1 outcome per branch, a non-zero batch exit for the waiting branch and no filesystem
  paths, credentials, identities or raw Git/server text

### Requirement: Explicit best-effort cleanup
`--purge-local` SHALL fail with exit 9 while any quarantine, recovery journal, shared object store, dirty worktree or un-restored autostash remains. When allowed, it SHALL release verified tool backups, expire reflogs only for synchronized refs and run garbage collection without touching stash, quarantines or unrelated refs. Erasure remains best effort.

#### Scenario: quarantine blocks targeted purge
- **GIVEN** alignment is complete but an unresolved quarantine remains
- **WHEN** the user runs `gfct sync --purge-local`
- **THEN** it exits 9, leaves the quarantine and stash intact and points to quarantine recovery

#### Scenario: purge scopes reflog expiration
- **GIVEN** no quarantine, journal, shared store, dirty worktree or un-restored stash remains
- **WHEN** targeted purge succeeds
- **THEN** it releases verified `refs/gitfacet/backup/*`, runs `git reflog expire --expire-unreachable=now`
  only for `HEAD`, synchronized local refs and their `origin` tracking refs, then `git gc --prune=now`,
  while unrelated reflogs and `refs/stash` remain


### Requirement: Guarded synchronization
`gfct sync` SHALL retain Foundation 1 binding, locking, bounded waits and no-push behavior. No mode means all local branches in deterministic topological order. `--current` selects one branch and `--all` is an alias. Default autostash, active-operation refusal and closed exit codes apply.

#### Scenario: default mode synchronizes every local branch
- **GIVEN** the repository has tracked branches `main` and `feat/a` plus local-only `feat/b`
- **WHEN** the user runs `gfct sync` without a mode flag
- **THEN** sync snapshots all three tips, orders their work deterministically and reports one
  result for each branch without pushing

#### Scenario: current mode keeps the single-branch wire format
- **GIVEN** the checkout is on `feat/a`
- **WHEN** the user runs `gfct sync --current --json`
- **THEN** only `feat/a` is synchronized and the object has exactly the Foundation 1 single-branch
  fields `version`, `status`, `exit`, `transition`, `old_remote`, `new_remote`, `replayed`,
  `quarantine_ref`, `action` and `purge`

#### Scenario: all mode is an alias
- **WHEN** the user runs `gfct sync --all --json`
- **THEN** it has the same behavior and schema as `gfct sync --json`

#### Scenario: active operation refuses synchronization
- **GIVEN** any of `rebase-merge`, `rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`,
  `REVERT_HEAD`, `BISECT_LOG`, `sequencer` or `index.lock` exists
- **WHEN** sync starts
- **THEN** it exits 3 with status `dirty` before stashing or fetching, and guidance names the
  matching abort command, including `git rebase --abort && gfct sync`, `git merge --abort && gfct
  sync`, `git cherry-pick --abort && gfct sync` or `git revert --abort && gfct sync`

#### Scenario: no-autostash preserves the dirty refusal
- **GIVEN** staged, unstaged or untracked changes exist
- **WHEN** the user runs `gfct sync --no-autostash`
- **THEN** it exits 3 before fetch, creates no stash and leaves the checkout unchanged

### Requirement: Verified autostash recovery
Default `--autostash` SHALL save staged, unstaged and untracked work as one tagged `--include-untracked` stash, capture its exact OID, sync cleanly and restore it. Unmoved or pre-install stops restore and drop that OID. Moved branches verify an apply in an isolated detached worktree first. Never drop a failed or conflicting stash.

#### Scenario: clean restoration after an unchanged branch
- **GIVEN** the checkout has staged, unstaged and untracked changes and its branch does not move
- **WHEN** default `gfct sync` completes
- **THEN** the exact tagged stash is applied with its index and dropped, and the checkout returns to
  its original tracked, staged and untracked state

#### Scenario: moved branch verifies stash before mutation
- **GIVEN** synchronization produces candidate `C` for the checked-out branch
- **WHEN** the saved stash is restored
- **THEN** sync verifies an indexed apply in an isolated detached worktree at `C` before changing
  the user's checkout

#### Scenario: stash conflict remains recoverable
- **GIVEN** a revoked tracked file makes the isolated stash apply conflict at candidate `C`
- **WHEN** sync attempts restoration
- **THEN** the checkout is clean at `C`, the exact stash remains in `refs/stash`, exit is 3 with a
  stash-application action and the output gives `git stash show -p` and `git stash pop`; an indexed
  apply is attempted first and a non-index apply is only the stated fallback

### Requirement: Stacked local-only branch replay
Sync SHALL snapshot `pre_tips` and identify local-only branches without `branch.<B>.remote` or `branch.<B>.merge`. A child selects a parent only on strict descent, or equality when that parent is tracked or default. It chooses the closest ancestor by fewest `P..B` commits, ties tracked/default/lexical, and processes parents first. A successful parent replays only the suffix with verification. A failed parent leaves the child unchanged. No ancestor uses the rewrite ledger.

#### Scenario: stacked branches avoid duplicate parent commits
- **GIVEN** `main -> feat/a -> feat/b` and both feature branches are local-only
- **WHEN** `main` moves from `P_old` to `P_new` and synchronization runs
- **THEN** `feat/a` is synchronized first and `feat/b` replays only the suffix after `P_old` onto
  `P_new`; the child selected the closest ancestor by fewest commits in `P..B`, breaking ties by
  tracked, default, then lexical order

#### Scenario: failed parent leaves child untouched
- **GIVEN** parent `feat/a` is quarantined
- **WHEN** all-mode synchronization reaches local-only child `feat/b`
- **THEN** `feat/b` is unchanged and reported as waiting or skipped on `feat/a`, with a non-zero
  batch exit

### Requirement: Clean linked worktree synchronization
Sync SHALL inspect linked worktrees with `git worktree list --porcelain -z`. A clean, operation-free, collision-free existing worktree is the installation target. A missing, dirty, active or colliding worktree is skipped with exit 2 and `sync_in_worktree`; human guidance may include `cd`, while JSON omits paths.

#### Scenario: clean linked worktree is synchronized in place
- **GIVEN** `feat/review` is checked out in a clean linked worktree
- **WHEN** default sync runs from another worktree
- **THEN** it uses the linked worktree as the installation target under the common lock after
  confirming that it exists on disk, is clean, has no active operation and has no ignored-file
  collision

#### Scenario: dirty linked worktree is skipped without a path leak
- **GIVEN** `feat/review` is dirty in another linked worktree
- **WHEN** `gfct sync --json` runs
- **THEN** that branch reports `skipped_worktree`, exit 2 and `sync_in_worktree` without a path

### Requirement: Pre-rebase rewrite guard, setup and clone
The hidden `gfct internal pre-rebase-guard [upstream] [branch]` SHALL block proven rewrites before index or worktree mutation, while honoring the raw-rebase opt-out and non-GitFacet origins. `gfct setup` SHALL install an owned executable hook safely, and `gfct clone <url> [directory] [-- args...]` SHALL run setup after cloning.

#### Scenario: partial rewrite is blocked before file mutation
- **GIVEN** source descends from an old tracking tip that was replaced by an unrelated new tip
- **WHEN** Git invokes the pre-rebase hook after `merge-base` or saved tracking-reflog/sync-anchor
  evidence proves `!is_ancestor(old, new)` and `old` is not an ancestor of target
- **THEN** the guard exits 1 before touching the index or worktree and prints exactly
  `gitfacet: remote history was rewritten (permissions changed).`, `Rebase stopped before touching
  your files.` and `Run: gfct sync` on separate stderr lines

#### Scenario: opt-out and non-GitFacet origins remain usable
- **GIVEN** `GITFACET_ALLOW_RAW_REBASE=1` or a non-GitFacet `origin`
- **WHEN** a rebase starts
- **THEN** the guard exits 0 without inspecting or changing files; setup otherwise writes an owned
  `# managed-by: gfct pre-rebase-guard` mode-0755 hook, honors `core.hooksPath`, refuses an unowned
  hook without `--force` with a one-line manual snippet and never clobbers other hooks

### Requirement: Local status overview
`gfct status [--remote] [--json]` SHALL be local-first and network-free unless `--remote` is given. It reports operation, dirty, guard (`installed`, `missing` or `custom_hooks_path`), auth, quarantine and branch states. Remote mode uses read-only `git ls-remote --heads origin`. JSON contains no secrets or filesystem paths.

#### Scenario: local status avoids the network
- **GIVEN** the repository has a dirty worktree and no remote access
- **WHEN** the user runs `gfct status --json`
- **THEN** it succeeds with local operation, guard, auth, quarantine and branch data without a
  network call, and branch states are among `up_to_date`, `ahead`, `behind`, `diverged`,
  `rewrite_suspected`, `local_only`, `quarantined`, `worktree` and `unsupported`

#### Scenario: remote status is read-only
- **WHEN** the user runs `gfct status --remote --json`
- **THEN** it uses `git ls-remote --heads origin` to identify advances or suspected rewrites and
  mutates no refs

### Requirement: Quarantine management
Quarantine manifests MAY include a full `branch` ref and readers SHALL support old manifests. List, show and drop SHALL resolve exact IDs, unique prefixes or branches, expose recovery information and remove only verified quarantine refs and files without touching user branches.

#### Scenario: legacy manifest remains readable
- **GIVEN** a quarantine manifest has no `branch` field
- **WHEN** `gfct quarantine list --json` runs
- **THEN** it succeeds with a null or omitted branch and preserves the other manifest data; list still
  shows short ID, branch when known, commit count, reason, blocked positions and a show hint

#### Scenario: branch resolution is unambiguous
- **GIVEN** a unique branch name or ID prefix identifies one quarantine
- **WHEN** `gfct quarantine show <target>` runs
- **THEN** it displays the matching recovery record with its reason, old/new tips, commit count,
  `[BLOCKED]` positions, changed paths and commands for `git cherry-pick`, `git branch private-review`
  and `gfct quarantine drop`, and never selects an ambiguous record
