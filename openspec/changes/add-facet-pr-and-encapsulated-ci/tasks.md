# Tasks

## Docs and decision record

- [ ] Add ADR-022 and index it in `docs/adr/README.md`.
- [ ] Keep ADR-015 service-account identity and ADR-021 `FacetEngine` projection authoritative.
- [ ] Update the canonical OpenSpec specifications after implementation lands.

## Domain model and database

- [ ] Add CI provider, scope, technical repository, workflow, environment, proposal, check-run,
      review, log and artifact records with tenant/repository/scope keys and opaque IDs.
- [ ] Add unique constraints for `(repo, normalized_scope)`, `(repo, scope, environment, key)` and
      `(proposal, scope, facet_sha, canonical_proposal_sha)`.
- [ ] Store only secret metadata, GitHub ciphertext references and audit events. Add rotation,
      deletion and provider-reconciliation states.
- [ ] Add bounded retention and deletion jobs for logs, artifacts, ephemeral branches and stale
      technical repositories.

## Scope export and GitHub providers

- [ ] Extend the PR #280 facet-export path to create one private technical repository per scope,
      using a dedicated `agent-*` service account and no alternate-scope objects.
- [ ] Implement managed-org installation/token scope, tenant quotas, concurrency caps and fail-safe
      `503` behavior when the quota is exhausted.
- [ ] Implement Phase 3 BYO GitHub App/org installation with direct customer billing and strict
      separation from managed credentials.
- [ ] Add webhook signature verification, delivery idempotency, check-run reconciliation and
      technical-repository garbage collection.

## Permissions and workflow policy

- [ ] Resolve every route's caller rights from current `main` `.permissions` at the exact scope.
- [ ] Enforce `admin`/`write`/`read` behavior and missing-response indistinguishability server side.
- [ ] Add `.github/workflows/.permissions` inheritance policy, workflow syntax/action pin checks,
      scope confinement and a secret-reference policy.
- [ ] Reject untrusted, cross-scope and workflow-editing PR jobs that request secrets. Never attach
      production secrets to `pull_request` jobs.

## Environments and secrets

- [ ] Add UI and API for scope environments, variable names, write-only secret values, approvals,
      deployment history, `workflow_dispatch` inputs and `concurrency` groups.
- [ ] Add `gfct secret set`, `.env` import with local parsing, rotation and safe confirmation output.
- [ ] Encrypt values client-side with the GitHub Environments API LibSodium key and test that no
      plaintext reaches logs, database rows, events or responses.
- [ ] Add protected production approval routes and audit events with revocation checks immediately
      before approval.

## Linear proposals and PRs

- [ ] Add proposal creation/update/rebase endpoints and UI backed by a linear chain from `main`.
- [ ] Reject `.org/` and `.permissions` edits in initial phases. If the admin metadata phase is
      enabled, require `gfct validate`, `check_push` and compare-and-swap against current `main`.
- [ ] Apply `different-readers` checks and filter proposal existence, labels, diffs, comments,
      approvals, checks and artifacts by current permissions.
- [ ] Invalidate approvals on new commits, permission revocations, base changes or workflow policy
      changes.
- [ ] Sync only touched scopes to `pr/<id>`, record `facet_sha ↔ canonical_proposal_sha`, trigger
      `pull_request`, and proxy checks/logs/artifacts without hidden paths or values.
- [ ] Implement replay/squash/rebase merge under the repository push lock and reject all two-parent
      merge commits.

## Verification

- [ ] Add Rust tests for scope normalization, service-account job identity, ACL inheritance,
      workflow tampering, merge linearity and FacetEngine SHA mapping.
- [ ] Add web/API tests for SEC-29 no-leak responses, missing-vs-hidden behavior, revocation fences,
      secret write-only handling, webhook idempotency and approval invalidation.
- [ ] Add GitHub API contract tests for Environments, Actions workflow dispatch, check runs,
      artifacts, logs, environments and deployment approvals.
- [ ] Execute the REC+ fixture in `design.md`, merging `rec`, `rec-build` and `secretariat`, with
      all eight workflows and all 18 named secret slots.
- [ ] Run OpenSpec strict validation, docs formatting, workflow validation and the repository's
      applicable Rust/web checks before opening the PR.
