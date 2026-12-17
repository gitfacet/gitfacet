# Design — Workspace Onboarding, Invitations, Early Acceptance & Reset

## 1. Public Handles vs. Opaque Internal Mapping

- `<workspace_slug>` is validated at the application layer by `slugProblem` (length 2–39, lowercase `^[a-z0-9-]+$`, no leading hyphen, trailing hyphen, or `--`, and disjoint from `RESERVED_WORKSPACE_SLUGS`). `slugProblem` is **strictly narrower and authoritative**: Postgres `workspaces_slug_check` (`web/db/migrations/0002_github_installations.sql:14-17`) and the gateway's `is_workspace_slug` (`server/modules/tenant-saas/src/lib.rs:307-313`) both allow trailing or consecutive hyphens (`acme-`, `acme--x`), and the SQL constraint only reserves nine gateway paths, so callers MUST NOT rely on the DB constraint or gateway to reject invalid handles.
- `<repo_slug>` defaults to `workspace` and is validated against `web/db/migrations/0007_managed_github_storage.sql` `workspace_repos_storage_shape_check` (matching the existing `isManagedSlug` rule in `web/lib/managed-provisioning.ts`: `^[a-z0-9][a-z0-9._-]{0,99}$`, no `..`, not ending in `.git`, and disjoint from `settings`, `integrations`, `gh`, `mcp`; `#253` Slice 1 shares this helper with the onboarding UI).
- `workspace_repos` maps `(workspace_slug, repo_slug)` to `(storage_org, storage_repo_name = r-<ULID>)`, supplied privately to the gateway as I4 `upstream_repo` and never exposed publicly.

## 2. Enrollment Isolation & Concurrent Handle Race Safety

- `/enroll/<id>` strictly matches the signed-in account email against `enrollment.email` (case-insensitive) and returns the same generic error page for unknown, expired, revoked, used, or mismatched-email links.
- Checking handle syntax (`400` `invalid_slug`) and uniqueness across `workspaces.slug` and Better Auth `"organization".slug` (`409` `slug_taken`) before calling `claimEnrollment` rejects invalid/taken submissions before touching enrollments.
- Because a pre-check alone has a TOCTOU race if two enrolled users simultaneously submit the same free handle, immediate rollback (`used_at = NULL`, guarded by `organization_id IS NULL AND revoked_at IS NULL AND NOT EXISTS` matching `"organization"` metadata entry with that `enrollmentId`) MUST target **only the exact `enrollment.id` claimed by that failing request** (propagated via request context, never matched by email since an address may hold multiple enrollments) — or run in one transaction with the insert — and applies **strictly to definitive insert rejections where the `"organization"` insert is known not to have committed** (such as a `23505` unique-constraint collision on `organization.slug`). Ambiguous creation failures (such as client/query timeouts or transport errors where an `"organization"` insert may still be committing in flight) MUST NOT clear `used_at` immediately; they retain `renewEnrollment`'s one-minute `CLAIM_SETTLED` settling window so an in-flight creation can never be re-armed into a second workspace.

## 3. Team Invitations & Early Acceptance (`provisioning` / `failed` / no `.permissions`)

- Team invitations bind to an existing Better Auth `organization` created in Step 1 (`Workspace`); no team invitation can exist prior to organization creation.
- Workspace creation awaits/persists the `(workspace_id, repo_slug)` placeholder row before redirecting to `/onboarding`, preventing retries in `DoneStep` from falling back to `"workspace"`.
- If a second member opens `/accept-invitation/<id>` during `Team` before the repository is `ready`:
  - Non-admin members (`member`) do not trigger provisioning and are not routed into admin onboarding; once the UI alignment ships in `web/app/[workspace]/page.tsx` and `web/app/page.tsx`, they see a neutral setup-pending state distinct from `.permissions` access denial.
  - Invited admins retry idempotently against the single existing placeholder row and opaque `r-<ULID>` repository.

## 4. Workspace Deletion & Onboarding Reset

- Resetting a workspace so its creator can re-run Step 1 (`Workspace`) removes the `organization`, `workspaces`, `workspace_repos`, `member`, and pending `invitation` rows, clears `activeOrganizationId` on active sessions, deletes the backing `gitfacet-repos/r-<ULID>` repository, and purges gateway/FacetEngine disk & RAM caches (`#231`).
- Any prior `/accept-invitation/<id>` URL becomes unusable and renders the same generic refusal as an unknown/expired invitation until fresh invitations are sent from the recreated workspace.
