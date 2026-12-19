# Proposal

## Why

GitFacet serves a single validated `main` branch, but users with narrow facets cannot obtain a
reviewable pull-request workflow or run CI without being granted access to the whole source
repository. GitHub-hosted pull requests and logs also expose branch names, diffs, comments,
artifacts and job credentials outside the caller's `.permissions` scope. P-04, P-13, P-14, P-33
and P-46 describe the resulting merge, metadata and revocation hazards.

## What Changes

- Add one private technical GitHub repository per configured CI scope, populated with only that
  scope's service-account facet using the facet-export primitives from PR #280.
- Encapsulate GitHub Actions behind GitFacet with a managed GitHub organization for capped SMB/beta
  usage and a Phase 3 BYO GitHub organization path where the customer pays GitHub directly.
- Make every job facet a dedicated `agent-*` service account from ADR-015. The PR author never
  supplies job privileges.
- Add folder-scoped environments, variables, secrets, workflow policy, schedule,
  `workflow_dispatch`, `concurrency`, deployment approvals, live badges, logs and artifacts.
- Add linear proposal and pull-request records anchored to current `main`, with permissions always
  capped by current `main` `.permissions` and `.org/identities.yaml`.
- Sync touched scopes to ephemeral `pr/<id>` branches, map `facet_sha` to the canonical proposal
  SHA through `FacetEngine`, and expose filtered checks and review data through GitFacet.
- Merge only through replay, squash or rebase to one-parent `main` commits.

## Non-Goals / Out of Scope

- Building custom multi-tenant runners, a custom CI scheduler or a custom Secret Vault.
- Giving any user a technical-repository URL, token or direct GitHub source-repository membership.
- Running jobs as the PR author or injecting production secrets into a PR workflow.
- Branch-carried `.permissions` or `.org/` directories. Initial phases reject those edits in
  proposals. An explicitly admin-gated metadata phase is future work.
- Two-parent merge commits, arbitrary force pushes, tags, or customer-facing Git branches.
- Code search over hidden paths or any server route that returns a hidden proposal, log, artifact,
  comment or workflow definition.

## Phases

1. **Encapsulated CI on `main`.** Scope repositories, managed GitHub Actions, service accounts,
   folder environments, write-only secrets, logs, artifacts, deployment approvals, cron schedules
   and manual dispatch.
2. **Linear PRs.** Proposal chains, filtered review and comments, CI checks and badges, approval
   invalidation, ephemeral PR branches and linear merge.
3. **BYO and scale hardening.** Customer GitHub App/org connections, direct GitHub billing, quota
   reconciliation, provider failover controls and large-scope fan-out limits.

## Capabilities

- `facet-scoped-ci`
- `facet-pull-requests`
- `ci-environments`

## Open Decisions for Implementation

- The managed-org quota defaults and BYO GitHub App permission set need production sizing.
- The first REC+ validation fixture must confirm the existing 18 secret names before import.
- GitHub retention limits and artifact redaction rules need an operations sign-off.
