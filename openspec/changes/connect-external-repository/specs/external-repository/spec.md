# Spec Delta

## Purpose

Lets a workspace serve filtered views of an existing GitHub or GitLab repository that stays the
source of truth, so people with direct access keep their workflow while GitFacet users read and
push through the gateway.

## ADDED Requirements

### Requirement: External repository is the source of truth

For an external repository, the configured default branch of the GitHub or GitLab repository MUST be the only source of truth. GitFacet MUST NOT keep a second authoritative copy, MUST NOT copy it to `gitfacet-repos`, and MUST NOT export it as a backup. Reads and pushes MUST follow `reference-repository` and `controle-push` against that upstream.

#### Scenario: direct commit visible on the next operation

- **GIVEN** an external repository connected to `acme/brain` on GitHub and bob reads `dev/`
- **WHEN** alice pushes a commit on `dev/` directly to GitHub, with no webhook delivered
- **THEN** bob's next `git fetch` through GitFacet receives that commit in his view

#### Scenario: gateway push lands on the external repository

- **GIVEN** carole has `write` on `rh/` and her view is up to date
- **WHEN** she pushes a commit on `rh/` through GitFacet
- **THEN** the commit is written to the external repository's `main` with a conditional write on the head checked for her push
- **AND** people who clone `acme/brain` directly from GitHub see it

#### Scenario: concurrent direct and gateway writes

- **GIVEN** the gateway checked carole's push at X
- **WHEN** a direct GitHub push moves `main` to X' before the gateway writes
- **THEN** carole's push fails with `fetch first` and nothing of it is written, as in `controle-push`

### Requirement: Supported external providers

An external repository MUST be hosted on GitHub (github.com) or GitLab (gitlab.com). Any other host, including self-managed GitLab and GitHub Enterprise Server, MUST be refused at connection with a message naming the supported hosts.

#### Scenario: self-managed host refused

- **WHEN** an owner enters `https://gitlab.acme.internal/brain/brain`
- **THEN** the connection is refused before any credential is stored, with a message that only github.com and gitlab.com are supported

### Requirement: Upstream credentials scoped to one repository

GitHub access MUST go through the customer's GitFacet GitHub App installation, with tokens minted for the single connected repository (`contents: write`, `checks: write`, `metadata: read`). GitLab access MUST use a project access token for the single project, role Maintainer, scopes `api` and `write_repository`. Credentials MUST be stored encrypted and never returned to a browser, logged, or sent anywhere except the gateway.

#### Scenario: GitLab token for a wider scope refused

- **WHEN** an owner submits a GitLab personal or group access token
- **THEN** the connection is refused with a message asking for a project access token of that project
- **AND** the submitted token is not stored

#### Scenario: GitLab token close to expiry

- **GIVEN** a connected GitLab token expiring in 14 days
- **WHEN** a workspace admin opens Settings
- **THEN** Settings shows the expiry date and how to replace the token
- **AND** workspace owners receive one email at 14 days and one at 3 days before expiry

#### Scenario: token revoked upstream

- **WHEN** the upstream refuses the stored credential
- **THEN** Git operations answer HTTP 503 with the generic unavailable message, never 401 or 404
- **AND** Settings shows the connection as broken, with the step to repair it

### Requirement: Direct-access acknowledgment

Before an external repository is served, a workspace owner MUST explicitly acknowledge that anyone with direct access to it can read every file and its whole history, and anyone who can push to its default branch can change `.org/` and `.permissions`. The acknowledgment, its author and its time MUST be recorded. Without it, the repository MUST NOT be served.

#### Scenario: connection without acknowledgment

- **GIVEN** an owner selected `acme/brain` but did not tick the acknowledgment
- **WHEN** they try to finish the connection
- **THEN** the connection is not completed and Git operations on `acme/<repo_slug>` answer as for an unknown repository

#### Scenario: acknowledgment recorded

- **WHEN** an owner acknowledges and finishes the connection
- **THEN** the repository record keeps who acknowledged and when, and Settings shows it

### Requirement: Bootstrap of permission files on an external repository

When the external default branch lacks `.org/identities.yaml` or a root `.permissions`, connection MUST propose a bootstrap commit that adds only those files, and write it with a conditional write on the inspected head. Until valid permission files are at the head, the repository MUST NOT be served. Existing invalid files MUST be listed and never overwritten.

#### Scenario: repository without permission files

- **GIVEN** `acme/brain` has no `.org/` and no `.permissions`
- **WHEN** the owner confirms the proposed bootstrap
- **THEN** one commit adds `.org/identities.yaml` and a root `.permissions` that makes the owner a repository admin, on top of the inspected head
- **AND** no other path is changed

#### Scenario: head moved during bootstrap

- **GIVEN** the bootstrap was proposed at head X
- **WHEN** a direct push moves `main` to X' before the write
- **THEN** nothing is written and the owner is shown the new inspection at X'

#### Scenario: existing invalid permission files

- **GIVEN** `acme/brain` contains a `dev/.permissions` with broken YAML
- **WHEN** the owner starts the connection
- **THEN** the inspection lists `dev/.permissions` and its reason, proposes no change to it, and the connection cannot finish until a commit on the external repository fixes it

### Requirement: Sync and propagation when main receives a commit

When a commit lands on the external default branch, by a direct push or by merging a pull or merge request, GitFacet SHALL receive the provider's push event, fetch the new head and propagate it: update every impacted facet (`facet-engine`, V1 fan-out) so readers get it without waiting for projection. The request-time head check (`reference-repository`) MUST remain the authority.

#### Scenario: pull request merged on GitHub

- **GIVEN** bob reads `dev/` and his clone is up to date
- **WHEN** a pull request changing `dev/api.md` is merged into `main` on GitHub
- **THEN** within 30 seconds GitFacet has fetched the merge commit and updated the facets of every identity that reads `dev/`
- **AND** bob's next `git fetch` receives the change with no projection work at request time

#### Scenario: direct push on GitLab

- **WHEN** someone pushes a commit on `rh/` directly to `main` on GitLab
- **THEN** GitFacet fetches it and updates only the facets that read `rh/`; facets that don't read `rh/` do no projection work

#### Scenario: permission change merged upstream

- **WHEN** a merged commit removes julien's read right on `rh/`
- **THEN** propagation invalidates julien's facet before rebuilding it, as for a revoke written through GitFacet, and his next fetch no longer contains `rh/`

#### Scenario: event lost or late

- **GIVEN** the push event for new head X' is never delivered
- **WHEN** alice runs `git fetch` through GitFacet
- **THEN** her request's head check finds X', processes and propagates it, and serves her at X'

#### Scenario: forged event

- **WHEN** a push event arrives with an invalid signature or secret
- **THEN** it is refused with 401 and nothing is fetched or propagated

#### Scenario: event for another branch

- **WHEN** a push event reports a branch other than the default branch
- **THEN** nothing is fetched or propagated

### Requirement: Processing a new upstream head once

Each new head of the external default branch SHALL be processed exactly once, whatever the trigger (push event or Git request): fetch the missing objects, load its rules, write the synchronization log line (`reference-repository`), detect invalid rules and rewrites, propagate it to impacted facets, and publish the permissions guard result for that commit. Concurrent triggers MUST share one processing.

#### Scenario: event and request for the same head

- **GIVEN** a push event and alice's `git fetch` both see new head X'
- **WHEN** both trigger processing
- **THEN** the upstream is fetched once, each impacted facet is built once, one synchronization line is logged, and at most one alert is sent for X'

#### Scenario: duplicated event

- **WHEN** GitHub redelivers a push event for a head already processed
- **THEN** nothing is fetched, built, alerted or published again

#### Scenario: several commits pushed at once

- **WHEN** a direct push moves `main` from X to X3 through X1 and X2
- **THEN** only X3 is processed and propagated as the new head, and the guard result is published on X3

#### Scenario: idle repository after a lost event

- **GIVEN** a broken `dev/.permissions` is merged and its push event is lost
- **WHEN** no Git request reaches GitFacet for two days
- **THEN** admins are alerted at the first request, which also gets HTTP 503

### Requirement: Permissions check is opt-in

The `GitFacet / permissions` check MUST be off until a workspace admin turns it on, either as an optional onboarding step or later in the repository's Settings. While it is off, GitFacet MUST NOT post any check or commit status on the external repository. Turning it off MUST stop new results without deleting past ones.

#### Scenario: skipped at onboarding

- **GIVEN** the owner skipped the optional permissions-check step during onboarding
- **WHEN** a pull request changing `dev/.permissions` is opened on GitHub
- **THEN** GitFacet posts no check on it, and repository Settings shows the check as off with a button to turn it on

#### Scenario: turned on later in Settings

- **GIVEN** the check is off
- **WHEN** a workspace admin turns it on in repository Settings
- **THEN** the next pull request opened or updated, and the next processed head of `main`, receive a `GitFacet / permissions` result
- **AND** Settings links to the GitHub or GitLab page where the check can be made required, and shows whether it is

#### Scenario: turned off

- **WHEN** a workspace admin turns the check off
- **THEN** GitFacet stops posting results, and Settings warns if branch protection still requires the check, since pull requests would then wait for it forever

### Requirement: Permissions guard on the external repository

When the permissions check is on, for every pull request or merge request targeting the default branch, and every new default-branch head it processes, GitFacet SHALL report `GitFacet / permissions`. It validates the permission files of the head commit, with the authorization rules of `controle-push` for authors linked to an identity (requirement "Pull request authors identified by linked accounts"). It MUST NOT post anything else.

#### Scenario: pull request with broken permission file

- **WHEN** a pull request targeting `main` modifies `dev/.permissions` with invalid YAML
- **THEN** the `GitFacet / permissions` check fails with the `format` reason for `dev/.permissions`

#### Scenario: pull request widening access by a non-admin author

- **GIVEN** julien maps to an identity that is not `admin` on `rh/`
- **WHEN** his pull request adds `"@all": read` to `rh/.permissions`
- **THEN** the check fails with the `unauthorized` reason for `rh/.permissions`

#### Scenario: author with no mapped identity

- **WHEN** a pull request changing `.permissions` is opened by an account linked to no identity in `.org/identities.yaml`
- **THEN** the check reports a neutral result requiring review by a repository admin, never success

#### Scenario: guard check output without hidden paths

- **WHEN** the check fails on a path under a closed folder
- **THEN** the check's output names the path, since it is published to readers of the external repository who already see every path
- **AND** no GitFacet notification sent to identities without read access on that path names it

### Requirement: Pull request authors identified by linked accounts

The permissions check SHALL identify a pull request author only by a GitHub account ID linked to a GitFacet user (through "Continue with GitHub" or account linking) whose identity is in `.org/identities.yaml`. It MUST NOT match on email or login. GitLab authors SHALL be treated as unlinked until GitFacet offers GitLab sign-in.

#### Scenario: linked GitHub author

- **GIVEN** julien signed in to GitFacet with GitHub account ID 4242, and `.org/identities.yaml` has his identity
- **WHEN** account 4242 opens a pull request changing `rh/.permissions`
- **THEN** the check evaluates the change with julien's rights at the pull request's base

#### Scenario: same email, different account

- **GIVEN** a GitHub account shares julien's public email but is not linked to his GitFacet user
- **WHEN** it opens a pull request changing `.permissions`
- **THEN** the check reports the neutral "needs admin review" result

#### Scenario: GitLab author

- **WHEN** a merge request on GitLab changes `.permissions`
- **THEN** format problems fail the check, and otherwise the result is neutral "needs admin review"

### Requirement: Optional import of GitHub collaborators

A workspace admin MAY import the people who can access a connected GitHub repository, as an optional onboarding step or later in repository Settings. GitFacet SHALL list its collaborators (direct, through teams, and organization members with access) with their GitHub account ID, login and role, skip bots, and let the admin deselect people. Nothing is imported unless the admin confirms.

#### Scenario: skipped at onboarding

- **GIVEN** the owner skipped the import step
- **WHEN** a workspace admin opens repository Settings later
- **THEN** Settings offers the same import, listing the current collaborators

#### Scenario: admin imports collaborators

- **GIVEN** `acme-inc/brain` has 14 human collaborators and 2 bots
- **WHEN** the admin confirms the import with one person deselected
- **THEN** 13 people are pre-approved for the workspace, keyed by GitHub account ID, and the 2 bots are not listed
- **AND** no email is sent, and Settings gives the workspace link to share

#### Scenario: GitLab repository

- **GIVEN** an external GitLab repository
- **WHEN** an admin looks for the import
- **THEN** it is not offered, and members join by invitation as for a managed repository

### Requirement: Pre-approved members join with GitHub sign-in

A pre-approved person SHALL join the workspace when they sign in with "Continue with GitHub" and their GitHub account ID matches, without an invitation, as a `member` with no grants. Signing in with another method MUST NOT match a pre-approval, even with the same email.

#### Scenario: collaborator signs in with GitHub

- **GIVEN** GitHub account 4242 is pre-approved for workspace `acme`
- **WHEN** its owner opens the workspace link and continues with GitHub
- **THEN** they become a `member` of `acme`, their GitHub account is linked, and they see the neutral "no read permissions yet" state until an admin grants folders

#### Scenario: same person signs in by email code

- **WHEN** the same person signs in with an email code instead
- **THEN** they are not added to `acme`, and the sign-in page suggests continuing with GitHub

### Requirement: Joined members recorded in the directory in one commit

People who joined through a pre-approval SHALL be added to `.org/identities.yaml` only by a commit a repository admin confirms, adding every pending person at once with their `iss`, `sub` and email and no grants. The commit MUST use the conditional write on the checked head. Until then they are workspace members without an identity and are served nothing.

#### Scenario: admin records joined members

- **GIVEN** 9 imported people have joined since the last directory update
- **WHEN** a repository admin confirms "Add 9 people to the directory"
- **THEN** one commit on the external `main` adds 9 identities and changes no other file

#### Scenario: head moved before the commit

- **WHEN** a direct push moves `main` before the directory commit is written
- **THEN** nothing is written and the admin is shown the list again, checked against the new head

### Requirement: Collaborators who lose GitHub access are flagged

When a pre-approved or joined person no longer has access to the connected GitHub repository, GitFacet SHALL show it to workspace admins in Settings. It MUST NOT remove their membership, identity or grants by itself.

#### Scenario: collaborator removed on GitHub

- **GIVEN** julien joined through the import and holds `read` on `dev/`
- **WHEN** he is removed from `acme-inc/brain` on GitHub
- **THEN** Settings flags julien as "no longer on GitHub", with a link to remove him, and his GitFacet access is unchanged until an admin acts

### Requirement: Branch protection status visible to admins

GitFacet SHALL inspect the external default branch's protection and show in Settings whether: direct pushes are restricted, force pushes are blocked, the `GitFacet / permissions` check is required, and GitFacet may push. Missing protection MUST be shown as a warning and MUST NOT block serving.

#### Scenario: check not required

- **GIVEN** the permissions check is on and GitHub branch protection on `main` does not require `GitFacet / permissions`
- **WHEN** a workspace admin opens Settings
- **THEN** Settings warns that permission changes can merge unchecked and links the setup guide

#### Scenario: GitFacet not allowed to push

- **GIVEN** a ruleset requires pull requests on `main` and the GitFacet app is not on its bypass list
- **WHEN** a workspace admin opens Settings
- **THEN** Settings shows that pushes through GitFacet will be refused upstream, before any user hits it

### Requirement: Alert on invalid rules at the external head

When the external head carries invalid permission files, service MUST stop with HTTP 503 as in `format-permissions`. GitFacet MUST also alert the repository admins of the last valid permissions state once per offending head, naming the commit, file and reason, and, when the permissions check is on, SHALL fail it on that commit.

#### Scenario: broken file merged on GitHub

- **GIVEN** a pull request merges a broken `dev/.permissions` into `main` at commit B
- **WHEN** the next head check sees B
- **THEN** every Git operation answers 503, repository admins receive one alert naming B, `dev/.permissions` and the reason
- **AND** service resumes without intervention when a later commit fixes the file

### Requirement: Rewritten external history is served and reported

If a new head does not descend from the last processed head, GitFacet MUST serve it like any other head: views are recomputed and existing clones receive a forced update (`vue-filtree`). Rewrites are the external repository maintainers' responsibility. GitFacet SHALL alert repository admins once per rewrite with the previous and new heads, and log it with the cause `rewrite`.

#### Scenario: force push on GitHub

- **GIVEN** GitFacet last processed head X
- **WHEN** someone force-pushes `main` to Y, which does not descend from X
- **THEN** the next Git request is served at Y without any refusal
- **AND** repository admins receive one alert naming X and Y, and the synchronization log records the cause `rewrite`

#### Scenario: GitFacet users after a rewrite

- **GIVEN** bob's clone was served at X
- **WHEN** he runs `git fetch` after the rewrite to Y
- **THEN** `origin/main` shows a forced update and the realignment commands of `vue-filtree` apply

#### Scenario: protection against rewrites is shown, not enforced

- **GIVEN** force pushes to `main` are allowed by GitHub branch protection
- **WHEN** a workspace admin opens Settings
- **THEN** Settings warns that history can be rewritten upstream and that GitFacet will follow it

### Requirement: Disconnecting an external repository

A workspace owner MAY disconnect an external repository. Disconnecting MUST stop serving it at once, delete its stored credentials and webhook, and purge the gateway's copy. It MUST NOT change or delete anything on the external repository.

#### Scenario: owner disconnects

- **WHEN** an owner disconnects `acme/brain`
- **THEN** Git operations on `acme/<repo_slug>` answer as for an unknown repository
- **AND** the GitHub or GitLab repository, its history and its branches are unchanged
