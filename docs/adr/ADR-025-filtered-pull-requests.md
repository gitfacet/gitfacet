# ADR-025 — Native pull requests with whole-request visibility

## Status

Proposed, December 21, 2026. Product decisions confirmed for Foundation 3.

## Context

A contributor with access to one folder can already push a branch. Reviewing it on
the upstream host would require access to the whole repository. A branch name
visible under ADR-024 says nothing about whether someone can read a proposed
change. A single title, conversation or build result can describe several folders.

## Decision

GitFacet owns review through its Web UI, API, `gfct pr` and MCP. A GitFacet
identity is sufficient. PostgreSQL stores the conversation and revision evidence
per workspace and repository. The gateway computes scope, diffs and writes using
the current default branch as the sole policy authority.

1. Allow one PR to span folders with different readers. Require access to **every**
   affected element before disclosing **anything** about the PR. A frontend-only
   reader sees no trace of a frontend and backend PR in results, discussions or
   checks. A reader of both can review it even without repository-wide access.
   Include both sides of moves and previous revisions so dropping a file cannot
   disclose an old conversation. Enforce historical visibility as well as today's
   rights. Return the same opaque response for inaccessible and missing records.
2. Assign positive sequential numbers per repository. Visible numbers can have
   gaps. This is an accepted disclosure of possible intervening allocations.
   Keep the counter private and compute all result metadata after authorization.
3. Keep direct pushes and advisory reviews. No required approval, CI gate or
   new branch protection. Preserve existing upstream rules and policy-file checks.
4. Only the gateway may create a server merge. Verify all introduced changes
   under the repository write lock with the merging user's rights. Publish one
   conditional target update and confirm it by uncached read-back. Keep client
   pushes linear. Offer squash, rebase with fast-forward, and merge commit subject
   to the existing per-commit rules. Use rebase to preserve separate audiences
   when a combined commit would fail the same-readers rule. Never silently
   switch strategies or copy PR text into Git.
5. Bind each check to the immutable opener and reviewed revision. Future CI
   runs only within the opener's current facet. A viewer needs complete PR access
   and access to every input exposed to the run, including any wider checkout.
   This applies even to the check's existence, status and logs.

6. Path-based merge protection is available as an explicit opt-in to the pull
   service. Its default protected-path preset covers `.github/**`, `.org/**`,
   `AGENTS.md`, `CLAUDE.md`, `.claude/**`, `skills/**`, `.agents/skills/**`,
   `SKILL.md`, and their recursive forms (`**/AGENTS.md`, `**/CLAUDE.md`,
   `**/.claude/**`, `**/skills/**`, `**/.agents/skills/**`, `**/SKILL.md`),
   with NFC normalization and case-insensitive matching. Unclassifiable paths
   (empty, containing NUL or `..`, or longer than 4,096 characters) fail closed
   as protected. An invalid supplied policy fails closed with HTTP 500
   `merge_protection_invalid`. A protected-path merge can require a
   current-revision approval from a reviewer other than the opener and green
   CI. The latest opinion from each reviewer is used, plain comments do not
   replace decisions, and active change requests block the merge. Green CI
   requires at least one completed `success` run, with no pending, failed,
   cancelled, or inconclusive run, and every run must carry an evidence
   manifest matching the current `base`, `head`, `target`, and all paths in
   `evidence.images`. Refusals use the opaque `protected_path_approval_required`
   and `protected_path_ci_required` error codes and never disclose paths or
   check names. The gate reads revision-scoped `check_runs` directly, so hidden
   checks and unattested legacy `{job_id, head_sha}` rows fail closed and block
   a merge. `ci_runs` is separate execution metadata. CI callback and timeout
   integrations may synchronize its outcome into `check_runs`, but `ci_runs`
   itself is not treated as a check run unless it supplies a full evidence
   manifest. Direct pushes remain separate and continue to be governed by ACLs
   and gateway rules.

## Consequences

A PR may disappear after a push or revocation. Closed and merged conversations
still require proof of access. Failure to establish the scope hides the record.
Git visibility of individual commits stays independent. The PR cannot prevent
a human from manually quoting unrelated material. Tools must never automatically
insert hidden excerpts or reveal private PR metadata through commit messages.
A confirmed Git write and a PostgreSQL update can fail independently, so recovery
uses durable attempt records and verifies the target before declaring success.

## Rejected alternatives

- Requiring identical readers across the whole PR would prevent cross-team review.
- Filtering only individual files would expose the shared title and thread.
- Upstream PRs require the wrong access model. Client-generated merges cannot
  prove what happened to both complete parent trees.
- Random public IDs avoid numbering gaps but lose familiar per-repository references.

## References

- [P-14 and P-46](../../blueprint/hard-problems.md#p-46--review-ci-and-search-for-people-who-see-only-a-facet)
- [SEC-29](../security/audit-findings.md#sec-29--web-any-workspace-member-could-read-every-file-of-a-private-repository-rights-checked-in-the-browser-only)
- [ADR-023](ADR-023-dag-merges-and-rewrite-recovery.md) and [ADR-024](ADR-024-main-governed-branches.md)
- [Foundation 3 design](../../openspec/changes/add-filtered-pull-requests/design.md)
