# Write-only CI secrets and managed Fly Machines or customer GitHub runners

## Why

GitFacet needs folder-scoped CI and deployment jobs without storing secret plaintext, without
trusting workflow definitions from a branch or pull request, and without exposing hidden folders or
unauthorized secret folders to branch code. A shared runner repository, a readable local-secret
field, or workflow configuration read from the triggering ref would let an ordinary writer cross a
closed-folder boundary. GitHub Environments also impose a private-repository paywall and do not
provide the per-folder cache isolation required by Foundation 4.

## What changes

- Extend version 2 `.permissions` with optional write-only `secrets.ci` declarations. Refuse
  `secrets.local` in V1, enforce quotas and reserved prefixes, and require a closed folder with a
  human administrator and no `@all` grant.
- Default to one opaque Fly App per secret folder and one no-secret app per repository.
  Run a versioned OCI image in a fresh Firecracker machine with explicit platform secret
  bindings. Fly Vault deposits transit GitFacet memory over TLS. Store no values or ciphertext.
- Preserve the optional customer GitHub Actions organization through `/api/github/ci/install`,
  client-side NaCl sealed boxes and a versioned bootstrapper. Permanently abandon shared
  GitHub-hosted `gitfacet-runners` repositories under the Actions terms.
- Add strict root or folder `.gitfacet/ci.yaml` workflow declarations. Read them only from `main`,
  require human-admin ownership and apply an additional secret-folder admin check for
  `secrets_from` jobs.
- Dispatch with an opaque job id and mutually validate the native Fly (app and machine) or GitHub Actions OIDC JWT before
  issuing a single-use scoped token, command list and secret allowlist. Apply a branch/PR
  cross-folder read guard and proxy logs only to callers with live `main` rights.
- Keep non-secret CI execution metadata (`ci_runs` and `ci_branch_pushers`) and CI-minute
  accounting in Postgres. Store scrubbed Fly logs separately for seven days, capped at 1 MiB. Expose a Foundation 3-compatible run query API without coupling
  pull-request storage to CI execution.

## Capabilities

### Modified capabilities

- `format-permissions` — parse and validate `secrets.ci` and refuse `secrets.local`.
- `controle-push` — enforce main-only CI authority and human-admin ownership for workflow and
  secret declaration changes.

### New capabilities

- `ci-secrets-and-runners` — define runner derivation, client-side deposits, workflow schema,
  dispatch claims, execution records, reconciliation and log authorization.

## Out of scope

- Plaintext local secrets, readable local vault integration, or `gfct env run`.
- Arbitrary GitHub Actions workflows, customer source code in runner repositories, or user-defined
  runner bootstrapper content.
- Pull-request review, merge buttons and filtered pull-request storage from Foundation 3.
- GitHub-hosted runner billing beyond recording and enforcing workspace CI-minute usage.
