# Tasks

## 1. Decision record and data model

- [ ] 1.1 Write `docs/adr/ADR-022-external-repository-source-of-truth.md` (hosting choice, trust trade-off, how new upstream commits are detected, rewrites followed and reported, GitLab token choice) and add an amendment note to ADR-020 §9 and §10 pointing to it; verify both are linked from `docs/adr/README.md`
- [ ] 1.2 Add `web/db/migrations/0011_external_repositories.sql` (`external_github` / `external_gitlab` provider values, external identity, acknowledgment, `last_processed_head`, guard state, encrypted credential and GitLab webhook secret columns, `guard_enabled`, and the `workspace_github_preapprovals` table) and verify `web/scripts/test-migrations.sh` passes, including a downgrade-free rerun
- [ ] 1.3 Extend `web/lib/store.ts` `StorageProvider` and the Postgres and memory stores with the new fields; verify store unit tests cover create, read, and deduplicated `last_processed_head` updates
- [ ] 1.4 Make installation sync (`web/lib/github-sync.ts`) skip `external_*` rows; verify a test where an installation sync neither creates nor re-enables an unacknowledged external repository

## 2. Gateway: external upstreams

- [ ] 2.1 Add `server/modules/upstream-gitlab` (Basic user `oauth2`, token never logged) mirroring `upstream-github`; verify unit tests for header construction and `Debug` redaction
- [ ] 2.2 Accept and validate `external_upstream` in `tenant-saas` against the `(provider, host)` allow list, rejecting responses that carry both mappings; verify tests for the four `locataires-saas` delta scenarios
- [ ] 2.3 Process each new head once in the reference repository: ancestry check against the previous processed head (from the local copy, else I4 `last_processed_head`), sync log cause `rewrite`, serving continues; verify an E2E scenario that force-pushes the local upstream and asserts the next fetch is served with a forced update
- [ ] 2.4 Add the `head-processed` report (previous, head, rewrite flag, rules validity, invalid file and reason, last valid admins); verify gateway tests that concurrent triggers for one head send one report, and an E2E scenario with a broken `dev/.permissions` upstream keeps the unchanged 503 behaviour
- [ ] 2.5 Add authenticated internal endpoints `POST /internal/sync` (MainRepository synchronization under `fetch_lock`, then the V1 fan-out to impacted facets, ignoring the event payload head) and `POST /internal/validate-rules` (permission-file checks of `push_policy` only); verify gateway tests for signature rejection, a sync coalesced with an in-flight fetch, only impacted facets rebuilt, and the guard result codes
- [ ] 2.6 Document the new internal endpoints and environment variables in `server/README.md` and verify the documented commands start the gateway locally

## 3. Control plane: connection flow

- [ ] 3.1 Add the hosting choice to repository creation and onboarding (`web/app/onboarding`, repository creation in Settings), defaulting to managed; verify the managed path's existing onboarding tests still pass unchanged
- [ ] 3.2 GitHub connection: pick a repository from the customer GitFacet App installation, store `external_id`, propose `repo_slug`; verify tests for slug normalization and for refusing hosts other than github.com
- [ ] 3.3 GitLab connection: token submission with introspection (kind, project, Maintainer role, scopes, expiry), AES-256-GCM encryption with key ID; verify tests that personal and group tokens are refused and never stored
- [ ] 3.4 Acknowledgment step recording author and time; verify a route test that an unacknowledged repository resolves as unknown through I4
- [ ] 3.5 Reuse `onboarding-bootstrap` inspection and bootstrap planning for external repositories, writing the bootstrap commit with a conditional write on the inspected head; verify tests for missing files, moved head and existing invalid files
- [ ] 3.6 Return `external_upstream` from I4 (GitHub installation token scoped to `external_id`; decrypted GitLab token) with `last_processed_head`; verify `web/lib/internal-api.test.ts` cases
- [ ] 3.7 Disconnect action that deletes credential and webhook and purges the gateway copy; verify a test that the external repository receives no API write during disconnect
- [ ] 3.8 Write the customer setup guide (branch protection, bypass list, required check, GitLab tier limitation) under `docs/` and link it from Settings; verify the links resolve

## 4. Control plane: webhooks, guard and alerts

- [ ] 4.1 GitHub webhook handling on external repositories: `push` on the default branch calls `/internal/sync`, `pull_request` runs the guard; verify `web/lib/github-webhook.test.ts` covers forged signatures, other branches ignored, and a merge commit triggering one sync
- [ ] 4.2 GitLab project webhook created at connection with an encrypted random secret, for push and merge request events, and its handler (push on the default branch calls `/internal/sync`); verify tests for invalid secret, other branches and event types ignored, and hook deletion on disconnect
- [ ] 4.3 Guard worker publishing `GitFacet / permissions` as a GitHub check run or GitLab commit status, with author-to-identity mapping and the neutral result for unmapped authors; verify tests for the four guard scenarios
- [ ] 4.4 Branch protection inspection for GitHub (protection plus rulesets) and GitLab (protected branches), shown in Settings and refreshed daily; verify tests for "check not required" and "GitFacet not allowed to push"
- [ ] 4.5 Handle `head-processed` in `web/`: dedupe on `(repo, head)`, publish the guard result, alert admins once for invalid rules or a rewrite (old and new heads); plus GitLab token expiry emails at 14 and 3 days; verify tests that a duplicated report sends nothing and that non-admin notifications never name paths
- [ ] 4.6 Document in the customer setup guide how GitFacet follows a force push and how to recover commits dropped by it from the alert's old head; verify the steps against the local env

## 5. Optional setup: permissions check and collaborator import

- [ ] 5.1 Make the permissions check opt-in: `guard_enabled` (default off), an onboarding step with skip, and a Settings switch; verify tests that nothing is posted while off, results start after turning on, and turning off warns when the check is still required
- [ ] 5.2 Identify pull request authors through the linked Better Auth GitHub account, never email or login, with neutral results for unlinked and GitLab authors; verify the three author-mapping scenarios
- [ ] 5.3 Collaborator import (onboarding `Team` step with skip, and Settings): list collaborators and organization members with access, skip bots, admin deselection, `pending` pre-approvals; confirm the required GitHub App permissions against GitHub's docs first; verify tests with a mocked GitHub API including bots and a deselected person
- [ ] 5.4 Join on "Continue with GitHub" by account ID match (Better Auth hook), as `member` with no grants, never on email-code sign-in; verify tests for both sign-in methods
- [ ] 5.5 "Add N people to the directory" action writing one conditional commit with every `joined` person; verify tests for the commit's content and for a moved head
- [ ] 5.6 Flag people who lost GitHub access (`member`/`membership` webhooks and refresh on Settings open), with a remove link and no automatic removal; verify a test where a removed collaborator keeps access until an admin acts
- [ ] 5.7 Document both optional steps in the customer setup guide, including how to make the check required on GitHub and GitLab; verify the links

## 6. Integration checks

- [ ] 6.1 Add E2E scenarios to `tests/e2e/SCENARIOS.md` and the suite: direct commit visible on next fetch, concurrent direct and gateway writes, bootstrap, force push followed with forced update and alert, merged pull request propagated to impacted facets before the next fetch, lost event caught by the next request, invalid rules alert, optional steps skipped then done in Settings, imported collaborator joining with GitHub; verify `tests/e2e/run.sh` passes
- [ ] 6.2 Run the GitHub path manually against a sandbox repository with branch protection and a required check (`scripts/local-env`); record the result in the change's notes
- [ ] 6.3 Run the GitLab path against a gitlab.com sandbox project with a project access token; record the result and enable `EXTERNAL_REPOSITORIES_ENABLED` for GitLab only after it passes

## Workflow follow-up

- Sync the delta specs and archive the change once reviewed and shipped.
