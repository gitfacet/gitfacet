# `gfct` — GitFacet CLI

OIDC login to a GitFacet gateway and scoped `git` credential configuration, similar to `gh auth login`.

## Installation

### Homebrew (macOS & Linux)

```bash
brew install gitfacet/tap/gfct
```

### Without Homebrew (Linux / CI)

```bash
curl -fsSL https://gitfacet.com/install.sh | sh
```

### Building from source

```bash
cargo install --path cli        # installs the `gfct` binary
```

## Quick start

```bash
gfct auth login --url https://git.acme.test
gfct clone https://git.acme.test/acme/brain.git
```

## Git safety during clone and sync

Use the gateway URL directly. By default, `gfct clone` and `gfct sync` disable
Git hooks, fsmonitor, HTTP redirects and the `ext` and `file` transports.
An explicit local path or `file://` clone uses Git's `user` policy, so a
recursive clone still refuses file submodules. The defaults apply only to
Git commands run by `gfct`. After checkout, `gfct setup` can still install
the pre-rebase guard for ordinary Git use.

For a trusted exception, put `-c key=value` pairs first after `--` in
`gfct clone`. Git also saves these options in the new repository. Sync
reapplies its own defaults.

```bash
gfct clone https://git.acme.test/acme/brain.git -- -c http.followRedirects=initial
```

Clone disables external clean, smudge and process filters visible in Git
configuration before cloning. LFS files may remain pointers. Git still applies
built-in attributes such as `eol=lf`. Clone runs no external diff and leaves
`diff.external` unchanged. Credential helpers, configuration activated only
in the new checkout, and filters used by later syncs remain trusted.

## `gfct pr`

Run these commands from a GitFacet clone with a signed-in user profile. The
CLI uses the repository origin and leaves the working tree unchanged. Publish
the source branch first. The default target is the repository's default branch.

```bash
gfct pr create --source docs --title "Update handbook"
gfct pr list --search handbook --state open
gfct pr view 1
gfct pr diff 1
gfct pr checks 1
# Copy the revision UUID from the view or diff you reviewed.
gfct pr comment 1 --revision "$REV" --body "Looks good"
gfct pr comment 1 --revision "$REV" --body "Clarify this" --path guide.md --side new --line 8
gfct pr review 1 --revision "$REV" --opinion approve
gfct pr merge 1 --revision "$REV" --strategy rebase
# Drafts, reviewers and edits
gfct pr create --source docs --title "Update handbook" --draft
gfct pr ready 1            # add --undo to convert back to a draft
gfct pr edit 1 --title "Update the handbook" --description "Adds onboarding"
gfct pr reviewer add 1 bob@example.com   # rm withdraws the request
gfct pr merge 1 --revision "$REV" --strategy squash --delete-branch
# To close a different request without merging it
gfct pr close 2 --revision "$OTHER_REV"
```

Use `--json` on any command for the API result or an `error` object with
a nonzero exit status. Use `--before` with the list cursor to continue.
Other review opinions are `comment` and `request_changes`. Merge strategies
are `squash`, `rebase` and `merge`. A PR can span different readers while a
single combined commit may be refused. After an interrupted merge, check
`gfct pr view` before any further action. A pending attempt blocks retries.
See [native pull requests](../docs/pull-requests.md) for visibility and recovery.

## `gfct sync [--current|--all] [--autostash|--no-autostash] [--non-interactive] [--json] [--purge-local]`

Use a clean, full GitFacet clone and stop other Git writers while sync runs.
Sync auto-stashes staged, unstaged and untracked changes by default and restores
them after a verified run. Use `--no-autostash` to refuse dirty work. Sync never
pushes, creates a remote branch or configures an upstream.

```bash
gfct sync                    # All local branches (default)
gfct sync --all              # Compatible alias for the default
gfct sync --current          # Current branch only
gfct sync --current --json   # Foundation 1 single-branch JSON contract
```

With `gfct` on your PATH, `git sync` forwards all options to `gfct sync` in
repositories with a remote on your signed-in gateway. Run `gfct auth login`
again after upgrading to install the alias. Signing out of the last profile
on that gateway removes the managed alias.

**Tracked branches.** Sync fetches the configured branch at `origin`, even if
the local name differs. It checks replay eligibility with the current profile
and verifies the replay in a detached worktree. Commit IDs can change and
signatures can be lost. Originals stay under `refs/gitfacet/backup/`.

**New files and renames.** Sync can replay ordinary additions, including new
subdirectories, and checks both sides of a rename together. The gateway uses
the nearest visible directory for a new path. A successful replay is local.
Push still checks the full policy and any upstream collisions. A missing
source, an occupied destination, or a declined replay check (including on
older gateways) preserves the whole series for review. Run
`gfct quarantine list` to see why.

**Local-only branches.** With no upstream configured, sync fetches the default
branch identified by `origin/HEAD` (falling back to `origin/main`). It finds
the latest unique fork using the new tip, the tracking reflog and up to 200
verified transitions in `gitfacet/rewrites.json` in the common Git directory.
Only the linear series after that fork is eligible for replay. For example,
after a rewrite of `main`, `gfct sync` on an unpublished `feat/local` can
replay its edits on the new `origin/main` while keeping the branch local.
An unrelated history, ambiguous fork or local merge stops with
`base_unknown` (exit 5). Inspect the history before rebuilding manually.

**All branches.** One repository lock covers the whole run. After resuming
any interrupted sync, the default tracked branch goes first, then other
tracked branches and finally local-only branches, alphabetically within
each group. The current checkout stays on its branch. Sync uses temporary
detached worktrees for other branches and updates each verified branch only
if its original tip and fetched tracking ref still match. A clean linked worktree
is updated in place. A missing, dirty or active linked checkout reports
`skipped_worktree` (exit 2). Use `git worktree list` and
run `gfct sync` there. Other branches can still succeed. An unresolved
recovery journal stops the run to protect the original commits.

### Automation and recovery

`--current --json` returns the Foundation 1 single result object with its `action`.
Default `--json` and `--all --json` return `version` 1, `mode` "all", `status`, `exit`,
`purge` and a `branches` array. Each branch reports its name in `branch`,
its `kind` (`tracked`, `local_only` or `unsupported`), `status`, `exit`,
`transition`, `old_remote`, `new_remote`, `replayed`, `quarantine_ref` and
`action`. For a local-only branch, `old_remote` is the proven fork point.
Exit 0 means all branches succeeded. Otherwise the highest numeric exit
wins. Inspect each branch before retrying. Only exit 7 permits a bounded
retry after backoff.

On exit 4, the original branch stays intact. Inspect
`git log <old_remote>..<quarantine_ref>` and `git show <oid>`, then run
`git branch private-review <quarantine_ref>`. Rebuild reviewed changes on the
new tip. Never push recovery refs or mirror the repository.
On exit 6, check your sign-in and access. A deleted, hidden or suspended
upstream leaves the checkout and tracking ref intact. Sync never recreates it.
On exit 8, preserve the checkout and inspect `gfct-sync/journal.json` in the
common Git directory along with `refs/gitfacet/sync/` before manual recovery.

**Use `--purge-local` only with exclusive access.** In all mode, any failed,
skipped or quarantined branch skips cleanup for the whole run. Purge releases
verified completed backups, expires unreachable reflog entries only on `HEAD`,
synchronized local branches and their origin tracking refs, then runs
`git gc --prune=now`. It preserves `refs/stash` and unrelated reflogs. Linked worktrees,
shared object stores and quarantines prevent cleanup. Exit 9 leaves the
alignment in place. Even a completed purge cannot guarantee erasure from
other refs, stashes, packs, clones, snapshots or backups.

When a purge is refused because quarantine records remain, use `gfct quarantine list`,
review with `gfct quarantine show <id>`, then remove only a reviewed record with
`gfct quarantine drop <id>`. Local erasure remains cooperative and best effort.

## Operational commands

- `gfct clone <url> [directory]` clones a repository and installs the pre-rebase guard.
- `gfct setup [--force]` installs or repairs the managed pre-rebase guard.
- `gfct status [--remote] [--json]` reports local state without network access unless `--remote` is given.
- `gfct tag list [--json]` lists the tags of `origin` that you can see, with their commit. It contacts the gateway and changes nothing locally.
- `gfct quarantine list|show <id>|drop <id>` reviews and removes quarantine metadata without deleting user branches.

## `gfct validate [PATH]`

Validate permission files before pushing. Use `--read-compat` for the gateway's backwards-compatible read format and `--json` for machine-readable output.

## `gfct auth login --url <gateway>`

1. **Discovery (RFC 9728):** `GET <gateway>/.well-known/oauth-protected-resource` returns the OIDC issuer (`authorization_servers`) and the CLI OAuth client (`gitfacet_cli_client_id`, gateway env var `OIDC_CLI_CLIENT_ID`). If the gateway does not advertise them: pass `--issuer` and `--oidc-client-id`.
2. **Sign-in:** authorization code + PKCE (S256), `state`, and `nonce` in the browser (`$BROWSER` if set; `--no-browser` to print the URL only). Loopback callback on `http://127.0.0.1:<port>/callback` (`--callback-port`, ephemeral by default). Scopes: `openid email profile offline_access`; for Google, `openid email` + `access_type=offline`.
3. **Storage:** identity token and refresh token stored in `~/.config/gitfacet/hosts.json` (mode `0600`, dir `0700`; override with `$GF_CONFIG_DIR` or `$XDG_CONFIG_HOME`), keyed strictly by origin `https://host[:port]`.
4. **`git` config** (unless `--skip-git-config`): in `~/.gitconfig`, for that origin only:
   ```gitconfig
   [credential "https://git.acme.test"]
       helper =
       helper = !'/path/to/gfct' auth git-credential
   [includeIf "hasconfig:remote.*.url:https://git.acme.test/**"]
       path = /path/to/.config/gitfacet/git/https-git.acme.test-<hash>.gitconfig
   ```
   The first empty `helper =` line clears inherited helpers (keychain, etc.), just like `gh`. Tokens are never written to git config.

   The managed file in `~/.config/gitfacet/git/<sanitized-origin>-<hash>.gitconfig` (mode `0600`, dir `0700`; honoring `$GF_CONFIG_DIR` or `$XDG_CONFIG_HOME`) enables `pull.rebase = true`, `rebase.autoStash = true` and `alias.sync = !gfct sync` strictly for repositories whose remote URL starts with `<origin>/` (via Git's `hasconfig:remote.*.url` condition, Git 2.36+). Repositories on other hosts (such as GitHub) are unaffected.

`--url` also accepts a bare hostname (`git.acme.test`, implicit HTTPS) or a repository URL (path ignored). Plain `http` is accepted only on loopback (`localhost`, `127.0.0.1`).

When a repository is copied from `gitfacet.com`, pass the gateway origin shown by the web page to `gfct`, such as `https://git.gitfacet.com`. The web URL redirects Git's initial `info/refs` request, while `gfct` discovery and credentials are intentionally bound to the gateway origin and do not follow web redirects.

### Service accounts and CI (client credentials, Git and `gfct` only)

Autonomous service accounts use Git and `gfct` for clone, fetch and push. The MCP connector does not issue or accept service-account tokens in V1.

When `gfct auth login` finds a service account's client ID and secret, it signs in as that account with no browser: the client ID from `--client-id`, else `GITFACET_CLIENT_ID`; the secret from `--client-secret`, else `GITFACET_CLIENT_SECRET`. With neither, it signs in through the browser; with only one, it fails. Create the client ID and secrets in the web app, under **Settings → Team → Identities → Client secrets**, or with [`gfct service-account secret create`](#webhooks-audit-log-and-service-account-secrets).

```bash
# CI: GITFACET_CLIENT_SECRET comes from the CI's secret store
export GITFACET_CLIENT_ID=gfc_…
gfct auth login --url https://git.gitfacet.com
git clone https://git.gitfacet.com/acme/brain.git
```

- The token endpoint comes from the gateway's discovery document (`gitfacet_token_endpoint`). Each exchange returns a machine token valid at most one hour.
- The credential helper exchanges again when the token has under two minutes left, so long jobs keep working.
- Removing the service account from the repository directory revokes it at the next gateway request. Revoking or deleting the database client secret deletes its database row, and each token exchange queries the current database store, so future exchanges fail. A JWT already accepted by the stateless gateway remains valid until its one-hour expiry unless the directory entry is removed.
- A secret read from `GITFACET_CLIENT_SECRET` is never written to disk: renewal reads the variable again. A secret passed with `--client-secret` is kept in `hosts.json` (0600) so renewal works, with a warning that the command line can leak through shell history and process lists. `gfct auth logout` removes it.
- `gfct auth whoami` shows `mode: client_credentials` and the client ID.

The OIDC client overrides used to be `--client-id` and `--client-secret`; they are now `--oidc-client-id` and `--oidc-client-secret`.

### Device authorization

Use `--device` when the gateway's issuer supports RFC 8628 device authorization, for example on a workstation without a usable loopback browser callback.

```bash
gfct auth login --url https://git.acme.test --device
```

`gfct` prints a short user code and verification URL, then polls the issuer until the browser sign-in is complete. The optional `verification_uri_complete` is opened when available. `--no-browser` prints the instructions without launching a browser. If an ephemeral loopback callback cannot be bound, `gfct` automatically uses device authorization when the issuer advertises it.

## Without a browser: sign up, workspaces, invitations and enrollments

These commands manage a GitFacet web app from a terminal. They work on a server
without a browser, using a 6-digit code sent by email.

```bash
# First time: anyone can create an account
gfct auth signup --url https://git.gitfacet.com --email ada@acme.test --name "Ada Lovelace"
# Later
gfct auth login --otp --url https://git.gitfacet.com --email ada@acme.test
```

`--url` takes the gateway or the web address. From a script, pass the code on
standard input with `--code-stdin`, and `--yes` to accept a gateway you have not
signed in to before.

**Your first workspace needs an approval.** During the beta, a GitFacet admin
approves each new account before it can create a workspace, and emails you when
yours is ready. Joining a team that invited you needs no approval.

**What a code sign-in gives.** One hour of access to the commands below, and no
Git access. `gfct auth whoami` shows it as `mode: email_code`. For Git, run
`gfct auth login`, with `--device` if there is no browser on the machine. After
that sign-in, the commands below renew their access by themselves, so no code is
needed.

```bash
gfct workspace list
gfct workspace check-handle acme
gfct workspace create --name "Acme" --slug acme      # once your account is approved
gfct workspace update acme --name "Acme Inc." --new-slug acme-inc

gfct invitation list                                 # invitations sent to your email
gfct invitation accept <id>
gfct invitation reject <id>

# Platform admins only; anyone else gets "not found"
gfct admin pending                                   # accounts waiting for approval
gfct admin enrollment create --email ada@acme.test   # approve one: it may create a workspace
gfct admin enrollment list
gfct admin enrollment create --email bob@acme.test --note "Pilot"   # --no-email: only print the link
gfct admin enrollment resend <id>
gfct admin enrollment revoke <id>
gfct admin workspace list
```

Someone who signed up by code and belongs to no workspace yet can only create
one or answer invitations. `gfct workspace create` and `gfct invitation accept`
then give full access at once, for a new hour, with no new sign-in. Someone who
joins from the web app instead signs in again.

These commands, and those of the next three sections, accept:

- `--json`: the API's answer, or an object with `error` and `message` and a nonzero exit status.
- `--url`: which sign-in to use, when you have several.
- `--profile` (else `GF_PROFILE`): which profile to act as.
- `--api-url` (else `GF_API_URL`): the web address, when the gateway does not lead to it.

Tokens are kept in `hosts.json` (0600), never printed, and only sent to the web
address they were made for, over HTTPS (plain HTTP on loopback only). Redirects
are refused. Service accounts cannot use these commands.

## Members and repositories of a workspace

These commands use the same sign-in and the same options as the ones above.
Name the workspace with `--workspace` (`-w`), or once with `GF_WORKSPACE`.

```bash
export GF_WORKSPACE=acme

gfct member list                                     # members, then pending invitations
gfct member invite bob@acme.test tim@acme.test       # --role admin, --no-notify: send no email
gfct member revoke-invite <invitation-id>
gfct member set-role <user-id> --role admin          # or member
gfct member remove <user-id>

gfct repo list
gfct repo create handbook                            # hosted by GitFacet
gfct repo update <repo-id> --disable                 # closed to Git and the reader; --enable opens it
```

Any member can list. Everything else takes a workspace admin. Nobody can change
their own role or remove themselves, and the owner can be neither demoted nor
removed. `gfct repo create` can be repeated: it answers the existing repository,
and finishes a creation that failed halfway. `--default-branch <branch>` asks for
a branch name, but the storage may impose its own; the command then says which
branch it got.

`gfct repo protection` sets the [merge rules](../docs/pull-requests.md#merge-rules)
of one repository. `set` changes the settings you give and keeps the others.

```bash
gfct repo protection get <repo-id>
gfct repo protection set <repo-id> --enabled --required-approvals 2 --required-checks test,lint
gfct repo protection set <repo-id> --protected-paths 'deploy/**,.org/**' --require-green-ci=false
gfct repo protection set <repo-id> --required-checks ''                # an empty list clears it
gfct repo protection reset <repo-id>                                   # forget every setting

# Copy the rules of one repository to another
gfct repo protection get <repo-id> --json | gfct repo protection set <other-repo-id> --from-json -
```

| Option of `set` | Setting |
| --- | --- |
| `--enabled` | Turns the rules on. Nothing is enforced without it. |
| `--required-approvals <0-5>` | Approvals every pull request needs. |
| `--require-resolved-threads` | Every inline discussion must be resolved. |
| `--required-checks <names>` | Checks that must pass on every pull request. |
| `--protected-paths <patterns>` | Paths covered by the next two rules. |
| `--require-third-party-approval` | A change to them needs the approval of someone else. |
| `--require-green-ci` | A change to them needs every check to pass. |
| `--require-pr` | Refuses direct pushes to the default branch. Saved, but not enforced yet. |
| `--from-json <file>` | Reads settings from a file, or from standard input with `-`. The other options win over it. |

The options without a value also take `=false`.

## `gfct runner`: self-hosted runner pools

Workspace admins manage [self-hosted runners](../docs/self-hosted-runners.md) from
a terminal, with the same sign-in and options as the commands above. Name the
workspace with `--workspace` (`-w`), or once with `GF_WORKSPACE`.

```bash
export GF_WORKSPACE=acme

gfct runner pool list
gfct runner pool create --name gpu --label gpu --label linux   # prints a registration token
gfct runner pool get <pool-id>
gfct runner pool update <pool-id> --label gpu                  # replaces all the labels
gfct runner pool delete <pool-id>                              # disables the pool

gfct runner token create <pool-id>                             # a token for one more runner
gfct runner list <pool-id>
gfct runner revoke <pool-id> <runner-id>
```

- Without `--label`, a new pool gets its own name as its label.
- `pool update --encryption-public-key` deletes the secrets stored for the
  previous key. Deposit them again.
- `pool delete` revokes the pool's runners, cancels its waiting jobs and deletes
  its secrets.

**Registration tokens are shown only once.** Each one registers one runner and
expires after an hour. `gfct` does not save it. `pool create` and `token create`
print the token alone on standard output and everything else on standard error,
so a script can hand it to `gfct-runner` without showing it:

```bash
# On the machine that will run the jobs
GFCT_RUNNER_TOKEN="$(gfct runner token create <pool-id>)" \
  gfct-runner register --url https://gitfacet.com --name "$(hostname)"
gfct-runner run
```

`gfct` does not need to be on that machine: create the token elsewhere and pass
it in `GFCT_RUNNER_TOKEN`. For a machine destroyed after one job, use a token that
only registers single-use runners:

```bash
GFCT_RUNNER_TOKEN="$(gfct runner token create <pool-id> --ephemeral-only)" \
  gfct-runner register --url https://gitfacet.com --name "$(hostname)" --ephemeral
gfct-runner run --executor sandbox-shell
```

To create a pool, keep its id and register its first runner in one script, use
`--json`. The variable then holds the token, so do not print it:

```bash
# Several runners share this key to read the pool's secrets
KEY="$(gfct-runner keygen-encryption --out pool.key)"
CREATED="$(gfct runner pool create --name gpu --encryption-public-key "$KEY" --json)"
POOL_ID="$(jq -r .pool.id <<<"$CREATED")"
GFCT_RUNNER_TOKEN="$(jq -r .registration_token <<<"$CREATED")" \
  gfct-runner register --url https://gitfacet.com --name builder-1 --encryption-key-file pool.key
unset CREATED
```

Whoever has `pool.key` can read the pool's secrets. See
[one encryption key per pool](../docs/self-hosted-runners.md#one-encryption-key-per-pool)
for where to keep it and when to delete it.

## Webhooks, audit log and service-account secrets

These commands work inside one workspace: pass its handle with `--workspace`
(`-w`), or set `GF_WORKSPACE`. They use the same sign-in and options as the
commands above.

```bash
export GF_WORKSPACE=acme

# Webhooks (workspace admins)
gfct webhook create --target-url https://hooks.acme.test/gitfacet \
  --as-identity agent-ci --event push --event pull_request   # prints the signing secret, once
gfct webhook list
gfct webhook get <webhook-id>
gfct webhook update <webhook-id> --event push,ci_run --disable
gfct webhook update <webhook-id> --clear-repo --enable
gfct webhook test <webhook-id>
gfct webhook deliveries <webhook-id>
gfct webhook redeliver <webhook-id> <delivery-id>
gfct webhook delete <webhook-id>

# Audit log (workspace admins)
gfct audit-log list --action webhook.created --from 2026-01-01 --to 2026-01-31
gfct audit-log list --limit 5000 --csv > audit.csv

# Client secrets of a service account (its owner, or an admin of the repository)
gfct service-account secret create --repo-id <repo-id> agent-ci --name github-actions   # printed once
gfct service-account secret list --repo-id <repo-id> agent-ci
gfct service-account secret revoke --repo-id <repo-id> agent-ci <secret-id>
```

- **`--target-url` is where a webhook delivers.** `--url` always means the GitFacet server.
- **Events** are `push`, `branch`, `pull_request`, `ci_run` and `permissions`.
- **`--as-identity`** names the service account whose read access limits what a webhook sends.
  `--repo-id` limits it to one repository; without it, a webhook covers the whole workspace.
- **Secrets are shown once**, on creation. With `--json` they are in the `secret` field, so keep
  that output out of CI logs.
- **Next page:** pass the printed cursor with `--cursor`. With `--csv` it goes to standard error,
  so the file holds only the events.
- **"Not found"** also means that you do not belong to the workspace, or may not manage that
  service account.

## Current identity and sign-out

`whoami` reads the local `hosts.json` store without contacting the gateway. It reports the identity, issuer, OAuth client, token status, expiry, relative time, and refresh-token presence for every stored origin. Use `--url` to select one origin and `--json` for automation.

```bash
gfct auth whoami
gfct auth whoami --url https://git.acme.test --json
```

Sign out from the active profile on one origin (`--url <gateway>`), a named profile (`--profile <name>`), every profile on one origin (`--url <gateway> --all`), or every origin (`--all`). Logout is idempotent and removes the global git credential helper, the domain-scoped `includeIf` entry, and the managed `.gitconfig` file under `<config_dir>/git/` once no profiles remain for an origin, unless `--skip-git-config` is supplied.

```bash
gfct auth logout --url https://git.acme.test
gfct auth logout --url https://git.acme.test --all
gfct auth logout --all
```

## Credential Helper (`gfct auth git-credential`, invoked by git)

- `get`: returns the token only if protocol, host, and port exactly match a stored gateway; refreshes automatically if expiring within 2 minutes. Without a valid refresh token, prints nothing to stdout and prompts to re-run `gfct auth login`.
- `erase` (after HTTP `401`): clears the rejected identity token. `git` does not call `erase` on `503`, preserving the token during outages.

## OAuth Client Configuration at the Provider

Register a **public** client (no confidential secret), with PKCE enabled, loopback redirect URI `http://127.0.0.1/callback` (any port), and refresh enabled. Its client ID must appear in the gateway's `OIDC_AUDIENCES` (or `OIDC_CLI_CLIENT_ID`), as the identity token carries `aud = client_id`. For Google desktop clients, the non-confidential client secret can be published via `OIDC_CLI_CLIENT_SECRET` or passed with `--oidc-client-secret`.

## Multiple profiles per gateway

A gateway can hold several named profiles while keeping one active profile for normal Git operations. Use `--profile` during login to choose a stable name. Without it, `gfct` uses the sanitized email claim truncated to 64 characters, or `default` when no email is available.

```bash
gfct auth login --url https://git.acme.test --profile work
gfct auth login --url https://git.acme.test --profile personal
gfct auth switch --url https://git.acme.test --profile work
gfct auth switch --url https://git.acme.test --user personal
```

With exactly two profiles, `gfct auth switch --url ...` toggles between them. With three or more profiles, pass `--profile` in non-interactive jobs, or select from the numbered prompt in a terminal. `--user` is an alias for `--profile`.

`whoami` and its `status` alias show every gateway profile and mark the active one. Add `--profile` to filter the report and `--json` for automation.

```bash
gfct auth whoami
GF_PROFILE=personal git clone https://git.acme.test/acme/brain.git
gfct auth status --url https://git.acme.test --json
```

The `GF_PROFILE` environment variable selects one profile for a credential-helper invocation. An unknown value fails closed and emits no credentials. When it is unset, the gateway's active profile is used.

Logout can remove one profile, the active profile, every profile for one gateway, or every gateway. Removing a profile while sibling profiles remain on the same origin keeps the origin's git credential helper and domain-scoped `includeIf` config intact; removing the final profile cleans both up unless `--skip-git-config` is supplied.

```bash
gfct auth logout --url https://git.acme.test --profile personal
gfct auth logout --url https://git.acme.test --all
gfct auth logout --all
```
# `gfct secret`

CI secret values are sealed locally with a GitHub Actions sealed box. GitFacet receives only the
ciphertext. A human administrator can list declarations, deposit a value, or remove a value.

```text
gfct secret list --dir app/prod [--json]
gfct secret set --dir app/prod DEPLOY_TOKEN --value-stdin
gfct secret rm --dir app/prod DEPLOY_TOKEN
```

Without `--value-stdin`, `secret set` reads an interactive non-echoing prompt. Secret values are
never command-line arguments or log output.
