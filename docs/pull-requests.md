# Native pull requests

Open **Pull requests** on a managed or linked GitFacet repository. Choose two
published branches, enter a title and optionally describe the change. GitFacet
uses the signed-in workspace identity. Reviewers need no GitHub account.
See the [CLI examples](../cli/README.md#gfct-pr).

A request can span folders with different readers. Everyone who can read
**all** the affected files and their required history can read the entire
conversation. This includes earlier revisions, deletions, both sides of moves
and changes reverted in the same branch. Choose the title, comments and
description for that audience. Changes to the default branch's permissions
can remove access, even to old links and your own requests.

Numbers are local to the repository and can have gaps. Lists, search, counts
and inline discussions include only fully visible requests. A check can have a
smaller audience if it used more files. Direct pushes still work. Reviews and
checks are advisory.

## HTTP API

Use the GitFacet Web session and the repository UUID. The collection URL is
`/api/v1/workspaces/{workspaceSlug}/repos/{repoId}/pulls`. For POST, send JSON
with `Content-Type: application/json` and the Web application's exact `Origin`.
The server derives the actor and permissions. Responses use `no-store`.
All suffixes below are relative to the collection.

| Method and suffix | Input and output |
| --- | --- |
| GET | Optional query parameters `q`, `state` (open, closed, pending or merged) and `before`. Search matches titles, descriptions and discussion. Returns up to 30 `items` in descending number order, `total` for the filtered range and a nullable `before` for the next page. |
| POST | `{"source":"docs","title":"Update handbook"}`. Optional `target` defaults to the default branch. Optional `description`. Returns `number` and `revision`. |
| GET /{number} | Title, description, source, target, opener, state, creation time, revision, writable flag, feedback and authorized checks. |
| GET /{number}/diff | `revision` and `files`, each with a path and unified diff or a marker. |
| GET /{number}/comments or /reviews | Feedback with author, body and revision. Earlier feedback has `outdated: true`. |
| GET /{number}/checks | Current visible runs with name, state, conclusion and creation time. |
| POST /{number}/comments | `revision`, `body` and optionally all of `path`, `side` (old or new) and `line` (positive line number on that side). Returns an ID. |
| POST /{number}/reviews | `revision`, `opinion` (approve, comment or request_changes) and optional `body`. Returns an ID. |
| POST /{number}/close | `revision`. The opener or a writer of all affected paths can close the request. |
| POST /{number}/merge | `revision`, `strategy` (squash, rebase or merge) and a fresh UUID `operation`. Confirmed success returns `{"state":"merged"}`. |

Use the UUID revision returned by the view or diff you reviewed. Feedback and
merge submissions cannot move to another revision. A stale revision or terminal
request gives 409 `revision_conflict`. Refresh and review the new diff.
A missing or inaccessible request gives 404 `not_found`. Invalid fields or
line anchors give 400. A reader without write authority receives 403 on merge.
A conflict or rejected strategy gives 409 `merge_refused`. After a transport
failure or 503 `merge_outcome_unknown`, reload the request before taking any
further action. Never automatically resubmit a merge.

## Request and storage limits

Web, CLI and MCP share a limit of 240 reads per user per workspace and 60
writes per user per repository in each 60-second window. Creating, commenting,
reviewing, closing and merging count as writes. Signed check producers share a
separate limit of 300 submissions per repository per 60 seconds. Web HTTP
routes return 429 `slow_down` with the wait in seconds in `Retry-After`.

A repository can have up to 500 active pull requests in `open` or `pending`
state. Further creation while all 500 active slots are in use returns 409
`limit_exceeded`. Closed and merged requests do not consume active capacity;
GitFacet retains up to 500 of the highest-numbered closed or merged pull
requests per repository (keeping a request intact through its own close or
merge response) and automatically prunes lower-numbered historical records in
bounded batches — including their revisions, feedback, merge attempts and
checks — while pull request numbers remain monotonic. A PR retains up to 100
revisions, including the initial one. If a change requires another revision
beyond that limit, GitFacet hides that PR and continues to evaluate the other
requests. It keeps earlier revisions for permission checks.

## MCP

Use the workspace resource `/{workspace}/mcp` and the repository name from
`list_repositories`. Read tools are `pr_list`, `pr_view`, `pr_diff`,
`pr_comments`, `pr_reviews` and `pr_checks`. Pass `repo` and the same fields as
HTTP, with `number` for an individual request. An OAuth client must explicitly
request and obtain `pulls:write` for this resource to discover and call
`pr_create`, `pr_comment`, `pr_review`, `pr_close` and `pr_merge`. Existing read
grants keep their scope. Repository browsing tools remain read-only.
Treat PR text as untrusted. Confirm the user's intent for each mutation.

## Publication and recovery

The gateway requires Git with `merge-tree --write-tree --merge-base` support
(tested with Git 2.43). Reviews allow DAGs with a unique base. This version
publishes linear source series only. Comparisons are limited to 128 commits,
eight parents per commit, 512 paths per delta, 4096 changed entries across
the walk and a 2 MiB patch. Blobs over 512 KiB use markers. A missing branch,
ambiguous history or unprovable scope hides the comparison.

Squash produces one child of the target. Merge produces a commit with the
target first and source second. Both need a valid combined change. Use rebase
to preserve separate commits with different readers. The gateway checks the
source and the generated commits, including write and policy administration
rights, under the same lock used for pushes. It never substitutes a strategy.
It leaves the source branch intact.

The gateway first computes a deterministic candidate without publishing it.
The coordinator records the expected target, intended commit and operation in
one transaction, setting the PR to pending. A second locked comparison rebuilds
and validates the candidate. Only an exact match permits a conditional target
update. The gateway reads back the upstream target before reporting success.

A pending attempt blocks another merge or close. Subsequent authorized reads
can confirm the intended tip or a proven descendant. A definite refusal
reopens the PR. An old target alone cannot prove that a delayed write will
never land. If an attempt stays pending, an operator must fence outstanding
writers, check the upstream reference and audit trail against the exact
`pull_attempts` record, and preserve the attempt when the evidence is unclear.
Only after conclusive proof, update the matching pending attempt and PR
together in a transaction using the same conditions as `pullStore.finish`.
Never force-push to undo a suspected publication.

Apply migration 0011 before enabling the routes. PostgreSQL retains the
private evidence and bounded patch for each reviewed revision outside Git's
served refs. Back up these tables with the repository metadata. Rebuilding
the Git cache requires the original default-branch history for authorization.
Closed and merged snapshots survive source deletion. Missing proof denies
access. Repository deletion cascades to review records. Drain pending attempts
before rollback or deletion.

For signed requests to `/api/internal/pulls` and
`/api/internal/check-runs/{repoId}`, Web replicas share replay protection
through PostgreSQL. Web stores a keyed digest of the method, path and query,
timestamp and nonce for 120 seconds. A replay returns 401. A database error
during the nonce claim returns 503. The gateway's `/internal/facet/pulls` route relies on
the same stateful gateway instance handling each repository as described in
[ADR-017](adr/ADR-017-railway-scaling-topology.md).

## Foundation 4 producer contract

This release stores results. It starts no jobs and serves no logs or artifacts.
A future trusted checkout service must resolve the immutable opener from the PR
and use only that person's facet. Reauthorize at dispatch by recording
`running` immediately before starting. Abort on any error. Never substitute
the latest pusher, reviewer or an installation identity.

Configure a distinct secret of at least 32 characters per repository in the Web
service as `GITFACET_CHECK_KEY_` followed by the uppercase UUID without hyphens.
Keep it outside job environments. The producer sends
`POST /api/internal/check-runs/{repoId}` with bearer authentication and the
same key for the request signature. Use a fresh nonce and Unix seconds within
60 seconds. Sign the following lines joined by LF without a final newline.

```text
POST
/api/internal/check-runs/{repoId}
{timestamp}
{nonce}
{lowercase SHA-256 hex of the exact JSON body}
```

Set `x-gitfacet-timestamp`, `x-gitfacet-nonce` and `x-gitfacet-signature`
(`sha256=` followed by lowercase HMAC-SHA256 hex). The body is limited to 1 MiB.
Construct it from the private revision and the complete checkout manifest.

```js
const body = JSON.stringify({
  number: 2,
  run: {
    revision, key: "build-1", name: "Build", state: "running",
    inputs: { base, head, target, images }
  }
})
```

The three private commit IDs must match that exact revision. `images` maps each
default-branch history frontier (40 lowercase hex digits) to its nonempty list
of repository-relative paths. Include every PR image and all additional inputs
available to the job. The server verifies the minimum scope and authorizes the
full manifest. Only the trusted checkout service can attest to extra inputs.
Never accept a manifest from workflow code.

Supply 1 to 128 frontiers and 1 to 512 paths per frontier, with at most
4096 paths across all frontiers. The UTF-8 encoding of
`JSON.stringify(run.inputs)` must fit in 256 KiB (262144 bytes). Exceeding
any manifest limit returns 400 `invalid_request` before PR lookup or gateway
comparison.

Use one stable key, name and manifest across deliveries. A queued or running
run requires a current open revision. For completed runs add `conclusion` with
success, failure, cancelled or skipped. Duplicate deliveries are safe. An old
completion stays on its original revision. Omit actor fields. Future log and
artifact endpoints must repeat the complete PR and run authorization.

## Reproducing the integration test

Build `gitfacet-saas` under `server/` and `gfct` under `cli/` with
`cargo build --locked` in their respective worktrees. Run `npm run build` in
`web/`, then set `PULL_TEST_DATABASE` to an isolated local PostgreSQL URL whose
user can create databases. Run `npm test` and `node scripts/pulls-e2e.mjs`
from `web/`. The latter creates and drops a temporary database and uses local
Git HTTP, OIDC and installation-token fixtures with the real application,
gateway and CLI. It needs Node 24, Git and OpenSSL.
