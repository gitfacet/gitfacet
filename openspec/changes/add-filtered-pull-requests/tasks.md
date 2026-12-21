# Tasks

## 1. Repository data and concurrency

- [x] 1.1 Add tenant-bound PostgreSQL tables, indexes and constraints for counters, PRs, revisions, comments, reviews, merge attempts and check runs. Test migration on clean and populated databases, cross-repository references and repository deletion.
- [x] 1.2 Implement repository-local number allocation and immutable opener binding. Test concurrent creates, failed inserts, independent repositories and attempted actor overrides.
- [x] 1.3 Add revision comparison, close and attempt transitions. Race close, feedback and two merge requests in transaction tests and assert one winner with no orphaned rows.

## 2. Gateway scope and diff

- [x] 2.1 Derive complete private change evidence from verified branch pairs and the source history. Test ambiguous bases, hidden changes collapsed by projection, both move endpoints, deletions, reverted edits and unrelated target-only changes.
- [x] 2.2 Enforce current identity, historical periods and retained move rules on every revision before diff reads. Test revocation, re-grant, suspended branches, changed group membership and incomplete proofs.
- [x] 2.3 Implement signed batch authorization and revision-bound diff endpoints. Test hidden and absent inputs for equivalent responses and work, no protected blob reads, safe binary handling and bounded failure.
- [x] 2.4 Retain private revision evidence outside served heads and document recovery and cleanup. Test a force push, source deletion after close, cache rebuild, missing evidence and repository removal.

## 3. Shared review service and API

- [x] 3.1 Resolve session and gateway callers, live membership and managed or linked repositories. Test forged identity, workspace mismatch, disabled repositories, request origin and private response headers.
- [x] 3.2 Implement create, list, search, detail and diff through the authorized set. Test full, partial and zero access for each route including counts, pagination, excerpts, stale caches and direct IDs.
- [x] 3.3 Add general and inline comments, reviews and close. Test old and new sides, invalid anchors, stale revisions, outdated feedback, revoked authors, terminal records and cross-PR child identifiers.
- [x] 3.4 Document the API, revision tokens, errors and numbering gaps. Verify examples against the route tests with a contributor lacking an upstream account.

## 4. Check runs

- [x] 4.1 Add the trusted producer API and bind repository, opener, revision and complete input evidence. Test unauthorized producers, spoofed openers, duplicate deliveries, stale completions and revoked dispatch rights.
- [x] 4.2 Authorize check reads and aggregates against the complete PR and run. Test wider checkouts, missing evidence, mixed PRs, old result links and revocation without leaking a status or count.
- [x] 4.3 Document the Foundation 4 producer and dispatch contract. Verify example payloads with the API tests and confirm that no runner or secret handling is needed.

## 5. Checked publication and recovery

- [x] 5.1 Share the gateway's admission, repository lock, main snapshot and push validation with server merges. Test both heads moving, policy changes in the queue, policy-file admin checks and unauthorized intermediate edits.
- [x] 5.2 Build squash, rebase with fast-forward and ordered two-parent merges in isolation. Test graph shapes, conflicts, mixed readers, preserved hidden content, neutral messages and unchanged client merge refusal.
- [x] 5.3 Claim and prepare a durable merge attempt before the exact conditional target write. Test competing callers, an upstream race, a lost preparation response and one untouched source ref.
- [x] 5.4 Integrate bounded read-back and reconciliation. Test crashes before and after publication, confirmed descendants, explicit rejection, unknown outcomes and retry without a duplicate write. Document operator recovery.
- [x] 5.5 Expose the merge endpoint with caller binding, revision, strategy and idempotency key. Verify advisory approvals and checks, unchanged direct pushes and denial after lost access.

## 6. Web, CLI and MCP

- [x] 6.1 Add list, search and creation to managed and linked repository pages. Test navigation, pagination and server-rendered responses with mixed and hidden requests.
- [x] 6.2 Add conversation, inline diff, outdated feedback, reviews, checks and close or merge controls. Test stale submissions, unavailable strategies, uncertain publication and absence of protected data in client payloads.
- [x] 6.3 Add origin-bound gateway forwarding and the CLI PR client. Test profile selection, repository mapping, forbidden redirects and no credential forwarding to other origins.
- [x] 6.4 Implement and document all gfct pr commands and JSON output. Test hidden and missing parity, unchanged local files, stale revisions and interrupted merges without retry.
- [x] 6.5 Extend MCP discovery and tools with explicitly consented writes. Test read-only token compatibility, tool annotations, wrong resource, revoked membership and parity with API authorization. Document the revised connector contract.

## 7. Integration verification

- [x] 7.1 Exercise mixed and single-folder PRs end to end across Web, API, CLI and MCP with OIDC, two repositories and no upstream user account. Verify opacity through pushes, revocations and terminal states.
- [x] 7.2 Run full server Rust checks with and without telemetry, CLI checks and Web tests and build with worktree-local Cargo targets. Record results and resolve regressions.
- [x] 7.3 Run the repository E2E matrix including core, OIDC R6, multitenant, security and load suites using isolated projects. Confirm the direct push and rewrite recovery baselines.
- [x] 7.4 Validate the final change with openspec validate add-filtered-pull-requests --strict and verify the four capability deltas against the tested behavior.

## Local verification, 2026-12-21

- Server formatting and Clippy with warnings denied passed. The full suites
  passed both without SaaS telemetry and with telemetry. After adding the
  ambiguous-base and oversized-delta regression, all 13 gateway facet tests
  and Clippy passed again in each configuration.
- CLI formatting, Clippy, build and all 119 tests passed.
- Web type checking and production build passed. With a local PostgreSQL
  instance, 501 tests passed. Eight pre-existing tests require an external
  DEMO_REPO checkout and were skipped.
- The native cross-client test passed on managed and linked repositories.
  It includes signed producer requests, scoped MCP discovery, a force push,
  a fresh gateway cache after source deletion, revocation and mixed merges.
- All nine existing E2E suites passed in isolated projects (core, OIDC R6,
  multitenant, phase0, security parts 1 and 2, load parts 1 through 3).
  These ran before the final PR-specific admission, size and read-back
  refinements. The subsequent server and native PR tests include those changes.
