# Tasks

- [ ] **#253 Slice 1 — User-chosen org handle & repo name at onboarding**: allow choosing `<workspace_slug>` (no forced random suffix) and `<repo_slug>` (default `workspace`) while persisting opaque `r-<ULID>` storage mapping and awaiting placeholder persistence before `/onboarding` redirect.
- [ ] **Enrollment race safety**: validate handle syntax and uniqueness across `workspaces` and `"organization"` before claiming enrollment, and make claim + insert atomic (or roll back the enrollment claim on unique-constraint / creation failure).
- [ ] **Early-acceptance member waiting state**: update `web/app/[workspace]/page.tsx` and `web/app/page.tsx` so non-admin members joining while a managed repository is still `provisioning`, `failed`, or absent see a neutral setup-pending screen distinct from `.permissions` access denial.
- [ ] **Workspace reset & cleanup**: provide safe workspace reset/deletion that cascades invitations/memberships, deletes the opaque `gitfacet-repos/r-<ULID>` repo, clears session `activeOrganizationId`, and triggers gateway cache purge (`#231`).
