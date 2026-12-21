# Spec Delta

## ADDED Requirements

### Requirement: Guarded synchronization

`gfct sync [--non-interactive] [--json] [--purge-local]` SHALL require an attached branch
tracking the GitFacet default ref at origin. Pin repository, origin, profile and identity,
honor `GF_PROFILE`, serialize work and bound waits. Refuse unsafe ancestry, active Git
operations, dirty or untracked work and checkout collisions. Disable autostash and unrelated
ref updates without changing login settings. Sync MUST NOT push.

#### Scenario: dirty worktree despite login defaults
- **GIVEN** staged, unstaged or untracked work and managed `rebase.autoStash=true`
- **WHEN** sync starts
- **THEN** it exits 3 before fetch with save-work guidance and no stash, reset or branch change

#### Scenario: wrong profile or no authorized tip
- **WHEN** profile binding changes, authentication fails or access disappears
- **THEN** sync exits 6 without choosing another identity or replacing local files

### Requirement: Recover the old remote line

Before fetch, sync MUST persist local HEAD L, tracking tip T and reflog evidence. Pin the
objects and fetch only the tracked ref once to N. Prove the old remote O from T, saved
anchors and tracking reflog transitions after any manual fetch. Stop on ambiguous lineage.
O equal to or ancestral to N means unchanged or normal advance. Otherwise classify a rewrite,
even with a merge base. Git errors MUST NOT mean negative ancestry.

#### Scenario: divergence without rewrite
- **GIVEN** L and N independently extend O with linear local work
- **WHEN** sync finds O is an ancestor of N
- **THEN** the remote transition is `fast_forward` and only the local suffix is eligible for replay

#### Scenario: forced update followed by a manual fast-forward
- **GIVEN** the tracking reflog records O replaced by X followed by X advancing to T, and L is based on O
- **WHEN** sync fetches N equal to T
- **THEN** it recovers O and reports `rewrite` even if O and N share a merge base

#### Scenario: rewind to an ancestor
- **GIVEN** N strictly precedes O and L equals O
- **WHEN** sync compares tips
- **THEN** it realigns to N with zero replays rather than treating retired commits as local

#### Scenario: manual rewind before sync
- **GIVEN** T is a strict ancestor of the previous tracked O and L extends O
- **WHEN** the saved installation proves the local line predates the rewind
- **THEN** only O..L is replayed even though T is also an ancestor of L

#### Scenario: unknown old tip
- **GIVEN** missing reflog history and no trustworthy anchor after a prior fetch
- **WHEN** the remote and local suffixes cannot be separated
- **THEN** sync exits 5 without replay, reset or a guessed base

### Requirement: Isolated local replay and installation

Sync SHALL fast-forward a contained head or keep a proven normally ahead branch. Otherwise
enumerate only `old_remote..HEAD` in parent-first order, verify a single local chain, and
align an empty range to N. Check the first operation on each path against N and require
affirmative fresh replay eligibility for every commit, including ordinary additions,
edits and deletions. Check both sides of a rename together. Missing checks never grant
permission.

#### Scenario: divergent creation and rename
- **WHEN** a local commit adds an ordinary file or renames a visible file into an absent destination, including in a new subdirectory
- **THEN** a clean, eligible, verified replay extends N, preserving the exact operations and content
- **AND** later commits may edit a file added earlier in the series

#### Scenario: no local commits
- **WHEN** L is on the retired remote line and O..L is empty
- **THEN** the protected checkout aligns to N even across unrelated roots

### Requirement: Verified native replay

Sync SHALL replay eligible work using native `git rebase --onto N O` in an isolated
detached worktree with automatic skipping disabled. It MUST verify one nonempty result per
original, parent order, author, author date, message and intended paths. Recreated committer
metadata, signatures and OIDs are outside the preservation guarantee.

#### Scenario: unrelated replacement and safe edits
- **GIVEN** two local edits on existing writable files above O and no common ancestor between O and N
- **WHEN** both replay cleanly
- **THEN** exactly two verified commits extend N in order and the originals remain recoverable
- **AND** repeating sync against N produces no additional commits or push

### Requirement: Recoverable installation

Before installation sync MUST revalidate the caller, tip, eligibility, branch, index and
worktree. It SHALL use expected-old updates, durable operation phases and backup refs.
Restart MUST complete a proven transition once or preserve both histories and pause.

#### Scenario: tracking ref changes during replay
- **WHEN** another fetch advances the tracking ref before installation
- **THEN** sync exits 7 without installing the candidate over the local branch

#### Scenario: interrupted installation
- **GIVEN** files may have changed before durable ref publication
- **WHEN** sync restarts and cannot prove a safe completion
- **THEN** it exits 8 with recovery guidance, both histories pinned and no overwrite of intervening edits

### Requirement: Durable quarantine without partial replay

A forbidden or unsupported path, missing source, local merge, conflict, empty result or
uncertain replay MUST pause the series without changing the branch or worktree. Pin L at
a verified create-only `refs/gitfacet/quarantine/<id>` keyed by repository binding, tracked
ref, O, L and N. Keep O and a private manifest of original commits, blocked positions and
local review steps. Sync MUST NOT skip, split or publish commits.

#### Scenario: honest quarantine reasons
- **WHEN** the replay base already contains a proposed addition
- **THEN** the CLI quarantines it as `replay_conflict` even if both files are identical
- **AND** a negative replay check for an absent destination gives `replay_not_eligible`, including on older v1 gateways
- **AND** `unavailable_path` applies only to a missing or unavailable edit or deletion source

#### Scenario: safe commit followed by a lost path
- **GIVEN** one permitted local edit and another commit touching both a visible and a vanished path
- **WHEN** sync checks the series
- **THEN** it exits 4, both original commits are reachable from the quarantine ref and neither is installed
- **AND** a repeat returns the same ref without a second copy or push

#### Scenario: read-only file or native conflict
- **WHEN** eligibility is false for a visible file or Git encounters a modify/delete conflict
- **THEN** sync preserves the complete series without claiming a revocation or waiting for input

### Requirement: Machine-readable recovery outcomes

`--json` SHALL imply `--non-interactive` and emit one object with `version` 1, `status`,
numeric `exit`, `transition`, `old_remote`, `new_remote`, `replayed`, `quarantine_ref`,
`action` and `purge`. Unknown OIDs, transition and absent refs are null. Omit Git output,
paths, credentials, identities and server text. Both modes MUST suppress all prompts.

#### Scenario: completed recovery
- **WHEN** an agent reads the result
- **THEN** transition is null, `unchanged`, `fast_forward` or `rewrite`
- **AND** purge is `not_requested`, `skipped`, `completed` or `failed`

### Requirement: Stable sync exits

Exit 0 SHALL mean `unchanged`, `ahead`, `fast_forwarded`, `realigned` or `rebased`.
Failures SHALL use 1 `error`, 2 `unsupported`, 3 `dirty`, 4 `quarantined`, 5 `base_unknown`,
6 `access_unavailable`, 7 `retry_later`, 8 `recovery_required` or 9 `purge_incomplete`.
Only 7 permits a bounded later retry. Sync MUST NOT schedule retries.

#### Scenario: agent encounters a quarantine
- **WHEN** an agent runs `gfct sync --json` after a failed push and work cannot be safely replayed
- **THEN** exit and JSON both report 4, `action` is `review_local`, `replayed` is zero and the local ref is present

#### Scenario: transient failure
- **WHEN** the gateway returns 503 during fetch
- **THEN** sync exits 7 once, leaves the local branch intact and does not prompt or erase credentials

### Requirement: Explicit best-effort cleanup

Only `--purge-local` after alignment SHALL allow repository-wide reflog loss. Require
exclusive use without pending recovery, quarantine, shared stores or additional worktrees.
Release only verified completed tool backups. Never remove user refs or quarantine. Run
`git reflog expire --expire=now --expire-unreachable=now --all` then `git gc --prune=now`
only on success. Explain irreversible effects without promising erasure.

#### Scenario: quarantine protects recovery
- **GIVEN** alignment is complete but a quarantine remains
- **WHEN** cleanup is explicitly requested
- **THEN** sync exits 9 without expiring reflogs or deleting the quarantine

#### Scenario: cleanup succeeds in an exclusive clone
- **WHEN** both commands succeed after alignment
- **THEN** JSON reports `completed` and documentation explains that refs, other clones and backups can retain data
