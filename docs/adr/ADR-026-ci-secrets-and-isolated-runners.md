# ADR-026 — Write-only CI secrets in `.permissions` and isolated GitHub runners

## Status

**Proposed, December 21, 2026.** This decision defines GitFacet Foundation 4. It follows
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

3. **Each secret folder has an opaque empty runner repository.** GitFacet provisions a private
   repository in the customer’s dedicated GitHub organization through the `gitfacet-ci` GitHub
   App. Hash inputs are domain-separated by runner type:
   - Secret folder `(workspace_id, repo_id, canonical_secret_dir)`:
     `ci-<hex(sha256("secret\\0" + workspace_id + "\\0" + repo_id + "\\0" + canonical_secret_dir))[0..24]>`
   - Repository-level no-secret runner `(workspace_id, repo_id)`:
     `ci-<hex(sha256("nosecret\\0" + workspace_id + "\\0" + repo_id))[0..24]>`

   Both forms match `^ci-[0-9a-f]{24}$` and cannot collide with any legal folder name. Runner
   repositories contain no tenant, repository or folder names, no source code and only a pinned
   `.github/workflows/gitfacet-run.yml` bootstrapper. This works on GitHub Free and gives every
   folder its own `actions/cache` namespace. Workspace admins configure the organization and
   installation ID in Workspace Settings. Manual binding requires a matching active GitHub
   organization already connected to the workspace. A dedicated organization uses a signed
   OAuth callback and proof of GitHub organization administration. Both paths verify the
   active CI App installation and stable account ID and enforce one workspace per installation.
   Only single-tenant operators may explicitly configure a fallback pair. Customer ownership
   keeps Actions billing and policy under the customer’s control and avoids pooling hosted minutes
   across third parties. See the [setup and live tests](../ci-byo-runners.md).

4. **Deposits and secret management are client-side sealed boxes gated on human `admin`.** Web and
   CLI clients fetch `{key_id, public_key}`, list secret status (`gfct secret list`), deposit
   (`gfct secret set`), or delete (`gfct secret rm`) only after GitFacet verifies an effective
   human `admin` on the folder at current `main` (returning an opaque refusal without calling
   GitHub for missing, hidden, or unauthorized folders, and rejecting service identities and
   `write`/`read` callers). For deposits, the client encrypts locally with `crypto_box_seal` and
   sends only `{name, key_id, encrypted_value}`. GitFacet checks the human admin again, validates
   the declaration and quota, forwards ciphertext to GitHub, and commits the name to the folder's
   `.permissions` on `main` when absent. Plaintext never enters GitFacet memory, logs, servers or
   Postgres.

5. **Revocation is declaration-first and cleanup is honest.** Removing a name from the folder's
   `.permissions` on `main` immediately prevents the bootstrapper from exporting it, even if the
   GitHub repository secret remains during reconciliation. `gfct secret rm` and the web delete
   operation remove both the GitHub secret and declaration. A bounded reconciliation sweep deletes
   orphaned GitHub secrets after a documented grace period. A revert during that period can restore
   the declaration without losing the value. No nonexistent GitHub soft-delete API is assumed.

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

   The pinned bootstrapper has only `id-token: write` and no `contents` or `actions` permission.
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
   only non-secret CI execution records (`ci_runs` plus authenticated branch-push provenance
   `ci_branch_pushers`), including job and repository identifiers, ref, head SHA, job name,
   workflow directory, `workflow_digest`, `secrets_from`, triggering identity, snapshotted
   unapproved branch pushers, agent identity, runner repository, source-folder log scope, status,
   conclusion, recorded GitHub run id, claim deadline, timestamps and workspace CI-minute usage. It
   stores no secret name or value. Both `GET /api/.../ci/runs?sha=...` and on-demand GitHub log fetches perform a live `main`
   check requiring `read+` on every recorded source folder (and on the workflow's containing folder).
   Unauthorized runs are omitted from list responses and answered with an opaque 404 on single-run
   and log endpoints. PR checks use the revision matching the run head. Evidence includes every
   original image, workflow and readable folder at each main frontier. Checks exceeding manifest
   limits are omitted. `GET /api/.../ci/runs?sha=...` is the clean read API for Foundation 3.

## Consequences

- A folder is an environment by its isolated directory and `.permissions` identities. There are no
  hardcoded `dev`, `ci` or `prod` environments.
- GitFacet never receives plaintext CI secrets and has no secret-bearing Postgres schema.
- Copying a secret name to another folder hashes to another empty runner repository. Renaming a
  folder intentionally disconnects its old repository and requires an administrator to redeposit or
  migrate the value.
- GitHub Free is sufficient, and cache state is isolated per folder. Runner repositories and
  bootstrapper commits expose declared secret names to the customer’s runner administrators.
- A declaration removal blocks exposure immediately, while bounded cleanup preserves a short,
  explicit accidental-revert window.
- The service must maintain runner provisioning, GitHub secret reconciliation, OIDC verification,
  scoped token issuance, CI-minute accounting and log authorization. A malformed workflow or hidden
  source is skipped without disclosing the hidden folder.
- `push:main` and `push:branch` work without Foundation 3. Filtered pull requests consume the CI
  run read API and do not become a second policy authority.

## Rejected alternatives

- **One shared CI repository.** It would mix cache state and let a workflow that knows a name or path
  reach another folder's secret boundary.
- **GitFacet or Postgres as a secret vault.** This violates write-only custody and expands the
  compromise boundary with plaintext at rest and in process memory.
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
