# Working in this repository

These rules apply to everyone contributing here, people and coding agents alike.

## Language: English everywhere

Everything new or changed in this repository is written in English:

- **Commits:** subject and body, including Conventional Commit scopes and descriptions
  (`feat(web): add team invitations`).
- **Pull requests and issues:** titles, descriptions and review comments.
- **Frontend:** every user-facing string in `web/` and `site/` (labels, buttons, errors, emails,
  metadata, `<html lang="en">`).
- **Code:** identifiers, comments, log lines, error messages, test names.
- **Docs and specs:** READMEs, `docs/`, `openspec/` changes, ADRs.

Older parts of the repository are still in French. When you touch a file, write your additions in
English; translate the surrounding French when it is small and in scope, and leave large rewrites
for a dedicated change.

## Permissions: check on the server, for the caller

A permission check in the browser only decides what to display; it protects nothing. Every server
route or server component that returns repository content (file text, a tree, a diff, a search
result) resolves the **caller's own** rights from `.permissions` on the server, for the exact path,
before reading that content from GitHub. "View as" and admin views never widen what the server
returns, and a hidden path gets the same answer as a missing one. Each such route comes with a test
showing that a member without rights gets nothing. See SEC-29 in `docs/security/audit-findings.md`
for the leak that broke this rule.

## Local disk hygiene & worktrees

- On APFS/reflink filesystems, prefer copy-on-write worktrees (for example via an external helper such as `@ovrsea/agent-skills`'s `cow-worktree.py --skip-lfs` when installed, or native CoW worktree tooling) so unchanged tracked files share physical blocks.
- Never share `CARGO_TARGET_DIR` across worktrees. Cargo stable can reuse stale binaries across worktrees. Use optional `sccache`, capped at 8 GiB, together with this repository's lean `[profile.dev]` (inherited by `test`) and `[profile.{dev,test}.package."*"]` settings.
- For focused ACL and Core tests in trusted worktrees, run `npm ci --ignore-scripts` once at the root, then `npm run test:rust`. See [local cache behavior](docs/ci.md#focused-rust-tests-in-trusted-worktrees).
- `tests/e2e/lib/work_marker.sh` writes `tests/e2e/.work/.storage-generated` (`version=1`) across E2E suites using `tests/e2e/.work/` as an opt-in marker for external/host-level worktree cleanup tools (e.g., `@ovrsea/agent-skills`'s Docker-guarded purge). Inside this repository, run `tests/e2e/run.sh down` to tear down containers and clean `.work/`.
