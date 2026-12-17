# Proposal

## Why

GitFacet already maps managed workspaces to opaque private repositories (`gitfacet-repos/r-<ULID>`) in Postgres and I4 (`upstream_repo`), so customer onboarding does not need to force a random suffix on the public organization handle or hardcode the repository name to `workspace`. At the same time, edge cases around concurrent handle collisions, beta enrollment consumption, early team-invitation acceptance while storage provisioning is incomplete, and workspace resets need explicit normative specification so product and security invariants match reality.

## What Changes

- Allow workspace creators during onboarding Step 1 (`Workspace`) to choose both `<workspace_slug>` (organization handle without a forced random suffix) and `<repo_slug>` (defaulting to `workspace`), while keeping the underlying `gitfacet-repos` repository name opaque (`r-<ULID>`).
- Require pre-claim handle syntax and uniqueness checks across both `workspaces.slug` and Better Auth `organization.slug`, paired with atomic claim-and-insert or immediate rollback of only the exact claimed `enrollment.id` (`used_at = NULL`, guarded by `organization_id IS NULL`, `revoked_at IS NULL`, and `NOT EXISTS` matching `"organization"` row) strictly on definitive insert rejections (such as a `23505` unique-constraint collision, while retaining `renewEnrollment`'s one-minute `CLAIM_SETTLED` settling window for ambiguous timeout/transport failures).
- Specify team-invitation ordering (`Team` requires an existing Step-1 `organization`), case-insensitive email binding, idempotent admin retries, and a dedicated non-admin waiting state when a member accepts an invitation before the managed repository is ready (explicitly capturing the current `web/app/[workspace]/page.tsx` alignment gap).
- Specify workspace deletion / onboarding reset semantics: cascading invalidation of pending `/accept-invitation/<id>` links, cleanup of the backing `r-<ULID>` repository and gateway disk/RAM caches (`#231`), clearing active session organization pointers, and re-inviting teammates on the recreated workspace.

## Non-Goals / Out of Scope

- Automatically merging two workspaces created independently by separate beta-enrolled users.
- Exposing internal `storage_org`, `r-<ULID>`, or upstream provider errors to browsers, Git clients, or MCP outputs.
- Allowing team invitations to be created before onboarding Step 1 creates an `organization`.
