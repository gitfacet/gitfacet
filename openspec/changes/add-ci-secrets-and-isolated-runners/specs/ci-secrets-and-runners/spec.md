# ci-secrets-and-runners — specification delta

## Purpose

Define write-only CI secret custody, deterministic Fly Apps and optional BYO repositories, main-governed
workflow configuration, isolated execution and caller-scoped CI run records for Foundation 4.

## ADDED Requirements

### Requirement: Managed Fly Machines by default

GitFacet SHALL use a verified GitHub BYO workspace binding when present and otherwise use
managed Fly Machines. It MUST NOT pool GitHub-hosted Actions in shared `gitfacet-runners`
repositories or accept a server-wide fallback. Invalid bindings and absent providers fail closed.

#### Scenario: managed execution

- **WHEN** an unbound workspace dispatches with Fly enabled
- **THEN** a fresh Firecracker machine uses the configured OCI image, auto-destruction and no restart
- **AND** a later image upgrade on that app requires no YAML or frozen-hash validation

#### Scenario: per-job platform injection

- **WHEN** a secret job starts with declared and orphaned values in its Fly App
- **THEN** `ignore_app_secrets: true` and explicit `processes[0].secrets` bind only declared names
- **AND** a no-secret job uses a separate app, `skip_secrets: true` and an empty binding list

#### Scenario: Fly app identity and recovery

- **WHEN** provisioning a folder or no-secret app returns 409 or 422
- **THEN** verify the existing app's exact organization slug before proceeding
- **AND** the app name uses `gfct-ci-` with the same domain-separated digest as BYO

### Requirement: Opaque per-folder BYO runner repositories

For GitHub BYO each secret folder SHALL get an empty private repository in the customer-owned organization through `gitfacet-ci`. Runner names MUST domain-separate SHA-256 inputs (`"secret\0" + ws + "\0" + repo + "\0" + folder` vs `"nosecret\0" + ws + "\0" + repo`) so no folder path collides with the no-secret runner, matching `^ci-[0-9a-f]{24}$`. Only the pinned bootstrapper is committed; names, source code and caches stay isolated on GitHub Free.

#### Scenario: deterministic folder isolation

- **GIVEN** workspace `w`, repository `r`, and canonical folder `app/prod`
- **WHEN** GitFacet derives the runner repository twice
- **THEN** both results are the same opaque `ci-` name matching `^ci-[0-9a-f]{24}$`

#### Scenario: copied declaration cannot reuse a secret repository

- **GIVEN** `app/prod` and `app/staging` declare the same secret name
- **WHEN** GitFacet derives their repositories
- **THEN** the names differ and the staging repository does not hold the production secret

#### Scenario: folder rename disconnects old custody

- **WHEN** an administrator renames `app/prod` with `git mv`
- **THEN** the new canonical path derives a different repository and requires explicit redeposit or
  migration by an administrator; the old repository is not silently adopted

#### Scenario: no-secret job and domain separation

- **WHEN** a job has no `secrets_from`, and a real closed folder is named `__nosecrets__`
- **THEN** the no-secret job dispatches to the `"nosecret"`-prefixed repository (whose bootstrapper
  has `actions/cache` disabled), and its derived name differs from the `"secret"`-prefixed
  repository derived for folder `__nosecrets__`

### Requirement: Provider-specific write-only secret deposits

Only a live human `admin` on the closed folder at `main` SHALL be able to manage secrets.
Return an opaque refusal before any provider call for missing or unauthorized folders.
Validate quota, commit only names and list only declared names and status. BYO clients MUST
use local `crypto_box_seal`. Fly Vault deposits MUST transit memory over TLS only. Disable
caching and body logging. Never persist values or request `show_secrets=true`.

#### Scenario: strict deposit modes

- **WHEN** the server returns `{mode:"fly_vault"}` for a folder
- **THEN** accept only `{name,value}` for that folder and forward to `POST /v1/apps/{app}/secrets/{name}`
- **AND** BYO returns `{mode:"sealed_box",key_id,public_key}` and rejects the Fly shape

#### Scenario: administrator deposits without plaintext custody

- **GIVEN** Alice is a human `admin` on `app/prod` and `STRIPE_LIVE_KEY` is valid
- **WHEN** her browser seals the value and submits the ciphertext
- **THEN** GitFacet forwards ciphertext to the derived GitHub repository and records the name on
  `main`, while no GitFacet request, log or database value contains plaintext

#### Scenario: write-only user is refused

- **GIVEN** Bob has `write` on `app/prod` but not human `admin`
- **WHEN** he calls `gfct secret set`
- **THEN** GitFacet returns generic unauthorized and does not request, decrypt or forward a value

#### Scenario: unauthorized or hidden secret listing is opaque

- **GIVEN** Bob lacks human `admin` on hidden folder `app/prod` (or queries a nonexistent folder)
- **WHEN** he calls `gfct secret list` or the web secrets listing endpoint
- **THEN** GitFacet returns the same opaque refusal without calling GitHub or disclosing whether the
  folder or any secret exists

#### Scenario: stale key cannot be replayed

- **WHEN** a deposit uses a key id that is no longer current for the derived repository
- **THEN** GitFacet refuses it before forwarding ciphertext

### Requirement: Declaration-first revocation and reconciliation

The bootstrapper SHALL export only names declared on current `main`. Removing a name therefore blocks exposure immediately. Explicit removal deletes the provider secret and declaration. A bounded grace-period sweep removes orphaned provider secrets. The protocol does not assume a soft-delete API.

The production web service SHALL run this cleanup itself, about every hour and without an external scheduler: it deletes expired CI log rows in bounded batches, closes overdue runs, which revokes the ephemeral runners that never reported, then sweeps every enabled repository with a provisioned runner or secrets in an external pool at most once per 24 hours across replicas and restarts. A repository that fails MUST NOT stop the others. A sweep MUST NOT list or delete a secret when the permissions of `main` cannot be loaded or when a `.permissions` file is malformed. Its log lines MUST hold counts only.

Ciphertext held for an external pool has no grace period: a sweep deletes it once `main` no longer declares it. It MUST keep a ciphertext stored within the last hour, because a deposit stores it before `main` declares it.

#### Scenario: push removal blocks immediately

- **GIVEN** `RAILWAY_DEPLOY_TOKEN` is present in GitHub but absent from `main`'s declaration
- **WHEN** a queued job starts before reconciliation
- **THEN** the bootstrapper unsets the token and the command cannot receive it

#### Scenario: explicit removal cleans both stores

- **WHEN** an administrator runs `gfct secret rm RAILWAY_DEPLOY_TOKEN`
- **THEN** the GitHub repository secret and the `.permissions` name are both removed

#### Scenario: revert inside grace period

- **GIVEN** a name was removed by Git and the orphan sweep grace period has not elapsed
- **WHEN** an administrator reverts the declaration removal
- **THEN** access is restored without losing the still-retained GitHub value

#### Scenario: expired orphan is removed

- **WHEN** a name remains absent after the grace period
- **THEN** the reconciliation sweep removes the orphaned GitHub repository secret

#### Scenario: idle repository is cleaned

- **GIVEN** a repository with a provisioned runner and no activity
- **WHEN** the web service has been running for a day
- **THEN** its expired CI logs are deleted and its orphaned secrets are swept once, whatever the number of replicas

#### Scenario: ephemeral runner of an idle repository

- **GIVEN** an ephemeral runner that died during a job and a repository that receives no push
- **WHEN** the job is past its timeout and the hourly cleanup runs
- **THEN** the run is closed as `timed_out` and the runner is revoked

#### Scenario: workspace with external pools only

- **GIVEN** a workspace without managed runners or a connected organization, and a secret of its pool that `main` stopped declaring
- **WHEN** the sweep reaches the repository
- **THEN** the ciphertext is deleted and the sweep succeeds

#### Scenario: malformed permissions keep the secrets

- **GIVEN** a `.permissions` file on `main` that is not valid
- **WHEN** the sweep reaches this repository
- **THEN** it is skipped and no secret, including those of an external pool, is recorded as orphaned or deleted

### Requirement: Strict main-governed CI workflow schema

A recognized workflow SHALL be strict YAML 1.2 with `version: 1`, a `jobs` map and no unknown fields. Jobs declare allowed triggers, confined optional globs, a declared `agent-*` service identity, at most one valid `secrets_from`, non-empty commands and a timeout from 1 through 60 minutes with default 15. All workflow policy is read from `main`.

#### Scenario: strict workflow accepted

- **GIVEN** `app/.gitfacet/ci.yaml` declares version 1, an `agent-deploy` identity, `push:main`, a
  confined path, a command and `timeout_minutes: 20`
- **WHEN** the file is loaded from `main`
- **THEN** it is accepted and commands are pinned to that main snapshot

#### Scenario: unknown field or unsafe path refused

- **WHEN** the file contains an unknown key, exceeds 64 KiB, uses a symlink, or has a `paths` glob
  outside its containing folder
- **THEN** it is refused with code `format`

#### Scenario: invalid service source refused

- **WHEN** `as` names a person, an undeclared identity, or a service identity without required
  `read+` on `secrets_from`
- **THEN** the workflow is refused with code `format` or generic unauthorized as appropriate

### Requirement: Cross-folder dispatch authorization

`trigger_identity` SHALL be the gateway-authenticated pusher (or explicit approver) of `head_sha`. Non-default branch pushes MUST fail closed if durable commit provenance (`ci_branch_pushers`) cannot be written. Before dispatch, `trigger_identity` — plus every unmerged branch commit's recorded pusher (failing closed if any commit lacks provenance) — MUST hold `read+` on every folder readable by `as` on `main`, including `secrets_from`. Unauthorized triggers skip safely.

#### Scenario: branch job cannot exfiltrate a hidden source

- **GIVEN** `agent-deploy` can read `app/` and hidden `finance/` on `main`, while the branch pusher
  can read only `app/`
- **WHEN** a `push:branch` job is considered
- **THEN** dispatch is skipped with an opaque safe record and no hidden folder name is returned

#### Scenario: writer without secret-folder rights cannot trigger secret job

- **GIVEN** `agent-deploy-prod` has `read+` on `app/` and closed secret folder `app/prod/` (holding
  `STRIPE_LIVE_KEY`), while Bob holds `write` on `app/` and no rights on `app/prod/`
- **WHEN** Bob pushes a script change in `app/` on a branch, pull request, or `main`
- **THEN** dispatch of the job with `secrets_from: app/prod` is skipped with an opaque safe record
  and no runner receives `STRIPE_LIVE_KEY`

#### Scenario: branch push fails closed when provenance cannot be recorded

- **GIVEN** the provenance store (`ci_branch_pushers`) is unavailable during a non-default branch push
- **WHEN** Bob pushes commits to `feat/shared`
- **THEN** the gateway refuses the push without advancing the upstream ref

#### Scenario: missing commit provenance or lower-privileged pusher blocks automatic dispatch

- **GIVEN** an unmerged commit in `merge_base..head_sha` on `feat/shared` either lacks a
  `ci_branch_pushers` record or was pushed by Bob (lacking `read+` on `app/envs/ci/`), and Alice
  (holding `read+` on `app/` and `app/envs/ci/`) later pushes another commit
- **WHEN** automatic `push:branch` or `pull_request` dispatch is evaluated without explicit approval
  of exact `head_sha`
- **THEN** dispatch is skipped until an authorized reviewer explicitly approves that exact
  `head_sha` or merges it to `main`

#### Scenario: authorized trigger dispatches write-only secret job

- **GIVEN** Alice holds `read+` on `app/` and on `app/envs/ci/` (placing her inside `app/envs/ci/`'s
  CI trust boundary for `STAGING_TOKEN`), and every unmerged commit on the branch has durable
  provenance for Alice
- **WHEN** Alice triggers a `pull_request` job with `secrets_from: app/envs/ci`
- **THEN** the job dispatches with one opaque `job_id` while `STAGING_TOKEN` remains write-only via
  API and CLI

### Requirement: Mutual OIDC job claim

Both providers MUST verify issuer, signature, audience, validity, claim deadline, fresh `main`
workflow digest, job identity and trigger, pusher and service rights before atomically consuming
a queued job. Fly MUST match the recorded app and machine ID. BYO SHALL dispatch only `job_id`,
verify the repository and workflow ref, and bind an unused numeric `run_id` at claim.

#### Scenario: wrong machine in the correct Fly App

- **WHEN** an otherwise valid Fly JWT has a different machine ID or the run has no machine ID yet
- **THEN** refuse the claim without credentials, commands or allowlist

#### Scenario: valid claim is single-use and binds run id

- **GIVEN** an unexpired queued job with unset `github_run_id` in its expected runner repository,
  matching native OIDC JWT with numeric `run_id`, matching fresh `main` job digest and `secrets_from`,
  and valid fresh `main` rights
- **WHEN** the bootstrapper claims it
- **THEN** GitFacet atomically marks it running, records `github_run_id` on `ci_runs`, and returns
  the scoped token, exact SHA, commands and allowlist

#### Scenario: changed secrets_from or workflow digest aborts claim

- **GIVEN** a queued job dispatched for `secrets_from: app/prod`, and `main` changes the job's
  `secrets_from` to `app/staging` (or modifies `as` or `run`) before claim
- **WHEN** the bootstrapper calls `/api/internal/ci/claim`
- **THEN** GitFacet refuses the claim with the closed refusal class and closes the run without
  returning a token, commands or allowlist

#### Scenario: revoked trigger or service rights abort claim

- **GIVEN** a queued job whose `trigger_identity`, snapshotted `branch_pushers` or `as` service
  identity lost `read+` on a required folder on `main` after dispatch
- **WHEN** the bootstrapper calls `/api/internal/ci/claim`
- **THEN** GitFacet refuses the claim with the closed refusal class and closes the run without
  issuing a token, commands or secret allowlist

#### Scenario: replayed, expired, or mismatched claim refused

- **WHEN** a second request reuses the job id or `run_id`, arrives after the claim deadline, changes
  repository or workflow reference, uses the wrong audience, or presents a non-GitHub issuer
- **THEN** the claim is refused without returning a token, command or secret name

#### Scenario: bootstrapper cannot use a general token

- **WHEN** the bootstrapper inspects its `GITHUB_TOKEN` permissions
- **THEN** it has no `contents` or `actions` scope and can obtain only the scoped claim response

### Requirement: Opaque CI execution records and scoped logs

`ci_runs` and `ci_branch_pushers` MUST contain no secret names, values or logs. Fly callbacks
MAY store scrubbed logs separately in `ci_run_logs`, bounded to 1 MiB and seven days. The
service SHALL require live `main` `read+` on every recorded source and workflow folder before
returning runs or reading logs. Omit hidden runs from listings and return opaque 404 for
inaccessible individual runs or logs.

#### Scenario: expired or unauthorized Fly logs

- **WHEN** a caller lacks any recorded scope or the seven-day lifetime has elapsed
- **THEN** return opaque 404 without returning bytes or consulting GitHub
- **AND** unauthorized requests issue no log-body query

#### Scenario: authorized log reader

- **GIVEN** Carole has `read+` on every recorded source folder and the workflow folder at current `main`
- **WHEN** she requests a run's logs
- **THEN** GitFacet fetches them on demand from GitHub using the recorded `github_run_id` and
  returns no hidden metadata

#### Scenario: scope revoked after execution

- **GIVEN** Bob could read a source folder when a run completed but no longer can at `main`
- **WHEN** he requests that run's logs or queries `GET /api/.../ci/runs/<job_id>`
- **THEN** GitFacet returns opaque 404 and does not call GitHub for the log

#### Scenario: hidden run omitted from listing

- **GIVEN** a commit SHA has a CI run in hidden folder `rh/` and another in visible folder `app/`
- **WHEN** Bob (who can read only `app/` at current `main`) calls `GET /api/.../ci/runs?sha=...`
- **THEN** only the `app/` run is returned, and querying a SHA that has only `rh/` runs returns an
  empty list with no job name, service identity or workflow directory leaked

#### Scenario: run listing contains no secret material

- **WHEN** an authorized caller queries visible runs by SHA
- **THEN** the response contains execution metadata only and no secret names, values, dispatch tokens
  or hidden source paths

### Requirement: Customer-owned Actions installation

Workspace Settings SHALL restrict runner access to organization admins, enforce same-origin
writes and verify the active CI App installation ID and organization login on GitHub.
The workspace pair MUST take precedence over managed Fly Machines.

#### Scenario: manual connection requires prior ownership

- **WHEN** a workspace admin enters an organization without an active GitHub organization installation in that workspace
- **THEN** the request is refused before querying GitHub for the installation ID

#### Scenario: dedicated runner organization

- **WHEN** an admin connects a dedicated organization through the CI App
- **THEN** GitFacet verifies signed state, session and cookie, user access to the exact installation,
  active GitHub organization administration and the live CI App account before saving

#### Scenario: installation already in use

- **WHEN** another workspace already owns that installation
- **THEN** both connection paths refuse the assignment and preserve the original owner

#### Scenario: unconfigured workspace

- **WHEN** neither a workspace pair nor configured Fly Machines exists
- **THEN** provisioning fails with instructions to configure Workspace Settings

### Requirement: Versioned runner execution and scoped PR checks

BYO provisioning SHALL bind only sorted declared names to the trusted claim step and MUST verify
the sole workflow blob before updating by SHA. The fresh allowlist MUST narrow these bindings.

#### Scenario: bootstrapper upgrade

- **WHEN** the version or declarations change
- **THEN** the workflow updates once, repeated provisioning is idempotent and foreign files block dispatch

#### Scenario: multiline secret and failing job

- **WHEN** the job receives a multiline secret and an early command fails
- **THEN** each nonempty line is masked, bytes are preserved and later commands do not execute

#### Scenario: shallow checkout

- **WHEN** Git requests a shallow boundary before the pack
- **THEN** the gateway serves the pinned service facet and rejects a second checkout or write

#### Scenario: late PR completion

- **WHEN** a result arrives after the PR head changed
- **THEN** only the matching revision receives the check and viewers must authorize all original,
  workflow and service scope images within the manifest limits
