# Implementation tasks

## 1. CLI synchronization modes and recovery

- [ ] 1.1 Make no-mode `gfct sync` enumerate tracked and local-only branches, snapshot all tips,
  sort them topologically and emit the all-mode Foundation 1 JSON envelope. Keep `--current` as the
  single-branch mode and `--all` as a no-op compatibility alias.
- [ ] 1.2 Implement active-operation detection for every listed Git marker, default verified
  autostash, `--no-autostash`, exact stash-OID restoration and conflict recovery without dropping
  an unverified stash.
- [ ] 1.3 Implement stacked local-only branch parent selection, parent-first synchronization,
  replay of only `P_old..B_old`, `replay-check` against the fresh remote tip and parent-failure
  waiting results.
- [ ] 1.4 Discover linked worktrees with the NUL-delimited porcelain format and synchronize only
  clean, collision-free, operation-free targets in place.

## 2. Guardrails and operational commands

- [ ] 2.1 Add `gfct internal pre-rebase-guard`, including tracking-reflog and sync-anchor proof of
  non-fast-forward transitions, with a pre-index/worktree block message.
- [ ] 2.2 Add idempotent `gfct setup [--force]` hook installation that honors `core.hooksPath` and
  never overwrites an unowned hook without force.
- [ ] 2.3 Add `gfct clone` setup chaining, local-first `gfct status [--remote] [--json]`, and
  zero-secret, zero-path JSON summaries.
- [ ] 2.4 Add quarantine list/show/drop resolution, backward-compatible branch manifests and safe
  removal of only verified quarantine refs and manifests.

## 3. Push wording and cleanup

- [ ] 3.1 Replace variable push explanations with the fixed FastForward, Merge, MAIN_MOVED and
  VIEW_DIFFERS strings without a write-lock DAG walk or a rewrite-cause oracle.
- [ ] 3.2 Implement targeted `--purge-local` refusal predicates and scoped reflog expiration,
  preserving stash, quarantine and unrelated user refs.

## 4. Validation

- [ ] 4.1 Add unit, integration and end-to-end coverage for every scenario in the CLI and
  `controle-push` deltas, including JSON redaction and P-14 equivalence.
- [ ] 4.2 Run `npx -y @fission-ai/openspec validate improve-rewrite-recovery-ux --strict` and
  `git diff --check`.
