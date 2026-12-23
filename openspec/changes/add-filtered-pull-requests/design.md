# Design

## Context

See [ADR-025](../../../docs/adr/ADR-025-filtered-pull-requests.md) and the
[Foundation 2 handoff](../add-main-governed-branches/design.md#foundation-3-handoff).
The gateway resolves a fresh default-branch policy before projecting branches.
Two projected tips can conceal a real upstream change. Neither comparing those
tips alone nor granting access to everyone who sees both branches proves that
a conversation is safe. The Web control plane owns workspace membership,
repository identity, PostgreSQL and MCP. The gateway owns Git and policy.

## Goals / Non-Goals

- Give all four clients one authorization and review contract. Keep authorization
  independent of UI state, repository hosting mode and upstream accounts.
- Preserve direct push behavior, historical access boundaries, per-commit checks
  and exactly one conditional target update per attempted merge.
- Keep CI execution and secrets in Foundation 4. Do not mirror PRs on the host,
  add approval gates, change permission syntax or auto-delete source branches.

## Decisions

### 1. Bind review to immutable evidence

Use an additive migration under `web/db/migrations`. Use the composite
`workspace_repos(id, workspace_id)` key from migration 0003 for each parent.
Carry the same tenant and repository through composite child references.
Use internal UUIDs, database timestamps and constrained states. A public
number is meaningful only in the resolved repository.

| Record | Data and invariants |
| --- | --- |
| PR counter | Increment a repository row atomically in the insert transaction after authorization. Rollback restores the counter. Never expose the high-water mark. |
| Pull request | Unique repository number, immutable opener issuer and subject, source and target names, title, body, current revision, state and creation time. |
| Revision | Private base, source and target commits, immutable scope evidence, random public revision token and creation time. Keep the same token while the comparison is unchanged. |
| Comment | Author identity, text and revision. Inline anchors require a path, old or new side and line together. Validate against that revision's diff. |
| Review | Reviewer identity, revision, opinion and optional text. Keep previous versions for context. |
| Merge attempt | Unique operation key, actor, revision, strategy, checked target, intended commit and outcome. At most one unresolved attempt per PR. |
| Check run | Repository, PR, revision, opener binding, input manifest, producer key, name, state, conclusion and timestamps. Unique delivery identity per revision and producer. |

Index repository, state and number for listing and parent revision keys for
threads and runs. Store evidence rather than cached grants or raw credentials.
Persist private revision evidence and the bounded patch in PostgreSQL outside
the served heads. These immutable snapshots survive cache rebuilds, Git
pruning and source deletion without pinning entire source histories. Only serve a recovered diff after the gateway verifies the
original evidence against current history. If provenance cannot be proved,
withhold it. Deleting the repository removes its records and retained objects.

### 2. Establish the entire scope before reading content

Extend the signed internal facet API used by `web/lib/gateway-facet.ts`.
Resolve the repository from membership and server-side storage mapping. Pass
only the authenticated subject, issuer and verified emails. Resolve the visible
branch set before looking up user-supplied names, as in
`server/crates/gateway/src/proxy.rs`. Use one verified main snapshot for both
branches. Require distinct live heads by name and a proven common base for
open comparisons. A hidden or suspended branch fails like a missing one.

For an open PR, compute the unique upstream merge base and walk commits reachable
from the source excluding the target. Derive a private manifest from tree entries
before loading file bodies. Cover old and new paths, deletions, additions,
intermediate changes even when reverted, and the base-to-source diff. Include
every introduced parent edge at a join. Do not depend on rename similarity
or a truncated diff. Exclude unrelated target-only changes. Empty proposals
cannot open. Reject ambiguous bases and incomplete or over-budget walks.

For each required old and new image prove path access and historical visibility
under the caller's current main-derived periods, retained moves and identity.
Require proof even where projection collapsed a commit. Match the private
manifest to the permitted images before fetching blobs or rendering a diff.
Never use a viewer-supplied SHA or path as proof. Present the base-to-source
diff with safe text hunks and binary markers. Escape user text and avoid
automatic links, embeds or cross-references to protected resources.

Every operation checks the union of the live comparison and retained PR
revisions. Persist a new revision before serving it or accepting feedback, with
a version comparison to serialize updates. A later rewrite cannot lower the
conversation's sensitivity. Recheck the version and freshness before response
or mutation. Freeze the last reviewed evidence on close or merge. Frozen
reviews do not depend on the source ref still existing. A later re-grant must
pass the original history bounds. Deny missing evidence even to the opener.

For example, a frontend-only reader can see both branch names and individual
frontend commits. The addition of one backend commit hides the entire PR.
Removing that file later cannot disclose a thread that mentions it. A writer
of both folders can still merge without access to unrelated finance files.

### 3. Share one public service across all interfaces

Use repository-scoped routes under `/api/v1/workspaces/{workspace}/repos/{repoId}/pulls`.
Resolve the stable repository ID from the caller's authorized managed slug or
linked name. No public response needs a private storage name, upstream OID,
hidden count or global sequence. Use private no-store responses. Handle
session writes with origin checks. Bound text, paging, patch bytes and request
rates. Deny unknown fields that attempt to set the actor, scope or status.

| Operation | Contract |
| --- | --- |
| GET collection | Filter by state and search authorized titles, descriptions and discussion. Use descending visible numbers for keyset pagination. |
| POST collection | Source, target defaulting to the configured default, title and optional description. Return number and revision. |
| GET number, diff, comments, reviews, checks | Reauthorize the parent before resolving any child. Mark previous feedback outdated. |
| POST comments, reviews | Require the viewed revision. Validate optional anchors. No required approvals. |
| POST close, merge | Require the viewed revision. Close by opener or authorized writer. Merge also requires strategy and an idempotency key. |

Compute the authorized set from bounded batches of private evidence before
looking up a requested number or searching text. Use the same path for misses
and denials. Select bodies only for authorized IDs. No per-guessed-number
projection or upstream fetch. Recompute authorization for every request. Bind stored patches to the exact
revision and recheck all history frontiers against the current policy. On a
repository-wide outage return a uniform unavailable response. For a hidden
record use the same fixed 404 body, headers and timing class as for a missing
one. Avoid protected values in telemetry, errors, analytics and client payloads.

- Web uses existing session and workspace checks for both repository URL forms.
  Provide a list, creation form, conversation, changed files, checks and merge
  controls. Render authorized data on the server. Keep stale edits local on conflict.
- CLI uses the selected profile for the Git remote origin. Route authenticated
  PR requests through that gateway origin to the control plane using a trusted
  internal caller binding. Resolve repository identity server-side. Never send
  the stored token to a URL obtained from repository content or a redirect.
- MCP calls the same service through the existing workspace resource. The
  pending connector specifications only allow reads. Extend tool discovery
  with PR reads and separately consented PR writes. Existing tokens cannot
  mutate. Require a verified write scope, fresh membership and per-operation
  authorization. Keep existing repository tools read-only and annotate
  mutations accurately. Reconcile the pending connector's Read-only requirement
  when syncing its unarchived changes, without editing their history.

### 4. Publish one checked target update

The gateway first computes a deterministic candidate under the write lock
without publishing it. The coordinator then claims the open revision and
persists the candidate and checked target in one short database transaction.
A pending attempt fences competing merge, close and revision changes. Use a
dedicated authenticated gateway operation, keeping client receive-pack linear.
Share admission, deadlines, repository lock, upstream writer and outcome logic
with `server/crates/gateway/src/push.rs`. The control plane cannot supply a
prepared Git tree, an arbitrary actor or a permission override.

1. Under the existing write lock refresh heads, main policy, caller, both visible
   branches and retained scope. Compare the private source and target heads to
   the reviewed evidence. Abort stale or ambiguous attempts before publication.
2. Build in an isolated repository from complete trees. Validate the incoming
   range in order and the actual generated changes with `check_push` or
   `check_branch_push` as appropriate. Preserve size, mode, name, hidden-path,
   move, directory, permission format and same-readers checks. Include both
   sides of moves and changes absent from the final diff. Require write for
   each edit and creation parent, folder admin for permission changes and
   repository admin for organization edits. Never trust a side policy file.
3. Require a linear source series for publication in this version. The review
   path can still inspect a DAG. For squash, make one checked child of the target from a clean three-way
   result. For rebase, replay a linear source series onto the target and
   validate each resulting commit. For merge commit, use the clean result
   and ordered target and source parents. Verify the whole introduced history
   and the resolved delta against the target. Reject conflicts, ambiguous
   histories, empty commits or unprovable changes without publishing. Use
   fixed neutral generated messages. Never append PR text or a PR reference.
4. A mixed PR is valid even when a combined commit is forbidden. Offer rebase
   for separately valid commits. Fail a disallowed strategy explicitly after
   authorization. No automatic fallback or partial push.
5. Only after the claim commits, call the gateway again with the intended ID.
   Repeat the locked checks and reconstruct the exact candidate. Reject a
   mismatch without writing. Use one exact expected-old lease on the target
   and bounded uncached read-back. Keep the source intact. The gateway alone
   writes upstream. The projection engine observes the resulting history.

Git and PostgreSQL have separate commit points. Never hold a PostgreSQL
transaction while waiting for the repository lock. Record success only after
proof of the intended tip or a proven descendant under the existing outcome
rules. On definite rejection return to open. On timeout, crash or uncertain
read-back retain the attempt and forbid a second write. Reconcile by checking
the recorded target and intended commit with the gateway. A lost acknowledgement
does not authorize replay. Every claimed attempt includes a prepared commit.
An ambiguous prepared attempt remains pending
until conclusive evidence or explicit operator resolution. Recheck access
before disclosing the result, even if the caller just lost access.

### 5. Leave a narrow interface for Foundation 4

Only an authenticated producer bound to the repository may register or advance
a run via the internal check API. Derive the immutable opener from the PR and
bind the revision. Recheck membership, identity and access at dispatch using
the opener alone. Never borrow the most recent pusher's rights. Reject stale
or unverifiable input manifests. Record every file and version made available
to the job, including any wider checkout. Require the immutable revision evidence as a minimum. The trusted checkout
service attests to all additional inputs. Keep its credentials outside jobs.

Allow idempotent queued, running and terminal updates. Preserve earlier results
on their revision. Authorize the parent PR and full run manifest before exposing
any part of the run. Suppress unauthorized runs even in aggregates and links.
Future log and artifact routes must repeat the check. No runner, secret storage
or executable workflow is introduced here.

## Risks / Trade-offs

- Sequential numbers expose gaps. Accept that signal only. Never return the next
  allocation or use it for pagination.
- Full history checks can be expensive. Batch graph work and enforce existing
  gateway limits. Never treat a partial walk as proof.
- Closed and merged requests are never pruned. A direct read examines one
  request. A list of open or pending requests skips the history and counts
  exactly. Any other list walks it from the newest request and stops at 100
  visible matches. A search or filter with fewer matches still walks it all:
  narrowing it by unseen metadata first would expose hidden requests by timing.
- A direct read of an unknown number sends the gateway a comparison that always
  fails, so it takes the same path as a hidden one. The gateway checks ancestry
  before paths and stops at the first missing proof, so a hidden request can run
  a few more ancestry checks. This can hint that a number is in use, which
  opening a request already reveals, and how much history that request covers.
  Checking every path before any ancestry in the gateway would close the gap,
  except for requests hidden only by their history.
- Stored discussion may quote unrelated content manually. Show the audience
  before posting and avoid automatic inclusion of protected context.
- A stale or missing source can make an open PR unavailable. Prefer withholding
  data to reconstructing a comparison from untrusted client input.
- Existing specifications still describe older branch and MCP behavior. Use
  ADR-023 and ADR-024 plus their active deltas for client pushes. Keep server
  merges separate and reconcile connector discovery before archival.

## Migration Plan

1. Deploy additive tenant-bound tables and indexes. Validate on new and
   populated databases and verify that no existing repository changes policy.
2. Deploy internal gateway support before enabling public routes. Keep unavailable
   capabilities closed on older gateways. Enable reads and writes only after
   the authorization, recovery and cross-client E2E suites pass.
3. On rollback disable new operations, drain or reconcile pending attempts and
   retain the data. Never reverse an upstream merge automatically. Restore
   the previous UI and CLI without changing direct push behavior.

## Verification and operations

See [Native pull requests](../../../docs/pull-requests.md) for deployment,
comparison limits, recovery, the producer contract and the local OIDC
integration test. The tests cover the Web service with real PostgreSQL, the
standalone Next application, gateway, CLI and MCP. The upstream Git host,
installation-token service and OIDC issuer are local fixtures.
