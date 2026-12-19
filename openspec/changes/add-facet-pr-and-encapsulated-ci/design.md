# Design

## 1. Baseline and trust boundaries

The change builds on the current `origin/main` architecture.

- `server/crates/facet-engine` owns `MainRepository`, `FacetRepository`, `FacetProjector`,
  metadata refs and the freshness/revocation fences described by ADR-021.
- `server/crates/acl` parses `.permissions`, resolves `.org/identities.yaml`, applies inherited
  grants and runs `check_push` with the existing refusal ordering.
- `server/crates/gateway` owns Smart HTTP routes, upload/receive-pack admission, push locks and
  no-leak protocol responses. The gateway remains the authority for Git content and writes.
- `web/` uses Better Auth sessions and the existing server-side repository checks. New routes must
  resolve the caller before loading a proposal, technical repository, workflow, log or artifact.
  The existing `/api/auth/[...all]` Better Auth issuer remains the session/OIDC boundary,
  `/api/internal/repo-token` remains the trusted gateway-token boundary, and
  `/api/github/install`, `/api/github/callback`, `/api/github/access` and
  `/api/github/webhook` remain the GitHub App lifecycle and signed-delivery routes. New proposal,
  CI and environment handlers belong under `/api/org/repos/[id]/...` and must use the same
  server-side repository-root checks used by existing repository routes.
- Existing `workspace_repos`, `github_installations`, `github_webhook_deliveries`,
  `workspace_service_accounts` and `workspace_service_account_secrets` tables provide the
  tenant/integration and service-account boundaries. The change adds scope, provider, environment,
  proposal, check, review, log and artifact tables with foreign keys to those records rather than
  putting CI state in Git commits.
- `server/modules/identity-oidc` and ADR-015 remain the identity boundary. Technical jobs use
  `agent-<id>` service accounts with a bounded `write` grant.
- The `gfct` CLI remains the authenticated user interface. It receives no technical repository
  credential and never prints a secret value.

GitHub is an execution and storage dependency for technical repositories. It is not the source of
truth for customer permissions, proposal visibility or merge authorization. GitFacet stores the
opaque mapping and checks GitHub webhook signatures before accepting state changes.

## 2. Scope model and technical repositories

A CI scope is a canonical relative folder path. Normalize Unicode, reject `..`, empty components,
absolute paths and `.git`, and compare bytewise after normalization. The root scope is allowed only
for a repository admin. A row is keyed by `(workspace_id, repo_id, scope_path)` and contains a
provider mode, an opaque technical repository ID, a service-account ID, workflow policy hash and
reconciliation state.

For each scope, `FacetEngine` materializes the caller-independent scope facet from `main` by using
the service-account identity and the path filter. The export path follows PR #280's explicit facet
export behavior. It sends only the selected facet ref and verifies that no alternate, metadata ref,
hidden object or unscoped path is reachable. The technical repository is private, has no customer
clone route, and is never included in a Git advertisement from the source gateway.

The first export creates the technical repository and then atomically writes the scope facet,
`.github/workflows/` policy and a generated provenance file containing the source repository ID,
scope path, `main` SHA and facet SHA. Reconciliation is idempotent and uses a per-scope lock. A
filter change rotates the technical repository generation and revokes its old token, following the
rotation rule established in PR #280.

## 3. GitHub provider and Actions API

### Managed organization

Phase 1 uses a GitFacet-owned GitHub App installed only in a managed private organization. The App
gets repository-scoped `Administration: read/write` for technical-repository lifecycle,
`Contents: read/write`, `Metadata: read`, `Actions: read/write` for dispatch, runs, logs, artifacts,
variables and secrets, `Checks: read/write`, `Deployments: read/write`, and the minimum
`Pull requests: read/write` permission required to correlate technical checks. The App is never
installed on the customer source repository. Each tenant has a quota for repositories, concurrent
runs, minutes, artifact bytes and log retention. Quota exhaustion returns a bounded `503` and never
falls back to another tenant's repository.

### BYO organization

Phase 3 adds a customer GitHub App installation selected by workspace. Installation IDs and tokens
are stored in the existing encrypted integration pattern and are never interchangeable with the
managed App. The customer owns GitHub billing and organization policy. GitFacet still creates one
technical repository per scope and uses the same server-side ACL and proxy. BYO does not grant
GitHub access to the source repository beyond the technical repositories selected by the customer.

### Event flow

1. A source `main` push or proposal update obtains the repository push lock.
2. `FacetEngine` projects the affected scope facets and writes a new export generation.
3. GitFacet updates the technical repository's `main` or ephemeral `pr/<id>` ref with a lease.
4. GitHub runs `pull_request` or `push` workflows according to the event and `concurrency` group.
5. GitHub webhooks for workflow runs, check runs, deployments and deployment reviews are verified,
   deduplicated by delivery ID and stored with the canonical source SHA and facet SHA.
6. The web API and badges resolve the caller's current scope rights before returning status,
   filtered logs, artifact metadata or deployment approvals.

A missing or invalid webhook is ignored with an audit event. The next reconciliation polls GitHub
using the technical repository's scoped installation token.

## 4. Job identity, workflow policy and threat model

The workflow job facet is always the scope's dedicated `agent-*` service account. The PR author,
reviewer and Better Auth session are metadata used for review authorization only. The service
account's current rights are resolved from `main` at job dispatch. It receives the scope's inherited
rights and never receives repository-root admin rights.

Each scope contains a policy file at `scope/.github/workflows/.permissions` with `inherit: false`
and an explicit `admin: write` grant. The gateway rejects a proposal or direct `main` push that
changes a workflow definition unless the caller is an admin at that exact policy path. Server-side
validation rejects actions with unpinned mutable references, paths outside the scope, unsupported
permissions escalation, unapproved reusable workflow sources, and secret references not declared by
the environment.

Threat invariants are:

- A workflow cannot read another technical repository or source path.
- A PR cannot cause a secret-bearing job to run on untrusted code without an admin approval event.
- A `pull_request` run never receives `production` secrets.
- Secret values never occur in GitFacet database plaintext, responses, logs, artifacts, comments or
  audit fields.
- A caller with no scope grant receives the same status, body and timing class as an unknown scope.
- Revocation on `main` is checked immediately before dispatch, log/artifact access, approval and
  merge. Existing GitHub jobs are cancelled or marked revoked when the fence detects a removed grant.
- Technical repository names, branch names, object IDs, hidden paths and workflow contents are
  filtered by the caller's current `.permissions`.

## 5. Scope environments, variables and secrets

Environment rows are keyed by `(repo_id, scope_path, environment_name)`. Names are limited to
`ci`, `staging` and `production` in Phase 1, plus customer-defined non-protected names in Phase 3.
Variables and secret names are child records of this key. A variable name is visible to `write` and
`admin`; a secret value is never readable after submission.

`admin` can create, rotate and delete values, edit workflow definitions, and approve a protected
production deployment. `write` can trigger `ci` and `staging`, view variable names, status, logs
and artifacts, and open PRs. `read` can view status, logs and artifacts. No access hides the
scope, environment, jobs, names, logs and artifacts.

The UI uses a scope/environment form with explicit protection labels and an approval timeline. The
CLI commands are:

```text
gfct ci env list <repo> --scope build
gfct secret set <repo> --scope build --environment staging NAME --value-file ./token
gfct secret import <repo> --scope build --environment staging .env
gfct ci run <repo> --scope build --workflow check.yml --input mode=full
gfct ci approve <repo> --scope build --environment production <deployment-id>
```

`--value-file` and `.env` are read locally by `gfct`; values are sent once over the authenticated
API. The server obtains the GitHub environment public key and encrypts the value with LibSodium
sealed-box semantics before calling the GitHub Actions Environments API. Only the encrypted value
or GitHub's write acknowledgement is retained. The API returns a secret name and last-rotated
metadata, never a value. Imports reject duplicate keys, comments with ambiguous syntax and values
larger than the configured limit.

`workflow_dispatch` accepts a schema-checked input map. `schedule` jobs are dispatched by GitHub
and use the same service account and environment policy. `concurrency` groups are preserved and
namespaced by technical repository and scope to prevent cross-scope cancellation.

## 6. Linear proposals and pull requests

A proposal record contains an opaque ID, author identity, `base_main_sha`, a linear list of
canonical commits, touched paths, per-scope facet SHAs, review state and merge state. It is not a
served Git branch. A client may upload a proposal commit chain through the gateway or create it in
web UI. Each update checks the latest `main` under a compare-and-swap and rejects non-linear history.

The effective authorization head is always current `main`. Proposal commits cannot change
`.permissions`, `.org/identities.yaml`, `.org/groups/` or workflow policy in the initial phases. If
an admin-only metadata phase is enabled, the server runs `gfct validate` and the same ACL
`check_push` used by `server/crates/gateway/src/push.rs`, verifies `different-readers`, and writes
only after a current-main compare-and-swap. A proposal never grants its author access to its own
changed content.

For each update, GitFacet computes the touched scope set. It exports only those scopes to an
`pr/<id>` branch in their technical repositories. The mapping table records `(proposal_id,
scope_path, facet_sha, canonical_proposal_sha, workflow_generation)`. GitHub checks are accepted
only when the mapping and source `main` base still match.

Review routes implement the SEC-29 rule before loading any record. A reviewer sees only proposals
whose changed paths they may read. Comments are scoped to the intersection of proposal readers and
cannot quote hidden paths or include unfiltered job output. A new commit, base change, workflow
policy change or permission revocation sets all approvals to invalid and cancels pending protected
jobs. Reviewers with different rights cannot create a single approval that implies access to all
changed scopes.

Merge is a server-side operation. It rebases or replays the proposal onto current `main`, runs
`check_push`, validates the resulting tree and writes one-parent commits under `FacetEngine`'s push
lock. A stale base is reported without exposing new hidden paths. Any two-parent commit, merge
commit object, force update or tag update is rejected.

## 7. PR-to-CI checks, logs and artifacts

GitHub `pull_request` checks are associated with the canonical proposal and displayed as live
badges. The API stores only bounded metadata and a redacted log/artifact index. Log lines and
artifact paths are filtered by scope before streaming. Secret-looking values are redacted again at
the proxy boundary. Download URLs are short-lived, repository-scoped and generated only after the
caller check. An artifact from a hidden scope returns the same `404` as an unknown artifact.

Secret-bearing jobs are allowed only for a trusted proposal from the same repository, with no
workflow or policy edits, no cross-scope changes and an explicit admin-approved deployment when
required. `ci` and `staging` may run for trusted `write` callers. `production` uses a protected
GitHub Environment and cannot be reached from a PR event. A production deployment is dispatched
from the approved linear `main` SHA and requires a fresh admin approval after every new commit or
permission change.

## 8. Concrete REC+ validation fixture

The acceptance fixture merges `eltonio450/rec`, `eltonio450/rec-build` and `secretariat` into one
GitFacet repository. It defines these scope paths and workflow mapping.

| Scope | Workflow | Trigger and expected gate |
|---|---|---|
| `build/` | `check.yml` | `pull_request`, no secrets, required check |
| `build/` | `ci.yml` | `pull_request` and `push`, service-account job facet |
| `build/` | `deploy-staging.yml` | `push` to `main`, protected staging environment |
| `build/` | `deploy-production.yml` | approved `main` deployment only, production secrets withheld from PRs |
| `crm/` | `crm-diff.yml` | `pull_request` and manual dispatch with `mode` input |
| `ops/` | `backup-drive.yml` | `schedule` cron, service account, no PR secret injection |
| `leads/` | `check-meta-leads.yml` | `pull_request` and scheduled validation, filtered logs |
| `veille/` | `veille.yml` | `schedule` cron and manual dispatch, concurrency cancellation |

The fixture imports exactly 18 secret slots, grouped by the workflow that consumes them.

| Workflow group | Secret names |
|---|---|
| `deploy-staging.yml` | `NETLIFY_AUTH_TOKEN`, `NETLIFY_SITE_ID`, `NETLIFY_TEAM_ID`, `CLOUDFLARE_API_TOKEN` |
| `deploy-production.yml` | `PRODUCTION_DEPLOY_TOKEN`, `PRODUCTION_SITE_ID`, `PRODUCTION_APPROVAL_KEY` |
| `crm-diff.yml` | `INTERFAST_BASE_URL`, `INTERFAST_API_TOKEN`, `CRM_WEBHOOK_SECRET` |
| `backup-drive.yml` | `GOOGLE_DRIVE_CLIENT_ID`, `GOOGLE_DRIVE_CLIENT_SECRET`, `GOOGLE_DRIVE_REFRESH_TOKEN` |
| `check-meta-leads.yml` | `META_APP_ID`, `META_APP_SECRET`, `META_ACCESS_TOKEN` |
| `veille.yml` | `SENTRY_AUTH_TOKEN`, `TWILIO_AUTH_TOKEN`, `TWILIO_FROM_NUMBER` |

The test proves all of the following.

1. An author with `build/` write access can open a proposal, see `check.yml` and `ci.yml`, and
   trigger non-protected CI. The same author cannot see `crm/`, `ops/`, `leads/` or `veille/` data.
2. A `build/` workflow edit is refused unless the caller is an admin at
   `build/.github/workflows/.permissions`.
3. A proposal touching `build/` and `crm/` is either reviewed by readers of both scopes or split by
   `different-readers`. Its technical refs are created only in those two repositories.
4. Updating the proposal maps each scope `facet_sha` to the canonical proposal SHA and produces
   live checks, badges, filtered logs and artifacts.
5. The 18 values are write-only. A variable-name reader sees names and rotation timestamps, never
   values. A log/artifact containing a value is redacted or withheld.
6. A `schedule` run uses the dedicated service account and succeeds without a human author.
7. A PR that edits workflow policy or requests production secrets is held or fails closed. No
   production value reaches a `pull_request` job.
8. Revoking `build/` on `main` invalidates the open proposal, approvals and pending checks before
   the next API response.
9. Merge replays the proposal to one-parent `main`, refreshes only touched scope facets and rejects
   an attempted two-parent merge.

## 9. Rollout and recovery

Phase 1 ships behind a per-workspace feature flag and starts with a managed-org quota of one
technical repository and one concurrent run per scope. A reconciliation worker compares GitFacet
metadata with GitHub repositories, environments, workflow runs and deployments. A missing
technical repository or webhook gap blocks dispatch and reports a retryable status. It never falls
back to source-repository execution.

Phase 2 enables proposals for selected workspaces after the REC+ fixture passes. Rollback disables
new dispatch and proposal updates, cancels ephemeral branches, and leaves `main` and its facets
untouched. Phase 3 enables BYO only after installation, billing, webhook and quota reconciliation
are tested against a customer sandbox.

## 10. Validation commands

The docs-only change is validated with the repository's OpenSpec and formatting checks. The
implementation will additionally run focused Rust, web and GitHub API contract tests.

```text
OPENSPEC_TELEMETRY=0 npx --yes @fission-ai/openspec@2.4.1 validate add-facet-pr-and-encapsulated-ci --strict
npm run workflow-lint
npm run docs:check                         # if present in the checkout
cargo fmt --manifest-path server/Cargo.toml --all -- --check
```

The command list is intentionally conditional for scripts that are not present on `origin/main`.
