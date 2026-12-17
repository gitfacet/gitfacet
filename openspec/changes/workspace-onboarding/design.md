# Design — Workspace Onboarding, Invitations, Early Acceptance & Reset

## 1. Public Handles vs. Opaque Internal Mapping

- `<workspace_slug>` is validated using `slugProblem` (length 2–39, lowercase `^[a-z0-9-]+$`, no leading/trailing/consecutive hyphens, and disjoint from `RESERVED_WORKSPACE_SLUGS`), matching PostgreSQL `workspaces_slug_check` (`0001_workspaces.sql`, `0002_github_installations.sql`) and the gateway's `is_workspace_slug`.
- `<repo_slug>` defaults to `workspace` and is validated against `0007_managed_github_storage.sql` `workspace_repos_storage_shape_check` (`^[a-z0-9][a-z0-9._-]{0,99}$`, no `..`, not ending in `.git`, and disjoint from `settings`, `integrations`, `gh`, `mcp`).
- `workspace_repos` maps `(workspace_slug, repo_slug)` to `(storage_org, storage_repo_name = r-<ULID>)`, supplied privately to the gateway as I4 `upstream_repo` and never exposed publicly.

## 2. Enrollment Isolation & Concurrent Handle Race Safety

- `/enroll/<id>` strictly matches the signed-in account email against `enrollment.email` (case-insensitive) and returns the same generic error page for unknown, expired, revoked, used, or mismatched-email links.
- Checking handle syntax and uniqueness across `workspaces.slug` and Better Auth `"organization".slug` before calling `claimEnrollment` rejects obvious invalid/taken submissions cheaply.
- Because a pre-check alone has a TOCTOU race if two enrolled users simultaneously submit the same free handle, `beforeCreateOrganization` / workspace creation must treat the enrollment claim and `organization`/`workspaces` insert atomically (or roll back the claimed enrollment `used_at = NULL`, `organization_id = NULL` whenever creation fails on a `23505` unique violation or upstream error) so the losing racer's enrollment stays `pending` instead of getting stranded as `incomplete`.

## 3. Team Invitations & Early Acceptance (`provisioning` / `failed` / no `.permissions`)

- Team invitations bind to an existing Better Auth `organization` created in Step 1 (`Workspace`); no team invitation can exist prior to organization creation.
- Workspace creation awaits/persists the `(workspace_id, repo_slug)` placeholder row before redirecting to `/onboarding`, preventing retries in `DoneStep` from falling back to `"workspace"`.
- If a second member opens `/accept-invitation/<id>` during `Team` before the repository is `ready`:
  - Non-admin members (`member`) do not trigger provisioning and are not routed into admin onboarding; once the UI alignment ships in `web/app/[workspace]/page.tsx` and `web/app/page.tsx`, they see a neutral setup-pending state distinct from `.permissions` access denial.
  - Invited admins retry idempotently against the single existing placeholder row and opaque `r-<ULID>` repository.

## 4. Workspace Deletion & Onboarding Reset

- Resetting a workspace so its creator can re-run Step 1 (`Workspace`) removes the `organization`, `workspaces`, `workspace_repos`, `member`, and pending `invitation` rows, clears `activeOrganizationId` on active sessions, deletes the backing `gitfacet-repos/r-<ULID>` repository, and purges gateway/FacetEngine disk & RAM caches (`#231`).
- Any prior `/accept-invitation/<id>` URL becomes unusable and renders the same generic refusal as an unknown/expired invitation until fresh invitations are sent from the recreated workspace.
