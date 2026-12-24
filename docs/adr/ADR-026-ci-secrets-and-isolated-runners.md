# ADR-026 — Write-only CI secrets in `.permissions` and isolated Fly Machines with optional GitHub BYO

## Status

**Accepted, December 22, 2026 (A2).** This decision defines GitFacet Foundation 4. It follows
[ADR-024](ADR-024-main-governed-branches.md), uses service identities from
[ADR-015](ADR-015-identities-and-service-accounts.md), and keeps managed storage separated by
[ADR-020](ADR-020-managed-github-storage.md). ADR-025 remains reserved for Foundation 3 Filtered
Pull Requests.

## Context

GitFacet needs a CI path that can deploy from a folder without turning the repository gateway into
a secret store. A secret must remain write-only to GitFacet, be scoped to the folder that declares
it, and be unavailable to a local clone. A workflow must also be unable to use a branch or pull
request as a policy injection point, to read a folder hidden from the person who triggered it, or
to obtain a general-purpose GitHub token.

GitHub repository environments are unsuitable as the primitive. Their private-repository paywall
and shared cache scope make a per-folder boundary expensive and easy to misconfigure. A single
runner repository would also make a copied secret name or a workflow path an escalation vector.
The existing `.permissions` format, `controle-push`, materialized facets and managed GitHub storage
provide the policy, write boundary and GitHub API integration on which a narrower design can rest.

## Decision

1. **Secrets are declarations, not values.** Version 2 `.permissions` gains an optional
   `secrets` mapping. `secrets.ci` is a list of unique names matching
   `^[A-Z][A-Z0-9_]{0,63}$`, with at most 100 entries. `GITHUB_` and `GITFACET_` prefixes are
   reserved. V1 refuses `secrets.local` with a `format` refusal and explicitly reserves that
   physically separate slot for a future OIDC-vault-backed `gfct env run` feature. No value or
   secret table is stored in Postgres.

2. **Secret declarations require a closed, named folder.** A non-empty `secrets.ci` list requires
   `inherit: false`, is forbidden on the root folder, and is forbidden when `grants` contains
   `@all`. The normal closed-folder invariant still requires an effective declared human
   administrator. Changing only `secrets.ci` does not open or close a folder, create a visibility
   period, or rewrite facet history. On a non-default branch, the declaration and
   `.gitfacet/ci.yaml` are ordinary content until merged to `main` under ADR-024.

3. **Managed Fly Machines is the SaaS default.** Each closed secret folder gets a separate
   Fly App. Jobs without secrets use a separate app per repository. Use UTF-8 bytes, NUL
   delimiters and the first 24 lowercase hexadecimal digits of SHA-256.

   - `gfct-ci-<sha256("secret\0" + workspace_id + "\0" + repo_id + "\0" + canonical_folder)[0..24]>`
   - `gfct-ci-<sha256("nosecret\0" + workspace_id + "\0" + repo_id)[0..24]>`

   Recover a provisioning conflict only after verifying the existing app's organization slug.
   Each `POST /v1/apps/{app}/machines` starts a fresh Firecracker microVM with `auto_destroy: true`,
   `restart: { policy: "no" }` and the versioned OCI image `FLY_CI_RUNNER_IMAGE`. Pin by digest for
   immutability or enforce immutable tags in the registry. Upgrades change the image reference,
   with no frozen YAML hash. For no-secret jobs set `skip_secrets: true` and an empty binding list.
   For secret jobs the platform injects only the declarations on the dispatch snapshot via
   `config.processes: [{ name: "ci", ignore_app_secrets: true, secrets: allowlist.map(name => ({ env_var: name, name })) }]`.
   Orphans and names already revoked at dispatch never enter the VM. A later policy change
   cannot retract bytes already injected into a running machine. The Fly workflow digest binds the
   sorted declarations too, so any change before claim refuses execution on that machine.

   The image is Ubuntu 24.04 with Node.js 24, Python 3, a C toolchain and passwordless `sudo` for the
   non-root job user. As with GitHub's `ubuntu-latest`, isolation comes from the ephemeral Firecracker
   microVM and the per-folder Fly App, never from the user inside it. Root in the machine gives a job
   nothing beyond that machine: its own secrets, claim and callback token. Custom `image:` and
   Docker-in-Docker belong to external `gfct-runner` pools (ADR-030).

   An active workspace binding (`ci_runner_org` and `ci_runner_installation_id`) takes precedence.
   A customer can connect a dedicated GitHub organization via OAuth at `/api/github/ci/install`.
   Manual binding requires prior verified ownership in that workspace. Both paths verify the
   active CI App and stable account ID, with one workspace per installation. BYO uses the same
   hash inputs prefixed `ci-` in customer-owned private repositories, a versioned bootstrapper,
   explicit `GFCT_SECRET_*` bindings and customer Actions billing. No server-wide GitHub fallback
   exists. Fail closed without a usable provider. See the [operator guide](../ci-byo-runners.md).

4. **The deposit protocol follows the provider.** A live human `admin` on the closed folder at
   `main` is required to fetch the mode, list, set or remove. Hidden and missing folders receive
   the same opaque refusal before any provider call. Recheck the mode and quota on each write.
   Commit only the declaration to `.permissions`. Return only declared names and configured status.

   - BYO returns `{mode:"sealed_box", key_id, public_key}`. Web and CLI encrypt locally with
     NaCl `crypto_box_seal`. GitFacet forwards only `{name,key_id,encrypted_value}`.
   - Fly returns `{mode:"fly_vault"}`. Fly KMS does not support asymmetric `nacl_box` in flyctl.
     The `{name,value}` deposit transits GitFacet memory over TLS (including the CLI gateway)
     directly to Fly Vault via `POST /v1/apps/{app}/secrets/{name}`. Enforce `Cache-Control:
     no-store`, no body logging and no persistence. `GET /v1/apps/{app}/secrets` requests
     metadata only, never `show_secrets=true`. GitFacet offers no value retrieval operation.

5. **Revocation is declaration-first.** Removing a name on `main` excludes it from subsequent
   dispatches. Explicit removal deletes the provider secret and declaration. Bounded reconciliation
   tracks orphan digests and deletes after seven days, allowing an earlier declaration revert.
   Switching providers leaves old values behind and disables background mutations there.

6. **Workflow files are main-governed and P-14-safe.** The only recognized path is
   `.gitfacet/ci.yaml` at the root or `<dir>/.gitfacet/ci.yaml` outside `.org/`. Case variants,
   symlinks, files over 64 KiB, and unknown YAML 1.2 fields are refused. `version: 1` contains
   `jobs`, with bounded triggers, paths confined below `<dir>`, a declared `type: service` identity,
   at most one valid `secrets_from` closed folder, non-empty shell commands and a bounded timeout.
   Creating, changing or deleting a workflow requires a human `admin` on its folder. Any job that
   reads `secrets_from` additionally requires a human `admin` on the secret folder. Unauthorized
   callers receive generic `non-autorise` even when the target folder is hidden.

7. **Dispatch uses a mutual OIDC claim.** GitFacet reads workflow configuration only from `main`.
   `trigger_identity` is the authenticated gateway identity that pushed `head_sha` (or explicitly
   approved/re-triggered exact `head_sha` on a pull request). Non-default branch pushes fail closed
   if durable provenance (`ci_branch_pushers`) cannot be recorded for every commit in the pushed
   range; before any automatic `push:branch`/`pull_request` dispatch without explicit approval of
   exact `head_sha`, GitFacet verifies that **every** unmerged commit since the `main` merge-base
   has recorded provenance (failing closed if any commit lacks provenance) and that every recorded
   pusher plus `trigger_identity` holds effective `read+` on **every** folder readable by the `as`
   service identity under current `main`, including `secrets_from`. On `push:main`, `trigger_identity`
   must hold that same `read+` set.

   Trust boundary: granting a person `read+` on a secret folder explicitly places them inside that
   folder's CI execution trust boundary (values remain write-only via API/CLI, but code they are
   authorized to run in CI receives those secrets). Secrets that must never run against unmerged
   branch code (such as production keys) belong in a closed folder whose workflows declare only
   `on: push:main` and whose `grants` include only release administrators and the deploy service
   identity. Any unauthorized mismatch skips the job with a safe record and no hidden names.
   Dispatch inputs contain only an opaque `job_id`.

   The Fly runner obtains a native token through `/.fly/api/v1/tokens/oidc`. Verify RS256 or
   ES256 against `https://oidc.fly.io/{org}/.well-known/jwks.json` with exact issuer
   `https://oidc.fly.io/{org}`, audience, validity interval, `app_name` and `machine_id`.
   Persist the machine ID returned synchronously by Fly before accepting the claim. The claim
   atomically consumes the queued run after fresh authorization and workflow digest checks.
   Both providers receive a 15-minute single-use Git token for the exact filtered head and a
   job-scoped callback token. The Fly runner strips undeclared variables, runs strict Bash
   under a timeout and masks every nonempty secret line and credential before reporting.

   For BYO, the pinned bootstrapper has only `id-token: write` and no `contents` or `actions` permission.
   It requests a native GitHub Actions OIDC JWT with the configured audience and calls
   `POST /api/internal/ci/claim`. Because GitHub's `workflow_dispatch` endpoint returns HTTP 204
   with no run id, `ci_runs.github_run_id` starts unset. At claim time, GitFacet validates issuer,
   audience, exact derived repository, default-branch workflow reference, a valid non-empty numeric
   `run_id` claim, claim TTL, an atomic single-use `queued -> running` transition (`github_run_id
   IS NULL`), **re-computes the job from fresh `main` confirming that `as`, `secrets_from` (hence
   the derived `runner_repo`) and `workflow_digest` still match `ci_runs`, and re-verifies that
   `trigger_identity` (and any snapshotted unapproved branch pushers) plus `as` still satisfy every
   dispatch rights requirement** (aborting and closing the run on any drift or revocation). On
   success, GitFacet records `jwt.run_id` on the run row (with uniqueness per runner repository) and
   returns a single-use 15-minute scoped Git token acting as `as`, the exact `head_sha`, commands
   pinned from `main` and the `secrets.ci` allowlist. A single filtered checkout may negotiate
   depth before requesting the pack. The versioned bootstrapper binds only sorted declarations
   in the claim step, intersects them with fresh policy, masks individual lines and runs commands
   with `bash -euo pipefail`. A scoped callback token reports completion. Reprovisioning checks
   the sole workflow blob and uses its SHA for updates. Foreign files stop dispatch.

8. **Run listings and logs are caller-scoped and execution metadata is non-secret.** Postgres stores
   non-secret CI execution records (`ci_runs` plus authenticated branch-push provenance
   `ci_branch_pushers`), including job and repository identifiers, ref, head SHA, job name,
   workflow directory, `workflow_digest`, `secrets_from`, triggering identity, snapshotted
   unapproved branch pushers, agent identity, runner repository, source-folder log scope, status,
   conclusion, provider, Fly machine or GitHub run id, claim deadline, timestamps and workspace CI-minute usage. The execution records
   store no secret name or value. Scrubbed Fly output is stored separately in `ci_run_logs`,
   capped at 1 MiB per job and expired after seven days. Both `GET /api/.../ci/runs?sha=...` and log reads from either provider perform a live `main`
   check requiring `read+` on every recorded source folder (and on the workflow's containing folder).
   Unauthorized runs are omitted from list responses and answered with an opaque 404 on single-run
   and log endpoints. PR checks use the revision matching the run head. Evidence includes every
   original image, workflow and readable folder at each main frontier. Checks exceeding manifest
   limits are omitted. `GET /api/.../ci/runs?sha=...` is the clean read API for Foundation 3.

## Consequences

- A folder is an environment by its isolated directory and `.permissions` identities. There are no
  hardcoded `dev`, `ci` or `prod` environments.
- The Fly runner and the deposit path are trusted. Masking protects literal lines against
  accidental disclosure. It cannot stop code authorized to use a secret from transforming or
  exporting it. Disable request and response body capture throughout the deposit path.
- Copying a secret name to another folder hashes to another Fly App or BYO repository. Renaming a
  folder intentionally disconnects its old app or repository and requires an administrator to redeposit or
  migrate the value.
- For BYO, GitHub Free is sufficient, and cache state is isolated per folder. Runner repositories and
  bootstrapper commits expose declared secret names to the customer’s runner administrators.
- A declaration removal blocks exposure immediately, while bounded cleanup preserves a short,
  explicit accidental-revert window.
- The service must maintain runner provisioning, provider secret reconciliation, OIDC verification,
  scoped token issuance, CI-minute accounting and log authorization. A malformed workflow or hidden
  source is skipped without disclosing the hidden folder.
- `push:main` and `push:branch` work without Foundation 3. Filtered pull requests consume the CI
  run read API and do not become a second policy authority.

## Rejected alternatives

- **Shared GitHub-hosted runner repositories are permanently abandoned.** GitFacet will never
  pool `ubuntu-latest` minutes for multiple customers in `gitfacet-runners`. The GitHub Actions
  terms make that an unsuitable SaaS execution backend, even with separate empty repositories.
- **One shared CI repository.** It would mix cache state and let a workflow that knows a name or path
  reach another folder's secret boundary.
- **GitFacet or Postgres as a secret vault.** This violates write-only custody and expands the
  compromise boundary with persistent plaintext custody.
- **GitHub Environments as the isolation primitive.** The private-repository paywall and shared
  environment semantics do not provide deterministic, per-folder isolation on GitHub Free.
- **Reading workflow files from a branch or pull request.** This is the Pwn Request class of attack
  that ADR-024 excludes. Only `main` is policy authority.
- **Dispatch inputs containing paths, titles, tokens or secrets.** GitHub event metadata would become
  an exfiltration surface. The dispatch contains only the opaque job id.
- **Treating a Git push deletion as a GitHub soft delete.** GitHub does not provide the assumed API.
  Declaration-first blocking plus bounded reconciliation is the honest revocation protocol.
- **A readable `secrets.local` value in V1.** A separate slot is reserved so a future vault-backed
  local feature cannot downgrade a write-only CI secret.

## References

- [ADR-015 — identities and service accounts](ADR-015-identities-and-service-accounts.md)
- [ADR-020 — managed GitHub storage](ADR-020-managed-github-storage.md)
- [ADR-024 — main-governed multi-branch support](ADR-024-main-governed-branches.md)
- [Foundation 4 OpenSpec change](../../openspec/changes/add-ci-secrets-and-isolated-runners/)
- [P-46 — review, CI and search for people who see only a facet](../../blueprint/hard-problems.md#p-46--review-ci-and-search-for-people-who-see-only-a-facet)
- [Permissions schema](../permissions.schema.json)
