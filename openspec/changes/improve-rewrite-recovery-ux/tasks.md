# Implementation tasks

## 1. Server push wording and test alignment (`controle-push`)

- [x] 1.1 Update `Code::FastForward` and `MAIN_MOVED` in `server/crates/acl/src/push_policy.rs`
  and `VIEW_DIFFERS` in `server/crates/gateway/src/push.rs` to the fixed `gfct sync` strings,
  keeping `Code::Merge` unchanged and performing no write-lock DAG-cause walk.
- [x] 1.2 Update assertions in `server/crates/gateway/tests/push_native_tests.rs`,
  `tests/e2e/core/scenarios.sh`, `tests/e2e/core/lib.sh`, `tests/e2e/SCENARIOS.md` and
  `web/lib/server/repo-write.test.ts`, and verify P-14 equivalence across ordinary, rewritten,
  concurrent and permissions-changed outcomes.

## 2. Guardrails and operational CLI commands (`cli`)

- [x] 2.1 Add hidden `gfct internal pre-rebase-guard [upstream] [branch]` blocking unrelated-root
  and partial-rewrite rebases (via `merge-base`, tracking reflog or sync anchor) before index or
  worktree mutation, while allowing linear rebases, non-GitFacet origins and
  `GITFACET_ALLOW_RAW_REBASE=1`.
- [x] 2.2 Add idempotent `gfct setup [--force]` (embedding the shell-quoted absolute `gfct` binary
  path with `PATH` fallback and safe exit-0 degradation, honoring `core.hooksPath`, refusing to
  overwrite unowned hooks without `--force` and printing the same safe absolute-path manual snippet)
  and `gfct clone <url> [directory] [-- <git-args>...]`.
- [x] 2.3 Add local-first `gfct status [--remote] [--json]` with read-only `git ls-remote --heads
  origin` support and zero-secret, zero-path JSON output.
- [x] 2.4 Record optional `branch` in new quarantine manifests while preserving legacy-manifest
  compatibility, and add `gfct quarantine list | show <target> [--patch] [--json] | drop <target>
  [--all]`.

## 3. Multi-branch default sync, verified autostash, stacked branches and targeted purge (`cli`)

- [x] 3.1 Flip unqualified `gfct sync` to multi-branch `all` mode by default, keep `--current` for
  the Foundation 1 single-branch JSON contract and `--all` as a no-op alias, enforce the
  enumerated batch statuses (`ok`, `incomplete`, `skipped_worktree`, `skipped_parent`) and
  `apply_stash` action, and print shallow-clone-specific guidance on exit 2 (`unsupported`) in
  shallow repositories.
- [x] 3.2 Implement active-operation detection with operation-specific abort guidance, default
  verified `--autostash` (`--no-autostash` opt-out), exact stash-OID restoration and isolated
  detached-worktree dry-run before mutating the checkout.
- [x] 3.3 Implement pre-sync tip snapshotting, topological stacked local-only branch replay
  (`P_old..B_old` onto `P_new` with `replay-check` and `skipped_parent` on parent failure) and
  in-place synchronization of clean, collision-free linked worktrees.
- [x] 3.4 Scope `--purge-local` reflog expiration to `HEAD`, synchronized local branch refs and
  their `origin` tracking refs (`--expire-unreachable=now`, never `--all` or `refs/stash`) while
  retaining the exclusive-clone (no additional worktrees), quarantine, journal, shared-store,
  dirty-worktree and un-restored-stash guards.

## 4. Documentation and validation

- [x] 4.1 Update `cli/README.md`, `web/lib/docs/agent-skill.ts`, `web/lib/docs/llm-guide.ts` and
  `web/lib/docs/agent-skill.test.ts` to document default multi-branch `gfct sync`, `--current --json`,
  `gfct clone`, `gfct setup`, `gfct status`, `gfct quarantine` and the updated push refusal wording.
- [x] 4.2 Run Rust (`cargo test`, strict `clippy`, `fmt`), Web (`npm test`, `tsc`), E2E core,
  `npx -y @fission-ai/openspec validate improve-rewrite-recovery-ux --strict` and `git diff --check`.


Implementation note: the pre-rebase guard and sync recovery intentionally bypass shallow repositories. Sync exits 2 with targeted unshallow guidance, while shallow users retain the `git pull --rebase --depth=1` recovery path.
