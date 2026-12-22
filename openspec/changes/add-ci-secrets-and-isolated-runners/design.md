# Foundation 4 design

## Scope and invariants

Foundation 4 adds write-only CI secrets and isolated Fly Machines or GitHub BYO execution on top of ADR-024's
single `main` policy authority. An environment is an isolated folder whose `.permissions` has
`inherit: false` and identities with access. The design has no `dev`, `ci` or `prod` environment
names and introduces no Postgres secret table.

The implementation keeps these invariants.

1. Fly deposits transit memory over TLS. GitHub BYO deposits use local sealed boxes.
   GitFacet never logs or persists deposit bodies.
2. A non-empty `secrets.ci` declaration is a closed, non-root folder with no `@all` grant and an
   effective declared human administrator. `secrets.local` is rejected in V1.
3. `main` is the only authority for secret declarations, workflow configuration, identity
   resolution, service rights and command bytes. A side branch cannot grant CI authority.
4. A secret folder maps to exactly one opaque Fly App or BYO repository. Its name is
   derived from the workspace, repository and canonical folder, not from customer names.
5. A job receives only a single opaque dispatch id. A bootstrapper must prove its provider OIDC
   identity and consume a queued job exactly once before it receives commands or a scoped Git token.
6. A job can expose only the names declared on current `main`. Removing a declaration blocks
   exposure before provider secret cleanup completes.
7. Run listings, single-run lookups and on-demand logs are authorized from current `main` rights
   for every recorded source folder and the workflow's containing folder.

## Existing implementation boundaries

The target is `origin/main` at the worktree base. The following existing symbols are the semantic
or integration boundaries. New Foundation 4 code should call these boundaries rather than create a
second ACL or facet implementation.

| Area | Existing source and symbols | Foundation 4 responsibility |
| --- | --- | --- |
| Permission syntax | `server/crates/acl/src/parse.rs`: `RawPerm`, `parse_permissions`, `permissions_dir`, `Acl::from_files`, `MAX_RIGHTS_FILE_BYTES` | Add optional declaration data to the parsed v2 model while preserving files without `secrets`. Keep values out of the model. |
| Push format | `server/crates/acl/src/push_policy.rs`: `Code`, `Refusal`, `PushContext`, `check_push`, `check_branch_push`, `needs_text`, `rights_kind`, `validate_change`, `validate_permissions` | Validate secret names, isolation guardrails and workflow paths. Use `Code::Format` for shape violations and existing generic authorization rendering for hidden targets. |
| Reader sets | `readers`, `readers_subset`, `same_readers` in `push_policy.rs` | Compare effective source-folder readers for the branch and pull-request anti-exfiltration predicate. `read+` means `read` or a stronger effective role. |
| History | `server/crates/acl/src/periods.rs`: `RightsHistory`, `RightsState`; `server/crates/acl/src/facet_periods.rs`: `Acl::compile_native`, `RightsHistory::view_native`, `NativePeriodRule`, `NativeView` | Exclude secret-name-only changes from visibility-period inputs. Preserve normal period boundaries when `inherit` or `grants` change. |
| Native facets | `server/crates/facet-engine/src/project.rs`: `classify_event`, `project_facet`; `server/crates/facet-engine/src/tree.rs`: `filter_tree_native_memoized`; `server/crates/facet-engine/src/freshness.rs`: `FreshnessGate`, `rules_semantically_equal`; `server/crates/facet-engine/src/refs.rs`: `commit_facet_transaction` | Reuse existing policy snapshots and transaction fences. A declaration-only edit invalidates CI metadata, not folder visibility or facet history. |
| Branch authority | `server/crates/acl/src/push_policy.rs`: `check_branch_push`; ADR-024 main snapshot | Treat side-branch `.permissions` and `.gitfacet/ci.yaml` as ordinary content with no authority until merge to `main`. |
| GitHub storage | `web/lib/github-storage.ts`: `generateOpaqueRepoName`, `isOpaqueRepoName`, `InstallationMutationQueue`, `createStorageTokenProvider`, `createStorageClient`, `request`, `createMockStorageBackend` | Reuse the bounded GitHub request, queue and token patterns with the separate CI App and runner organization. CI names have a separate derivation and must not use storage names. |
| Web storage facade | `web/lib/server/github-storage.ts`: `storageConfig`, `storageTokens`, `storageClient` | Keep CI App credentials and organization selection in a separate configuration boundary from managed storage. |
| Gateway routing | `server/crates/gateway/src/proxy.rs`: `Route`, `route`, `App` | Keep Git Smart HTTP and the internal claim boundary separate. The claim endpoint is authenticated by validated provider OIDC, not by a repository clone token. |

The implementation must not claim that a new symbol already exists in these files. New CI service
code can be introduced beside the existing boundaries, with tests that exercise the boundary
symbols named above.

## Permission representation and validation

### Parsed state

The existing `PermFile` and `Scope` carry effective visibility and grants. Foundation 4 adds a
separate optional declaration field to the v2 permission representation. The field stores only an
ordered or canonicalized set of names. It does not contain values, key ids, ciphertext, runner
names or GitHub identifiers. The order used for semantic comparison is sorted and deduplicated.

`parse_permissions` continues to accept the current v2 shape. It accepts a missing `secrets` key
for backward compatibility. A `secrets` value must be a mapping with only `ci`. `ci` must be a
sequence of unique strings with the schema pattern and 100-entry limit. `secrets.local` is rejected
with a clear V1 message. The JSON schema in `docs/permissions.schema.json` expresses the version,
array, uniqueness, quota and name pattern. The Rust validator remains authoritative for push-time
errors and isolation checks.

Validation is ordered to preserve existing refusal safety.

1. Existing path and identity authorization runs first. A caller who cannot edit the policy file
   receives the normal opaque authorization response.
2. The YAML mapping is parsed strictly with the existing duplicate-key and anchor protections.
3. Name syntax, duplicate names, quota and reserved prefixes return `Code::Format`.
4. `secrets.ci` is required to be empty at the root, and a non-empty list below the root requires
   an explicit `inherit: false` and no `@all` key in that file's `grants`.
5. The closed-folder check resolves grants against `.org/identities.yaml` and groups. At least one
   effective `admin` must be a human `type: user`. A service account never satisfies this guard.
6. A declaration on a non-default branch is parsed as ordinary text by `check_branch_push` and is
   not loaded into the main policy snapshot.

A declaration-only change has no effect on `Acl::compile_native`, `RightsHistory::view_native`,
`NativePeriodRule`, or `NativeView`. The facet event classifier must compare effective visibility
before scheduling a period or rewrite. A change to `inherit` or `grants` still follows the existing
period and freshness behavior.

### Schema and error contract

`secrets.local` is physically separate in the syntax even though its value is not accepted. The
error says that V1 supports only write-only `secrets.ci` and that a readable local feature will use
the reserved slot with an external OIDC vault. This prevents a future implementation from silently
moving a CI value into a readable local channel.

The schema's negative prefix pattern rejects `GITHUB_` and `GITFACET_`. The Rust validator repeats
that check so a schema consumer cannot bypass push control. Error text may identify the invalid
name when the policy file itself is visible to the pusher. Hidden-folder redaction continues to use
the existing `sanitize_directory_error` path in `push_policy.rs`.

## Workflow configuration

### Path recognition

A workflow is recognized only at `.gitfacet/ci.yaml` or `<dir>/.gitfacet/ci.yaml` where `<dir>` is
outside `.org/`. The path is compared after Git's normalized path checks. A case or Unicode variant,
symlink, submodule, file above 64 KiB, or `.org` descendant is refused. The existing `needs_text`
and path collision checks are extended so workflow text is available to validation while remaining
ordinary content on a side branch.

A workflow is not part of `.permissions` and does not grant itself rights. On `main`, `check_push`
checks the workflow folder admin before parsing. On a non-default branch, `check_branch_push` keeps
its existing policy-file rule and the workflow remains inert until merged.

### Strict document

The document is YAML 1.2 with duplicate keys, anchors, aliases and tags refused. Unknown fields are
refused. The shape is:

```yaml
version: 1
jobs:
  deploy:
    on: [push:main, pull_request]
    paths: [app/**]
    as: agent-deploy
    secrets_from: app/prod
    run:
      - ./scripts/deploy.sh
    timeout_minutes: 20
```

`jobs` is a non-empty map with stable job ids. `on` accepts one or more of `push:main`,
`push:branch` and `pull_request`. `paths`, when present, is a list of validated globs and every
literal or pattern prefix remains below the workflow's containing folder. `as` must name an
`agent-*` service identity in the `main` `.org/identities.yaml`. A person, undeclared identity or
service account with a forbidden grant is rejected.

`secrets_from` is optional and names at most one folder. The folder must exist in the `main`
snapshot, be `inherit: false`, have a non-empty `secrets.ci`, and be authorized for the pusher by
the `controle-push` ownership rule. The `as` identity must have effective `read+` on that folder.
`run` is a non-empty list of shell command strings or a single multiline script represented by the
same normalized command list. `timeout_minutes` defaults to 15 and accepts positive integers up to
60. The normalized document is hashed for the job record, while command bytes are read again from
`main` at claim time.

The workflow parser is strict on `main` and never evaluates a branch or pull-request copy. A job
change that alters `run`, `as`, `on`, `paths` or `secrets_from` is a workflow policy change even
when the file remains at the same path. It requires a human admin on the workflow folder. A job
with `secrets_from` also requires a human admin on the secret folder. The check is performed before
any existence-specific error, and hidden or missing folders use generic `non-autorise`.

## Managed Fly Machines and customer-owned GitHub runners

### Derivation and provisioning

Canonicalize the secret folder as the path used by `permissions_dir`, without a leading or trailing
slash. Runner derivations are domain-separated by an explicit type prefix so no legal folder path
can collide with the repository-level no-secret runner:

```text
Secret runner:    "secret"   + NUL + workspace_id + NUL + repo_id + NUL + canonical_secret_dir
No-secret runner: "nosecret" + NUL + workspace_id + NUL + repo_id
```

Hash the UTF-8 bytes with SHA-256, lower-case the digest, and take its first 24 hexadecimal
characters. Prefix with `gfct-ci-` for Fly or `ci-` for GitHub BYO. The derivation is independent of tenant, workspace or repository
handles and guarantees disjoint namespaces between any secret folder (even one named
`__nosecrets__`) and the shared no-secret runner.

Resolve a verified workspace organization and installation as `github_byo` first. Otherwise
use configured Fly Machines, failing closed when unavailable. Shared multi-tenant GitHub-hosted
`gitfacet-runners` repositories on `ubuntu-latest` are permanently excluded under the GitHub
Actions terms. Never pool customer minutes in a server default.

### Managed Fly Apps

Create with `POST /v1/apps` and verify `organization.slug` by GET on 409 or 422. For each job,
`POST /v1/apps/{app}/machines` with `auto_destroy: true`, `restart: {policy:"no"}` and a
versioned `FLY_CI_RUNNER_IMAGE`, preferably a digest. There is no workflow file or frozen
bootstrapper hash. Fly starts a new Firecracker microVM. Set `skip_secrets: true` and no
bindings without secrets. For a secret job use `config.processes[0]` named `ci` with
`ignore_app_secrets: true` and only `{env_var:name,name}` bindings from the dispatch allowlist.
Names already orphaned or revoked at dispatch cannot enter the VM. Block environment names
that can change the loader, shell or transport before the trusted entrypoint starts.

### GitHub BYO

The customer installs the CI App in its dedicated GitHub organization. Its installation token is scoped to
one derived repository for normal operations. Repository creation uses a short-lived administration
permission and `private: true`, `auto_init: false`, with issues, projects and wiki disabled. The
existing `InstallationMutationQueue` and `request` retry classification are reused, with a separate
queue and credentials from managed storage. A 422 already-exists response is recovered only after
reading the repository and checking its exact opaque name, private flag and default branch.

Workspace Settings restricts configuration to active organization admins. The CI App verifies
the installation ID and organization login. Dedicated organizations use the OAuth flow at `/api/github/ci/install`. GitHub charges the customer for hosted runner usage. The setup and live smoke tests
are documented in [the BYO guide](../../../docs/ci-byo-runners.md).

Provisioning creates a private repository and writes a versioned bootstrapper as the sole file.
An existing repository must have a complete tree containing just that workflow. Update its blob
by SHA only when the expected bytes differ. Retry transient dispatch indexing failures briefly.
The runner repository never receives source code.

A folder rename changes the canonical input and therefore the repository. No automatic migration
copies values from the old repository. The old repository remains subject to reconciliation and
operator retention policy, with no name or path metadata added to it.

### Secret deposit protocol

The browser and CLI ask for the deposit mode for the canonical folder. All operations require
live human `admin` rights on `main` before provider access. A hidden or missing folder, service
identity or weaker role gets an opaque refusal. The server validates the current mode, exact
request shape, name and quota on every mutation. Never include request bodies in logs or traces.

- `{mode:"sealed_box",key_id,public_key}` selects client-side NaCl `crypto_box_seal`. Forward
  `{name,key_id,encrypted_value}` only after checking the current GitHub repository key.
- `{mode:"fly_vault"}` selects `{name,value}`. Fly KMS does not support asymmetric `nacl_box`
  in flyctl. Forward through memory over TLS to `POST /v1/apps/{app}/secrets/{name}`, with
  `Cache-Control: no-store` and no database storage. `GET /v1/apps/{app}/secrets` omits
  `show_secrets` entirely. Only declared names and configured status leave GitFacet.

Commit new declarations by CAS on `main` after provider success. A lost lease leaves an orphan
for reconciliation. Explicit deletion removes the provider value and declaration. Renames and
provider changes require redeposit and leave the previous vault or repository separate.

### Revocation and reconciliation

GitHub BYO provisioning binds sorted `main` declarations individually to the claim step. Secret mutations
and reconciliation resync those bindings. The fresh claim narrows them again. Bash masks each
nonempty line, preserves multiline values with random delimiters and strips exported variable
names via `compgen -e` before executing `bash -euo pipefail`. A
name removed by a Git push is therefore blocked on the next job immediately, even when the GitHub
secret still exists.

A bounded sweep lists each app or repository's secret names, compares them with current `main`
declarations and marks absent names with an orphan timestamp. After the documented grace period,
the sweep removes the orphan by the provider delete-secret endpoint. A declaration restored
before expiry clears the orphan mark. The sweep has a bounded page size, retry budget and per-run
work limit. It does not claim a GitHub soft-delete operation.

## Dispatch and execution

### Job record and triggers

A dispatch creates an opaque ULID `job_id` and a `ci_runs` row containing `repo_id`, triggering
`ref`, exact `head_sha`, normalized `job_name`, workflow directory, `workflow_digest`,
`secrets_from`, `trigger_identity`, `branch_pushers` (snapshotted unapproved branch pushers since
`main` merge-base, empty on `push:main` or explicit `head_sha` approval), `agent_identity`,
`runner_repo`, `log_scope_folders`, status `queued`, empty conclusion, optional GitHub run id,
claim deadline, timestamps and workspace CI-minute accounting fields. It contains no secret names, ciphertext, values, dispatch
inputs or source paths that are hidden from the caller. The workflow path and source folders are
stored only where needed for authorization and are returned only after the caller passes live
rights checks.

`push:main` runs use the merged `main` head. `push:branch` and `pull_request` jobs use the exact
trigger head, but workflow commands and `as` identity always come from `main`. The BYO dispatch request uses GitHub `workflow_dispatch` and contains exactly `{job_id}`. GitHub titles, paths, branch code, tokens and secret names
are excluded from inputs.

### Trigger identity and dispatch authorization

`trigger_identity` is defined unambiguously from gateway-authenticated actions (never from
unauthenticated Git `Author:` or `Committer:` commit headers):

- **`push:main` and `push:branch`**: the authenticated gateway identity that performed the push
  advancing the ref to `head_sha`.
- **`pull_request`**: the authenticated gateway identity that pushed the current `head_sha`, or an
  authenticated reviewer who explicitly approved/re-triggered that exact `head_sha` (any later push
  produces a new `head_sha` with its own pusher identity).

To prevent shared-branch privilege escalation (where a lower-privileged collaborator pushes commit
C1 to a branch and a higher-privileged user pushes C2 without reviewing C1), the gateway durably
records the authenticated pusher in `ci_branch_pushers(repo_id, commit_sha, pusher_identity,
pushed_at)` for every commit in the pushed range on non-default branch pushes **before** confirming
the push. This recording is strictly **fail-closed**: if provenance cannot be written durably, the
gateway MUST refuse the branch push without advancing the upstream ref.

Before dispatching any job (`push:main`, `push:branch` or `pull_request`), compute **every** folder
readable by `as` from the current `main` ACL — **including** the job's declared `secrets_from`
folder (if any). Use `readers` and `readers_subset` with the same identity universe as push
validation:

1. `trigger_identity` MUST hold effective `read+` on every resulting folder on current `main`.
2. For automatic `push:branch` or `pull_request` dispatch (i.e. without an explicit approval bound
   to exact `head_sha`), **every** unmerged commit in `merge_base..head_sha` MUST have a durable
   provenance row in `ci_branch_pushers` (if any commit lacks provenance, dispatch fails closed and
   skips safely until an authorized reviewer explicitly approves exact `head_sha` or merges it to
   `main`), and **every** recorded pusher MUST hold effective `read+` on every resulting folder.

Explicit trust boundary:
- Because CI executes commands from `main` inside the trigger head checkout (e.g. `./scripts/deploy.sh`
  or test suites), any user who holds **both** `write` on executed source code **and** `read+` on
  `secrets_from` is explicitly inside the CI execution trust boundary of `secrets_from`: they
  cannot read those values via GitFacet API/CLI (write-only), but code they run in that CI job
  receives those secrets at runtime.
- A writer who lacks `read+` on a secret folder (such as `app/prod/`) cannot trigger a job with
  `secrets_from: app/prod` on any branch, pull request, or direct push, and cannot piggyback on a
  collaborator's shared branch push.
- Secrets that must never execute against unmerged branch code (such as production deployment keys)
  MUST be placed in a closed folder whose workflows declare only `on: push:main` and whose `grants`
  include only release administrators and the deploy service identity.

If any rights check fails, mark the run skipped or refused with a fixed safe reason and omit the
folder name.

A job with `secrets_from` dispatches to that folder's derived app or repository. A job without it uses the
repository-level no-secret runner. No runner receives a GitFacet upstream GitHub token. The
bootstrapper's GitHub token has only `id-token: write`.

### Mutual OIDC claim

Fly returns a machine ID synchronously. Store it on the queued run before accepting the claim.
The runner posts `{aud}` to `http://localhost/v1/tokens/oidc` on `/.fly/api` and sends the JWT
and opaque job ID to `/api/internal/ci/claim`. Validate the org slug before fetching
`https://oidc.fly.io/{org}/.well-known/jwks.json` with a five-second timeout, five-minute
issuer-specific cache and refresh on unknown key ID. Require RS256 or ES256, issuer
`https://oidc.fly.io/{org}`, exact audience, valid time window and exact `app_name` and
`machine_id`. Reject unbound runs. Both providers recheck the active target, workflow digest,
identity and ACL on fresh `main`. Consume the queued run atomically. Fly matches the recorded
machine and keeps `github_run_id` null. For Fly secret jobs `workflow_digest` also binds
the sorted declaration set. If a declaration changes between injection and claim, the VM
receives no Git token or commands.

For BYO, GitHub's `POST /repos/{owner}/{repo}/actions/workflows/{workflow_id}/dispatches` endpoint returns
HTTP 204 No Content and does not return a `run_id`. Accordingly, `ci_runs.github_run_id` is `NULL`
at dispatch time, and the row carries a bounded claim expiration (default 10 minutes) while in
`queued` state.

The bootstrapper requests a native GitHub Actions OIDC JWT with the fixed audience configured for
GitFacet. It calls `POST /api/internal/ci/claim` with only `job_id` and the JWT. The claim verifier
fetches and caches GitHub JWKS under the same bounded network policy as other external calls. It
requires:

- `iss` exactly `https://token.actions.githubusercontent.com`
- the configured exact audience
- the exact derived runner repository (`repository` claim matches `ci_runs.runner_repo`)
- a `workflow_ref` that points to the pinned bootstrapper on the default branch
- a valid, non-empty numeric `run_id` claim not already recorded for another run on the same runner repository
- a job row in `queued` state with `github_run_id IS NULL` and an unexpired claim deadline
- a fresh `main` policy re-check that recomputes the job from current `main` and confirms:
  1. the workflow job still exists with the exact same `as`, `secrets_from` (hence exact same
     derived `runner_repo`), and normalized `workflow_digest` stored on `ci_runs` (preventing a
     post-dispatch switch of `secrets_from` from pairing an old runner repository with a different
     folder's `secrets.ci` allowlist),
  2. `as` still holds `read+` on `secrets_from` (when set), and
  3. `trigger_identity` (plus all snapshotted `branch_pushers` on automatic branch/PR runs) still
     holds `read+` on every folder readable by `as`

For GitHub the state transition `queued -> running` is atomic and single-use, and records
`ci_runs.github_run_id = jwt.run_id` in the same database statement (enforced by a unique index on
`(runner_repo, github_run_id)` where `github_run_id IS NOT NULL`). Subsequent callback verification
and on-demand log fetches bind strictly to this recorded `github_run_id`. If the fresh `main`
rights re-check fails (for example due to a revocation between dispatch and claim), GitFacet marks
the run closed (`refused` / `cancelled`) and refuses the claim. A second claim, an expired job, a
reused `run_id`, a different repository, wrong workflow reference, wrong audience, non-GitHub
issuer, or failed rights re-check returns the same closed refusal class without a token, command
data, or secret allowlist.

On success, the claim returns a single-use token valid for 15 minutes. The token acts as the
`as` service identity, is limited to the exact `head_sha`, and projects the facet `as` can read.
The bootstrapper clones through the GitFacet gateway, never directly from upstream GitHub. It
receives normalized command bytes from the verified `main` workflow and the exact `secrets.ci` name
allowlist from the same snapshot. The bootstrapper unsets non-allowlisted variables, runs within
the bounded timeout and reports status and conclusion with a job-scoped callback token. The
callback cannot claim another job or read logs.

### Cross-folder and secret anti-exfiltration

The check is deliberately based on **every** folder readable by the service identity (including
`secrets_from`), not only on folders named in `paths`, and covers every unapproved pusher on a
shared branch. Requiring `read+` on every folder readable by `as` guarantees that a user cannot
exfiltrate hidden source folders or secrets from any folder outside their granted `read+` boundary.
If the service can read any folder hidden from the trigger or an unapproved branch pusher, dispatch
is skipped before the runner receives any code or secrets. The record contains only a fixed
redacted reason.

## Storage, logs and quotas

Postgres stores non-secret CI execution metadata in `ci_runs` and
`ci_branch_pushers` (durably recording authenticated gateway pushers per `(repo_id, commit_sha)`
for every commit pushed to non-default branches, enforced fail-closed). `ci_runs` columns are the
opaque job id, repository and ref identifiers, exact head SHA, normalized job name, workflow
directory, `workflow_digest`, `secrets_from`, `trigger_identity`, `branch_pushers`, service
identity, `runner_repo`, `runner_provider`, `runner_machine_id`, log-scope folder identifiers, lifecycle status, conclusion, recorded GitHub
run id (nullable until claimed, unique per `runner_repo`), claim deadline, created, started and
finished timestamps, and workspace CI-minute usage. Secret names and values are structurally absent. A migration must reject
accidental secret columns in review and tests must inspect serialized rows.

`GET /api/.../ci/runs?sha=...` enforces live per-caller authorization against the fresh `main` ACL
(SEC-29 / P-14) before serializing any row. A run is included in the response only when the caller
holds effective `read+` on every folder in `log_scope_folders` and on the workflow's containing
folder at current `main`. Runs failing that check are omitted from the list (returning `[]` when no
runs are visible for the SHA). Single-run lookup (`GET /api/.../ci/runs/<job_id>`) and log lookup
return an opaque 404 when the run is missing or unauthorized. Responses never expose dispatch
inputs, callback tokens, GitHub repository names, secret names or hidden source folders.

The trusted Fly image runs strict Bash with a timeout, masks each nonempty secret line and
credentials, and calls back on success, failure and timeout. Masking covers literal strings,
not deliberate transformations by trusted job code. The callback transaction completes the run,
updates the matching PR revision and writes at most 1 MiB of scrubbed bytes to `ci_run_logs`.
Expired rows are invisible after seven days and removed in bounded sweeps. `ci_runs` stays log-free.

Before reading log bytes from Postgres or calling the GitHub Actions API, resolve the
caller against the fresh `main` ACL and require effective `read+` on every folder in
`log_scope_folders` **and on the workflow's containing folder** (identical to run listing and
single-run lookup). A missing run, hidden run and failed scope check share an opaque 404 and the
same bounded timing class. A caller who loses access after execution therefore cannot retain log
access. GitHub log bytes are streamed or bounded in memory and are not written to Postgres.

CI-minute usage is charged when a run reaches a terminal state, with an in-flight reservation to
prevent concurrent bypass. The workspace quota response is generic and contains no secret or hidden
folder information. Timeout and callback failures close the run with a safe conclusion and trigger
reconciliation of any declaration changes.

## Security and failure behavior

- Provider OIDC keys, audience and execution identity are checked on every claim. JWKS
  rotation is handled by bounded refresh after a signature-key miss.
- Runner provisioning fails closed. A name collision that does not match the exact expected opaque
  repository is treated as a provisioning error and never reused.
- A stale `main` snapshot, invalid `.permissions`, invalid identity directory or invalid workflow
  prevents dispatch and secret deposit. The service never falls back to a previous policy.
- A hidden folder is represented by the same generic refusal as a missing folder in push control,
  workflow ownership and log authorization.
- GitHub API errors are classified with the existing bounded retry behavior. A retry never repeats
  a sealed-box deposit under a different key id or silently claims a second job.
- BYO cache state is isolated by GitHub repository because each folder has a different repository. The
  no-secret runner disables `actions/cache` in its bootstrapper.

## Verification plan

The change is complete only when tests cover:

- v2 compatibility, strict names, quota, prefixes, `secrets.local`, root and inherited guardrails,
  human-admin closure and declaration-only facet stability
- workflow path, YAML, size, symlink, service identity, trigger, glob, timeout and ownership rules
- deterministic derivation, opaque repository contents, idempotent provisioning, BYO organization,
  folder copy and rename behavior
- sealed-box deposit with no plaintext in requests, logs or database rows, stale key rejection,
  explicit removal and grace-period reconciliation
- no-secret and secret dispatch, opaque inputs, OIDC claim replay, repository and workflow binding,
  exact head and service facet token scope, callback isolation and quotas
- branch and pull-request cross-folder checks, hidden-folder redaction, live log authorization and
  Foundation 3 run listing compatibility

Run `npx -y @fission-ai/openspec validate add-ci-secrets-and-isolated-runners --strict` from the
repository root before committing.
