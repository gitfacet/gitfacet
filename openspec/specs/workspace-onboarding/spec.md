# workspace-onboarding — canonical specification

> Canonical specification added on December 17, 2026 from `openspec/changes/workspace-onboarding/`.

## Purpose

Define the complete lifecycle and edge-case behavior of SaaS workspace onboarding: choosing a public organization handle and initial repository name backed by an opaque storage repository, isolating beta enrollments, sending and accepting team invitations (including before the workspace repository is ready), and resetting or deleting an existing workspace.

## Requirements

### Requirement: user-chosen organization handle and repository name

During onboarding, the workspace creator MUST be allowed to choose both the public organization handle (`<workspace_slug>`) and the initial repository name (`<repo_slug>`, defaulting to `workspace`) without forcing a random suffix on the public handle. Both identifiers MUST be validated strictly before persistence:

- `<workspace_slug>` MUST be 2 to 39 characters long, match `^[a-z0-9-]+$` with no leading hyphen, trailing hyphen, or consecutive `--`, and MUST NOT collide with reserved application or gateway routes (`RESERVED_WORKSPACE_SLUGS`). Since `slugProblem` is strictly narrower than `workspaces_slug_check` and the gateway's `is_workspace_slug` (which both allow trailing or consecutive hyphens), application validation is authoritative and MUST run before persistence.
- `<repo_slug>` MUST be 1 to 100 characters long, match `^[a-z0-9][a-z0-9._-]{0,99}$`, MUST NOT contain `..` or end with `.git`, and MUST NOT collide with reserved workspace section segments (`settings`, `integrations`, `gh`, `mcp`).
- The backing private repository in `gitfacet-repos` MUST remain generated and opaque (`^r-[0-9a-hjkmnp-tv-z]{26}$`), stored internally in `workspace_repos` and resolved via I4 `upstream_repo`, and MUST NOT be disclosed to browsers, Git clients, or MCP outputs.

#### Scenario: workspace creator picks custom handle and repository name

- **GIVEN** an authenticated enrolled user creating a workspace named `OVRSEA`
- **WHEN** they set the organization handle to `ovrsea` and the repository name to `second-brain`
- **THEN** the public workspace dashboard lives at `/ovrsea` and the clone URL is `https://git.gitfacet.com/ovrsea/second-brain.git`
- **AND** the underlying GitHub storage repository created in `gitfacet-repos` keeps an opaque `r-<ULID>` name mapped internally without ever surfacing in the UI or Git remotes

#### Scenario: invalid or reserved handle or repository name is rejected

- **WHEN** a creator submits a handle containing uppercase, `--`, or a reserved route (such as `settings` or `api`), or a repository name containing `..`, `.git`, or a reserved section
- **THEN** workspace or repository creation is rejected with a validation error before modifying persistent state

### Requirement: enrollment isolation and non-consumption on failure

A GitFacet beta enrollment link (`/enroll/<id>`) MUST be bound to a single recipient email and allow at most one workspace creation. Any other signed-in user opening the link MUST receive the same generic refusal shown for an unknown, expired, or revoked enrollment (no account or enrollment enumeration). Organization handle syntax validation and uniqueness checks across both `workspaces.slug` and Better Auth `organization.slug` MUST run before claiming the enrollment, AND the enrollment claim MUST either execute atomically with `organization`/`workspaces` persistence or clear `used_at = NULL` immediately **only on definitive insert rejections where the `"organization"` insert is known not to have committed** (such as a `23505` unique-constraint collision on `organization.slug`, targeting **only the exact `enrollment.id` claimed by that failing request** — propagated via request context, never matching by email since one address can hold multiple enrollments — or sharing one transaction with the insert, guarded by `organization_id IS NULL`, `revoked_at IS NULL`, and `NOT EXISTS` matching `"organization"` row carrying its `enrollmentId`). Ambiguous creation failures (such as client/query timeouts or transport errors where an `"organization"` insert may still be committing in flight) MUST NOT clear `used_at` immediately; they retain `renewEnrollment`'s one-minute `CLAIM_SETTLED` settling window so an in-flight creation can never be re-armed into a second workspace.

#### Scenario: handle collision does not burn an enrollment

- **GIVEN** an enrolled user with a pending enrollment submits an already-taken handle such as `ovrsea` (or a syntactically invalid handle)
- **WHEN** `beforeCreateOrganization` checks handle syntax and uniqueness across `workspaces` and `organization`
- **THEN** creation fails with `409` (`slug_taken`) on collision — or `400` (`invalid_slug`) on syntax/reserved errors — before claiming the enrollment
- **AND** the enrollment remains `pending` so the user can retry with another handle without admin intervention

#### Scenario: a second teammate opens the first member's enrollment link

- **GIVEN** `alice@company.com` holds a pending `/enroll/<id>` link and `bob@company.com` opens it while signed in
- **WHEN** `EnrollPage` compares the enrollment email to the signed-in session email
- **THEN** `bob@company.com` receives the same generic invalid-link page as an expired or unknown link
- **AND** Alice's enrollment stays `pending` and untouched

#### Scenario: two teammates receive separate enrollments without coordinating

- **GIVEN** `alice@company.com` and `bob@company.com` each hold their own pending enrollment for the same company
- **WHEN** Alice and Bob concurrently attempt to create a workspace using the same handle `company` instead of one inviting the other
- **THEN** at most one succeeds on `company`, and any losing racer rejected immediately by pre-check or by a definitive insert rejection (such as the `23505` unique-constraint collision where the `"organization"` insert did not commit and no `"organization"` row exists for its enrollment) keeps its enrollment `pending` (not `incomplete`)
- **AND** any failure after an `organization` row was inserted — or any ambiguous timeout/transport failure where creation may still be in flight — never clears `used_at` immediately without `renewEnrollment`'s settling window
- **AND** if Bob subsequently submits a different handle, Alice and Bob end up in two separate workspaces rather than merging automatically

### Requirement: team invitations require an existing workspace

Team invitations (`/accept-invitation/<id>`) MUST belong to an existing organization created during onboarding Step 1 (`Workspace`). The platform MUST NOT allow sending workspace invitations before Step 1 completes. Accepting an invitation MUST require a signed-in account whose email matches the invitation email case-insensitively; any mismatch MUST display the same generic refusal as an unknown, expired, or revoked invitation.

#### Scenario: mismatched account cannot inspect or accept an invitation

- **GIVEN** a pending invitation addressed to `bob@company.com`
- **WHEN** `carol@company.com` opens `/accept-invitation/<id>`
- **THEN** GitFacet displays the generic unusable-invitation page without revealing workspace membership or details
- **AND** the invitation remains `pending`

### Requirement: early acceptance before the managed repository is ready

Workspace creation MUST persist the managed repository placeholder row for the user's chosen `repo_slug` and start (or await) provisioning before moving into `Team`, so the chosen `repo_slug` is preserved across retries and redirects. If a second member accepts an invitation during `Team` before the initial managed repository reaches `ready`:

- If the member is a **non-admin** (`member`), GitFacet MUST NOT trigger or retry repository provisioning on their behalf, MUST NOT route them to admin `/onboarding` (unless they hold their own separate enrollment), MUST NOT leak internal `r-<ULID>` names or upstream provider errors, and SHOULD show a dedicated neutral waiting state (*workspace repository is still being set up*) clearly distinct from *you do not yet have read permissions in `.permissions`*.
  - *Implementation note*: As of December 17, 2026, `web/app/[workspace]/page.tsx` handles non-admin members cleanly without starting provisioning or sending them to `/onboarding`, while checking `myReadableRepos` directly — when provisioning has not finished yet (or `view.managedRepos` has no `ready` repository), it currently displays `"Nothing to read yet"` / `"You don't have rights in <workspace>'s repository yet"` (or `"No repository yet"` if `workspaces` itself is missing in `web/app/page.tsx`). Distinguishing `provisioning`/`failed` from `.permissions` denial for non-admins is a tracked UI alignment item.
- If the accepted user is an **admin** or owner, any retry of initial provisioning MUST remain idempotent against the single `(workspace_id, repo_slug)` record and its assigned opaque `r-<ULID>` repository.

#### Scenario: non-admin member accepts an invitation while repository is still provisioning

- **GIVEN** an owner created organization `ovrsea` and invited `bob@ovrsea.com` as `member` while `ovrsea/workspace` is still in `provisioning` (or `failed`)
- **WHEN** Bob opens `/accept-invitation/<id>` and clicks **Join workspace**
- **THEN** Bob becomes a member of `ovrsea`, sets `ovrsea` active, and is redirected to `/` -> `/ovrsea`
- **AND** Bob cannot trigger repository provisioning, is not sent into admin onboarding steps, and sees no opaque `r-<ULID>` identifier or upstream error
- **AND** once provisioning completes and `.permissions` grants Bob access, refreshing opens his filtered reader directly

#### Scenario: second admin lands while initial repository setup failed or is pending

- **GIVEN** a second user invited with an admin role lands while the repository row is `provisioning` or `failed`
- **WHEN** they visit the dashboard or onboarding retry path
- **THEN** provisioning reconciles the same existing `workspace_repos` placeholder row and opaque `r-<ULID>` storage repository without creating a duplicate repository or random suffix

### Requirement: workspace deletion or onboarding reset invalidates prior invitations

When an existing workspace is deleted or reset so its creator can restart onboarding from the `Workspace` step, all pending invitations tied to the deleted workspace MUST be invalidated immediately, its backing `r-<ULID>` repository in `gitfacet-repos` and gateway/cache state (`#231`) MUST be purged cleanly, and the session's active organization pointer MUST be cleared. Anyone later opening a previous `/accept-invitation/<id>` link MUST receive the same generic invalid-invitation refusal as for an unknown or expired invitation. Teammates MUST be re-invited after the recreated workspace exists; in invite-only beta, a teammate who has not yet created an account cannot sign up until that new invitation (or a pending enrollment) is created.

#### Scenario: teammate opens an old invitation link after workspace reset

- **GIVEN** creator `alice@ovrsea.com` created workspace `ovrsea-57jt8r`, invited `bob@ovrsea.com`, and an admin then deletes `ovrsea-57jt8r` (plus its backing `r-<ULID>` repository and gateway cache) so Alice can re-onboard cleanly as `ovrsea`
- **WHEN** `bob@ovrsea.com` opens the previous `/accept-invitation/<old_id>` link (or tries to sign up with only that invalidated invitation)
- **THEN** `/accept-invitation/<old_id>` shows the generic unusable-invitation screen without leaking the prior or new workspace
- **AND** once Alice recreates `ovrsea` and sends a fresh invitation, Bob can accept the new link and join `ovrsea`
