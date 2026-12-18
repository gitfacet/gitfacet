# Design

## Context

See `proposal.md` for why. What already exists and shapes the approach:

- **Direct upstream writes are already supported.** The gateway checks the upstream head on every
  Git request (`reference-repository`, "Head check on every action"). It writes pushes with
  `--force-with-lease=refs/heads/<branch>:X` (`controle-push`, "Conditional write with an explicit
  expected value"). Several `controle-push` scenarios already assume commits arrive directly on
  GitHub. Two-way sync therefore needs no new sync engine: the external repository is simply the
  upstream.
- **Customer-owned GitHub repositories (`byo_github`) existed before managed storage.** The customer
  GitHub App (`GITHUB_APP_*`), installation sync (`web/lib/github-sync.ts`), webhooks
  (`web/lib/github-webhook.ts`) and the bootstrap of permission files
  (`web/lib/onboarding-bootstrap.ts`: `inspectRepoBootstrap`, `existingAclProblems`,
  `planBootstrapFiles`) are still in the code. ADR-020 moved them out of onboarding.
- **The upstream modules only speak GitHub.** `upstream-github` and `upstream-local-git` exist, and
  `tenant-saas` uses the `x-access-token` Basic user. There is no GitLab support.
- **Invalid rules at the head already fail closed.** `acl_store.rs` returns 503 and logs `ALERT`.
  There is no ancestry check on head movement: a rewritten head is loaded like any other head.
- **GitFacet only notices new upstream commits when a request arrives.** `web/` never polls
  upstream (ADR-020 D6), and the old webhook handler only handles installation events.

## Goals / Non-Goals

**Goals:**
- Reuse the `byo_github` path for GitHub, behind a new explicit hosting choice and public route.
- Add GitLab (gitlab.com) as a second upstream provider with the same gateway behaviour.
- Make the trust trade-off visible (acknowledgment, protection status) without blocking adoption.
- Notice every new upstream head promptly, even when nobody uses GitFacet, and process it once.
- Make invalid rules merged upstream and rewritten history visible to admins, without blocking
  anything GitHub or GitLab maintainers chose to do.

**Non-Goals:**
- Switching a repository between managed and external (a later migration change).
- Self-managed GitLab, GitHub Enterprise Server, Bitbucket.
- Serving branches other than the default branch, or relaying pull and merge requests through
  GitFacet.
- Blocking direct pushes on GitHub or GitLab. GitFacet can only report and warn.

## Decisions

### D1. Storage provider values and record shape

Extend `workspace_repos.storage_provider` with `external_github` and `external_gitlab` in migration
`0011_external_repositories.sql`. New columns:
- `external_host`, `external_path`, `external_id`: the numeric GitHub repository ID or GitLab
  project ID, which survives renames.
- `ack_by`, `ack_at` for the acknowledgment.
- `last_processed_head`, `last_processed_at` for deduplication and rewrite detection.
- `guard_enabled` (default off), `guard_state`, plus an encrypted `credential` (GitLab only).

A new table `workspace_github_preapprovals` holds imported people:
- `workspace_id`, `repo_id`, `github_user_id`, `login`, `github_role`;
- `status`: `pending` (not joined), `joined` (linked user, not yet in the directory), `recorded`
  (in `.org/identities.yaml`) or `gone` (no longer a collaborator on GitHub);
- `user_id` once joined.

Legacy `byo_github` rows keep their old `/<workspace>/gh/<owner>/<repo>.git` route. New external
rows use `/<workspace>/<repo_slug>.git`, like managed rows.

*Alternative:* reuse `byo_github` for new GitHub connections. Rejected: `byo_github` rows are created
automatically by installation sync and have no acknowledgment. Mixing them would let installation
sync serve a repository nobody acknowledged.

**Installation sync** MUST NOT create or enable `external_*` rows. Only the explicit connection flow
does.

### D2. Resolving the upstream (I4)

I4 returns `external_upstream {provider, host, path}` plus the token (see the `locataires-saas`
delta).
- **GitHub:** the token is minted exactly as for `byo_github`, scoped to `external_id` with
  `contents: write` and `metadata: read`. `checks: write` is used only by the web guard worker, never
  sent to the gateway.
- **GitLab:** I4 returns the stored project access token, decrypted in `web/` only.

The gateway gains an `upstream-gitlab` module (Basic user `oauth2`). `tenant-saas` keeps an allow
list of `(provider, host)` pairs: `github`/`github.com` and `gitlab`/`gitlab.com`.

*Alternative:* return a full URL. Rejected: a URL is harder to validate strictly, and the gateway
must never connect to a host the control plane did not intend.

### D3. GitLab credential: project access token

GitLab has no equivalent of a GitHub App installation token on gitlab.com for third parties without
an instance-level OAuth app. Choices:
- **Project access token, Maintainer role, `api` + `write_repository` (chosen).** It is
  per-project, revocable, and shows as a bot user in GitLab's audit log.
- **GitLab OAuth on behalf of a user (rejected).** Pushes would carry that user's rights, and the
  connection would break when they leave.
- **Group access token (rejected).** Scope too wide.

On submission, `web/` calls `GET /personal_access_tokens/self` and `GET /projects/:id` to check the
token's kind, project, role, scopes and expiry. Anything else is refused without being stored.
Tokens are encrypted with an application key (`EXTERNAL_CREDENTIALS_KEY`, AES-256-GCM, key ID kept
next to the ciphertext so the key can be rotated).

### D4. The permissions guard runs in `web/`, reusing the push policy rules

The guard needs the same validation as gateway push (`server/crates/acl` `push_policy`), but runs on
pull or merge request events (opened or synchronized) and on each processed default-branch head. Two
options:
- **Port the rules to TypeScript.** Rejected: two implementations of the security rules would
  drift.
- **Expose an internal gateway endpoint (chosen).** `POST /internal/validate-rules` with
  `{repo, base, head, author_identity?}` runs `push_policy` checks for format and authorization on
  the modified permission files only, and returns codes and paths. `web/` publishes the result as a
  GitHub check run or a GitLab commit status.

The guard only runs when `guard_enabled` is on. Turning it on is an optional onboarding step and a
switch in repository Settings.

Mapping authors to identities uses the Better Auth `account` row with `providerId = "github"`:
- the author's GitHub account ID gives the GitFacet user;
- that user's `sub` gives the identity in `.org/identities.yaml`.

Emails and logins are never used: GitHub rarely exposes emails, and a login can be renamed and
reused. With no linked account, the result is neutral and asks an admin to review, never a
success. GitLab authors stay unlinked until a GitLab sign-in exists, so on GitLab the check fails
on format problems and is otherwise neutral.

GitLab limitation: on gitlab.com tiers below Ultimate, an external commit status cannot be made
required for merging. Settings shows this plainly instead of pretending the guard is enforced.

### D5. Push events sync and propagate; requests stay the authority

Two triggers lead to the same processing (D6):

| Trigger | Who starts it | Purpose |
|---|---|---|
| Push event on the default branch (direct push or merge) | `web/` → `POST /internal/sync` | prompt sync and propagation |
| Head check of a Git request | gateway | correctness (unchanged), catches lost events |

- **GitHub:** `push` events come through the GitFacet App's existing webhook URL. No per-repository
  hook is needed.
- **GitLab:** connection creates a project webhook (push and merge request events) with a random
  secret token, stored encrypted. Disconnecting deletes it.
- **`POST /internal/sync`:** authenticated like the other internal endpoints. It runs the
  `facet-engine` "MainRepository synchronization" under the per-repository `fetch_lock`, then the
  V1 fan-out for the new head. The fan-out is the one an accepted gateway push already runs: every
  impacted facet is updated, unaffected facets do no work, and revokes invalidate before
  rebuilding.
- **No queue, no retry:** events are not queued or retried. A lost event costs latency only,
  because the next Git request's head check processes the head.
- **Payload is a hint:** the head in the event payload is never trusted. The gateway reads the
  current upstream head itself, as the `facet-engine` scenario "webhook is stale" requires.

*Alternative:* add a periodic head check to catch lost events on idle repositories. Deferred: the
request-time check already guarantees correctness, and it can be added later on the same endpoint.

### D6. Processing a head once, and reporting it

When the gateway moves its copy to a new head H from the previous processed head P, it:
1. Loads H's rules, as today, and runs the V1 fan-out to impacted facets.
2. Checks ancestry (`git merge-base --is-ancestor P H`) to flag a rewrite.
3. Writes the synchronization log line, with cause `rewrite` when flagged.
4. Calls `POST /api/internal/head-processed {repo, previous: P, head: H, rewrite, rules_valid,
   invalid_file?, reason?, admins?}`. `admins` is the list of repository admins from the last valid
   rules, and is sent only when the rules are invalid.

`web/` deduplicates on `(repo, head)` against `last_processed_head`, then:
- publishes the permissions guard result on H;
- alerts admins once for invalid rules or a rewrite;
- stores H as `last_processed_head`.

I4 returns `last_processed_head`, so a gateway restarted without its disk still detects a rewrite
that happened while it was down.

A rewrite changes nothing in how requests are served: views are recomputed at H and clones get the
forced update described in `vue-filtree`.

*Alternative:* freeze the repository until an admin accepts the rewrite. Rejected: anyone who can
force-push is already, by the acknowledgment, a repository admin with full read access. A freeze
would protect nothing they couldn't do otherwise, and would take GitFacet down for a decision that
belongs to the maintainers.

### D7. Alerts for invalid rules

`acl_store` already logs `ALERT` and returns 503 on invalid rules at the head; that is unchanged.
The `head-processed` report (D6) carries the file, the reason and the admins of the last valid
rules. `web/` emails them once per head and fails the guard check on that commit. Users without
admin rights still get the generic 503 message.

### D8. Branch protection inspection

- **GitHub:** read classic branch protection and rulesets on the default branch, then derive four
  flags: direct push restricted, force push blocked, `GitFacet / permissions` required, and the app
  allowed to push (on the bypass list or not blocked by a pull request requirement).
- **GitLab:** read protected branches (`allowed_to_push`, `allow_force_push`) and merge
  request approval settings.

The inspection runs at connection time, when an admin opens Settings, and daily. It is displayed
only; it never blocks serving.

### D9. Collaborator import keyed by GitHub account ID

GitHub returns no email for other users unless they made it public. So the import can't write
identities directly: an identity needs GitFacet's `iss` and `sub`, which exist only after sign-in.

1. **List:** the import lists collaborators with `affiliation=all`, plus organization members with
   base access. Bots (`type: Bot`) are skipped. Results are cached for the admin's review.
2. **Pre-approve:** confirmed people become `pending` pre-approvals. No email is sent; the admin
   shares the workspace link.
3. **Join:** on "Continue with GitHub", a Better Auth hook matches the GitHub account ID against
   `pending` pre-approvals. It adds the user as a `member` of each matching workspace and sets the
   pre-approval to `joined`. Other sign-in methods never match, even with the same email.
4. **Record:** repository Settings shows "Add N people to the directory". The admin confirms, and
   one commit adds every `joined` person (name derived as in `deriveDirectoryUsername`, `iss`,
   `sub`, email, no grants), written with the conditional write. They move to `recorded`.
5. **Departures:** `member` and `membership` webhooks, plus the list refreshed whenever Settings
   opens, mark people who lost access as `gone`. Settings shows them with a link to remove them.
   Nothing is removed automatically.

*Alternative:* add a `github_id` key to `.org/identities.yaml` so entries exist before sign-in.
Rejected for now: it changes the directory format, the push validation and the gateway's identity
resolution. The batch commit gets the same result with no format change.

*Alternative:* one directory commit per person as they join. Rejected: it adds noise to the
customer's `main`, and admins should see who enters the directory.

## Risks / Trade-offs

- **[An imported collaborator is someone the admin didn't mean to add]** → The import is opt-in,
  people can be deselected, joining gives no grants, and entering the directory needs a second
  confirmation.
- **[A required check that GitFacet stops posting blocks every pull request]** → Turning the check
  off warns when branch protection still requires it.
- **[Direct GitHub or GitLab writers bypass every GitFacet check]** → Acknowledgment at connection,
  a required check where the platform allows it, protection warnings in Settings, alerts for invalid
  rules and rewrites. This is accepted by design.
- **[A guard success is mistaken for enforcement on GitLab below Ultimate]** → Settings states that
  the check is advisory there.
- **[Push through GitFacet refused by branch protection]** → Protection inspection flags it before
  users hit it. The gateway's existing `upstream` refusal code is returned to the user.
- **[A force push silently drops commits pushed through GitFacet]** → GitFacet follows the
  maintainers' rewrite by design. The admin alert names the old and new heads so the lost commits
  can be recovered, and Settings warns when force pushes are allowed.
- **[A lost push event on an idle repository delays alerts until the next Git request]** → Accepted
  for the first version. The pull and merge request guard catches most problems before they merge.
  A periodic check can be added later on the same endpoint.
- **[Fan-out cost on busy external repositories]** → Same bounded V1 fan-out and single-flight as
  gateway pushes. Each push event processes only the latest head, so a burst of direct pushes
  builds once.
- **[GitLab token expiry takes the repository down]** → Email reminders at 14 and 3 days. 503 rather
  than 404 when it happens.
- **[The guard leaks hidden paths to GitFacet notifications]** → The guard's output goes only to
  the external platform, whose readers see every path. GitFacet emails to non-admins never name
  paths.
- **[GitHub rate limits]** → Guard and protection calls reuse the installation mutation queue and
  token cache from ADR-020 D5.

## Migration Plan

1. Ship migration `0011` and code behind `EXTERNAL_REPOSITORIES_ENABLED=0`. Managed onboarding is
   unchanged.
2. Enable GitHub external repositories for internal workspaces, then for everyone.
3. Enable GitLab after the `upstream-gitlab` E2E suite passes against a local GitLab-compatible
   upstream and a real gitlab.com sandbox project.

Rollback: turn the flag off. Existing external rows answer 503 (not 404) until it is turned back
on. No external repository is ever modified by a rollback.
