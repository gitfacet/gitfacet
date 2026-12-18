# Proposal

## Why

Today every new workspace gets a GitFacet-hosted repository (ADR-020), and existing code can only
arrive as new commits on top of it. Teams that already live in GitHub or GitLab (pull requests, CI,
deploy hooks, existing tooling) cannot adopt GitFacet without moving their repository, and the
backup added in #270 only copies GitFacet's `main` one way. These teams want GitFacet as a filtered
door into the repository they already have, while that repository stays the source of truth and
keeps working exactly as before for people with direct access.

## What Changes

- Repository creation asks where the repository lives:
  - **GitFacet hosts your repository** (today's managed storage, still the default).
  - **Use your existing GitHub or GitLab repository**, which stays the source of truth.
  The choice is fixed at creation. Changing it later is a separate migration, out of scope here.
- An external repository is reached through the customer's own GitHub App installation or a GitLab
  project access token. GitFacet never moves or copies it into `gitfacet-repos`.
- The sync works in both directions, with no copying job:
  - People with direct access keep pushing, merging and running CI on GitHub or GitLab.
  - GitFacet users clone and pull filtered views and push through the gateway. The gateway writes
    to the external `main` only if `main` still points to the commit it checked (existing
    `controle-push` behaviour).
- When a commit lands on the external `main`, by a direct push or a merged pull or merge request,
  GitFacet syncs and propagates it: the provider's push event makes GitFacet fetch the new head and
  update every affected person's view (`facet-engine` fan-out), so readers get it on their next
  fetch with no waiting. The head check every Git request already does stays the authority and
  catches lost events. Each new head is processed once, whatever the trigger: fetch, load rules,
  log, detect invalid rules and rewrites, propagate, publish the permissions guard result.
- Connecting requires an explicit acknowledgment from a workspace owner. Anyone with direct
  access to the external repository can read every file and its whole history, and anyone who can
  push to its `main` can change `.org/` and `.permissions`. That makes them repository admins in
  practice, whatever the permission files say.
- An optional **permissions check** (`GitFacet / permissions`) reports on GitHub (check run) or
  GitLab (commit status) for every pull or merge request and every new head of `main`. It
  validates permission files with the same rules as gateway push. Pull request authors are
  identified only by a GitHub account linked to their GitFacet user, never by email. It is off
  until an admin turns it on, at onboarding or later in repository Settings, and Settings shows
  whether branch protection makes it required.
- An optional **collaborator import** (GitHub only), at onboarding or later in repository
  Settings, pre-approves the repository's collaborators by GitHub account ID. They join the
  workspace by continuing with GitHub, with no grants. An admin then adds them to
  `.org/identities.yaml` in one confirmed commit. People who lose GitHub access are flagged to
  admins, never removed automatically.
- When the external `main` carries invalid permission files, GitFacet still refuses service with
  HTTP 503 (unchanged), and now also alerts repository admins with the offending commit.
- If the external `main` is rewritten (force push), GitFacet follows it: views are recomputed and
  GitFacet clones get a forced update. Rewrites are the maintainers' responsibility; GitFacet only
  alerts repository admins once with the old and new heads, and Settings warns when branch
  protection allows force pushes.
- A repository without GitFacet permission files (`.org/identities.yaml`, root `.permissions`)
  goes through a bootstrap step. GitFacet proposes those files and writes them as one commit on
  the external `main` with the same conditional write.
- The outbound backup (`managed-github-storage`) does not apply to external repositories.
- ADR-020 §9 ("existing code arrives as new commits") is amended by a new ADR-022 that defines the
  external option.

## Capabilities

### New Capabilities
- `external-repository`: connecting an existing GitHub or GitLab repository as the source of
  truth. Covers credentials and scopes, the direct-access acknowledgment, bootstrapping
  permission files, detecting and processing new upstream commits, the optional permissions check
  and collaborator import, alerts for invalid rules and rewrites, and disconnecting.

### Modified Capabilities
- `workspace-onboarding`: repository creation offers the hosting choice. The rule that the
  backing repository is always an opaque `gitfacet-repos` repository applies only to the managed
  option.
- `managed-github-storage`: "simplified managed onboarding" applies when the managed option is
  chosen. A customer GitHub connection is no longer only a backup destination: it can also be the
  source of truth of an external repository.
- `locataires-saas`: the I4 response carries an external upstream (provider, host, path) for
  external repositories. The gateway validates it and fails closed, as it does for the managed
  mapping.

## Impact

- **web/**:
  - Onboarding and repository creation UI.
  - `workspace_repos` gains `storage_provider = 'external_github' | 'external_gitlab'`, plus
    external identity columns, acknowledgment, guard status and last processed head (new migration).
  - Encrypted storage for GitLab tokens.
  - Push and pull/merge request webhook handlers (`web/lib/github-webhook.ts`, new GitLab handler).
  - Guard worker that posts checks and statuses when the check is on.
  - Collaborator import, pre-approvals keyed by GitHub account ID, joining through "Continue with
    GitHub", and the confirmed directory commit.
  - Reuses the existing bootstrap code (`web/lib/onboarding-bootstrap.ts`, `existingAclProblems`).
  - I4 (`web/lib/internal-api.ts`, `repo-token`).
- **server/**:
  - New `upstream-gitlab` module next to `upstream-github`.
  - `tenant-saas` validates the external mapping.
  - Reference repository: process each new head once, with an ancestry check, and report it to the
    control plane.
  - Sync endpoint, called by the web control plane on push events, that processes and propagates
    a new head.
- **GitHub App:** the customer app needs `checks: write`, read access to collaborators and
  organization members (exact permissions to confirm against GitHub's docs), and push, pull
  request, member and membership webhooks. Customers must let the
  app push to a protected `main` (bypass list) and make the GitFacet check required.
- **GitLab:** a new dependency on the GitLab REST API (commit statuses, push and merge request webhooks, token
  introspection) and Git over HTTPS with project access tokens. Starts with gitlab.com.
- **Docs:** a new ADR-022, an amendment note in ADR-020, a customer setup guide (branch
  protection, bypass, required check).
- **Tests:** E2E scenarios against a local upstream that simulate direct writes, a rewrite and
  invalid rules. Unit tests for the guard and for I4 validation.
