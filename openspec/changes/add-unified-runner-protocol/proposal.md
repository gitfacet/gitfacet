# Add the unified runner protocol

## Why

CI jobs run on one size of Fly machine or on GitHub Actions. Customers need their own machines,
larger managed ones, their own container image, plain environment variables, and access to a cloud
account without a stored key.

## What changes

- Workflow jobs accept `runs_on`, `image` and `env`. Existing files and their digests do not change.
- Managed runners come in three sizes.
- Workspace admins create external runner pools. Runners register, poll and claim through Runner
  Protocol v1, with an Ed25519 key each.
- A pool's secrets are stored as ciphertext that only its runners can open.
- Managed and pool jobs receive a signed identity token, `GITFACET_ID_TOKEN`.
- Workspace Settings shows managed runners, external pools and GitHub Actions in three tabs.

## Impact

- Migration `0018_ci_runner_pools`. It adds four tables and six nullable columns on `ci_runs`.
- New optional settings: `CI_JOB_OIDC_PRIVATE_KEY` and `FLY_CI_*`. Unset, the plan is unchanged.
- Decision record: [ADR-030](../../../docs/adr/ADR-030-unified-runner-protocol.md).
