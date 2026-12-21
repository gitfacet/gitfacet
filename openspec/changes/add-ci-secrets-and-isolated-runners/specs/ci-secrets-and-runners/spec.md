# ci-secrets-and-runners — specification delta

## Purpose

Define write-only CI secret custody, deterministic empty runner repositories, main-governed
workflow configuration, isolated execution and caller-scoped CI run records for Foundation 4.

## ADDED Requirements

### Requirement: Opaque per-folder runner repositories

Each secret folder SHALL get an empty private repository in `gitfacet-runners` through `gitfacet-ci`. Its name is derived from workspace, repository and canonical folder with the specified SHA-256 formula and matches `^ci-[0-9a-f]{24}$`. A no-secret job uses `__nosecrets__`. Only the pinned bootstrapper is committed. Names, source code and cache state are isolated, and GitHub Free is sufficient.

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

#### Scenario: no-secret job

- **WHEN** a job has no `secrets_from`
- **THEN** it dispatches to the repository derived from `__nosecrets__`, whose bootstrapper has
  `actions/cache` disabled

### Requirement: Sealed-box secret deposits

Clients SHALL fetch a repository public key only after a human folder-admin check, seal values locally with `crypto_box_seal`, and send `{name, key_id, encrypted_value}`. GitFacet rechecks the human admin, validates the declaration and quota, forwards ciphertext to GitHub and commits the name on `main` when absent. Plaintext never enters GitFacet or Postgres. Listing returns names only.

#### Scenario: administrator deposits without plaintext custody

- **GIVEN** Alice is a human `admin` on `app/prod` and `STRIPE_LIVE_KEY` is valid
- **WHEN** her browser seals the value and submits the ciphertext
- **THEN** GitFacet forwards ciphertext to the derived GitHub repository and records the name on
  `main`, while no GitFacet request, log or database value contains plaintext

#### Scenario: write-only user is refused

- **GIVEN** Bob has `write` on `app/prod` but not human `admin`
- **WHEN** he calls `gfct secret set`
- **THEN** GitFacet returns generic unauthorized and does not request, decrypt or forward a value

#### Scenario: stale key cannot be replayed

- **WHEN** a deposit uses a key id that is no longer current for the derived repository
- **THEN** GitFacet refuses it before forwarding ciphertext

### Requirement: Declaration-first revocation and reconciliation

The bootstrapper SHALL export only names declared on current `main`. Removing a name therefore blocks exposure immediately. Explicit removal deletes the GitHub secret and declaration. A bounded grace-period sweep removes orphaned GitHub secrets. The protocol does not assume a soft-delete API.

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

Before a branch or pull-request job runs, GitFacet SHALL compute every non-secret source folder readable by `as` on `main`. The trigger must read all of them. Otherwise the job is skipped or refused with a safe record that omits hidden names. Secret jobs use the folder runner. Other jobs use the `__nosecrets__` runner.

#### Scenario: branch job cannot exfiltrate a hidden source

- **GIVEN** `agent-deploy` can read `app/` and hidden `finance/` on `main`, while the branch pusher
  can read only `app/`
- **WHEN** a `push:branch` job is considered
- **THEN** dispatch is skipped with an opaque safe record and no hidden folder name is returned

#### Scenario: fully covered branch job dispatches

- **GIVEN** the trigger can read every non-secret source folder readable by `agent-deploy`
- **WHEN** a `pull_request` job is considered
- **THEN** it may dispatch with exactly one opaque job id

### Requirement: Mutual OIDC job claim

Dispatch SHALL use GitHub `workflow_dispatch` and send only an opaque ULID `job_id`. The bootstrapper has only `id-token: write`, obtains a GitHub OIDC JWT and calls `/api/internal/ci/claim`. GitFacet validates issuer, audience, repository, default-branch workflow reference, run id and a single-use queued state. It returns a 15-minute scoped token, exact SHA, main-pinned commands and the secret-name allowlist.

#### Scenario: valid claim is single-use

- **GIVEN** a queued job in its expected runner repository and a matching native OIDC JWT
- **WHEN** the bootstrapper claims it
- **THEN** GitFacet atomically marks it running and returns the scoped token, exact SHA, commands
  and allowlist

#### Scenario: replayed or mismatched claim refused

- **WHEN** a second request reuses the job id, changes repository or workflow reference, uses the
  wrong audience, or presents a non-GitHub issuer
- **THEN** the claim is refused without returning a token, command or secret name

#### Scenario: bootstrapper cannot use a general token

- **WHEN** the bootstrapper inspects its `GITHUB_TOKEN` permissions
- **THEN** it has no `contents` or `actions` scope and can obtain only the scoped claim response

### Requirement: Opaque CI execution records and scoped logs

Postgres SHALL store only opaque `ci_runs` execution metadata and CI-minute usage. It stores no secret names or values. Run status is available through `GET /api/.../ci/runs?sha=...`. Logs are fetched from GitHub only after a live `main` check grants `read+` on every recorded source folder. Failure returns opaque 404.

#### Scenario: authorized log reader

- **GIVEN** Carole has `read+` on every recorded source folder at current `main`
- **WHEN** she requests a run's logs
- **THEN** GitFacet fetches them on demand from GitHub and returns no hidden metadata

#### Scenario: scope revoked after execution

- **GIVEN** Bob could read a source folder when a run completed but no longer can at `main`
- **WHEN** he requests that run's logs
- **THEN** GitFacet returns opaque 404 and does not call GitHub for the log

#### Scenario: run listing contains no secret material

- **WHEN** a caller queries runs by SHA
- **THEN** the response contains execution metadata only and no secret names, values, dispatch tokens
  or hidden source paths
