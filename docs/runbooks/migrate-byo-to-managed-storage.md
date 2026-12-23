# Migrating BYO GitHub repositories to GitFacet Storage

This operator migration replaces a customer-provided GitHub repository (`byo_github`) with an opaque private repository hosted in a GitFacet Storage shard (`managed_github`). The `workspace_repos` row is promoted in place so existing `workspace_service_accounts` and their secrets keep referencing the same `repo_id`.

## Prerequisites

- Node.js matching `web/package.json` (`>=24`).
- Database migrations through `0008_byo_migration_provenance.sql` applied (`node db/migrate.mjs`).
- `DATABASE_URL` targeting the GitFacet Postgres database.
- `GITHUB_APP_ID` and `GITHUB_APP_PRIVATE_KEY` to read existing BYO repositories.
- `GITHUB_STORAGE_APP_ID`, `GITHUB_STORAGE_APP_PRIVATE_KEY`, and shard configuration via `GITHUB_STORAGE_POOL` (or `GITHUB_STORAGE_ORG` + `GITHUB_STORAGE_INSTALLATION_ID`).
- Active BYO installations for the repositories being migrated (`status = 'active'`).
- Optional `GITACL_GATEWAY_INTERNAL_URL` and `INTERNAL_API_SECRET` to purge cached BYO replica entries on the gateway after promotion.
- Optional `GITHUB_API_URL` and `GITHUB_WEB_URL` when targeting GitHub Enterprise Server or a local test harness.

## Preview (`--dry-run`)

Run from `web/`. Dry-run mode is the default and performs zero GitHub or database writes:

```sh
node scripts/migrate-byo-to-managed.mjs --dry-run
node scripts/migrate-byo-to-managed.mjs --dry-run --workspace acme --repo owner/name --json
```

Each candidate reports its proposed `repo_slug`, target shard, preserved `serviceAccountCount`, and any `conflict` or `skip` reason. Resolve slug collisions or reserved names using `--repo-slug <slug>`, which requires the filter to match a single repository.

## Apply (`--apply`)

```sh
node scripts/migrate-byo-to-managed.mjs --apply
node scripts/migrate-byo-to-managed.mjs --apply --workspace acme --repo owner/name --repo-slug docs
```

For each eligible repository, the tool:

1. Reads the BYO source `default_branch` head SHA using an installation read token.
2. Provisions a new private `r-<ULID>` repository in the selected shard via `gitfacet-storage`.
3. Mirrors the `default_branch` history in a mode-`0700` temporary bare repository (passing credentials only via `http.extraHeader` env config, never in URLs or command arguments), then verifies that both target and source heads match (retrying concurrent source moves).
4. Atomically promotes the `workspace_repos` row in place—recording `migrated_from_github_repo_id` so subsequent BYO installation syncs skip the migrated repository instead of resurrecting a duplicate `byo_github` row—and dispatches a best-effort gateway cache purge for the legacy BYO replica path.

If any step fails before the database promotion commits, the script cleans up the newly created orphan `r-<ULID>` repository on GitHub and leaves Postgres untouched. Post-promotion purge failures never roll back or delete the promoted repository.

## Verify

Re-run `--dry-run`; completed migrations leave zero `byo_github` candidates for that scope even if a legacy BYO installation sync runs afterward. Confirm in the database or dashboard that the repository is private, `provisioning_state` is `ready`, `migrated_from_github_repo_id` is populated when a BYO `github_repo_id` existed, and existing service accounts remain attached.

## Client clone URL cutover

Clients switch from the legacy BYO replica URL to the managed repository URL:

```text
/<workspace>/gh/<owner>/<repo>.git
-> /<workspace>/<repo_slug>.git
```

## Enable an outbound backup of main

Workspace admins can set up a backup themselves, for any managed repository, to a **new empty
private** GitHub repository: workspace page → settings icon next to the repository. The admin must
be able to read every path of `main`. The worker checks that again before each copy and pauses with
`access` when it is no longer true. The check covers the current tree: the copied history can still
hold files that were deleted, or restricted, earlier. A destination is never served by GitFacet,
even after the backup is stopped.
Pushing files under `.github/workflows/` needs the GitHub App's `Workflows` permission.

The operator procedure below is for a migrated repository and its existing GitHub original.

Migration alone never enables export. Confirm that the workspace owner authorizes **every reader
of the original private GitHub repository** to see all files and history, including restricted
paths, deleted files, `.org/`, and `.permissions`. Check GitHub access, organization policies,
Actions and other integrations before enabling delivery. Keep writers off the destination.
The backup copies Git objects reachable from `main`. Other refs, LFS object storage, submodule
contents stored elsewhere, GitHub issues and the GitFacet database are outside its scope.

Apply migration `0009_github_backups.sql` through the usual deployment. Keep the original GitHub
App installation active with Contents write access to the private target. Finish migrating
**all** repositories served by that installation first. Both repositories must use `main`.
From `web/`, use the workspace slug, managed repo slug, installation ID, lowercase destination
and original numeric repository ID. The first command checks database eligibility and rolls back.
The second reserves the installation for backups and queues this pair. Repeat per approved pair.

```sh
node scripts/configure-github-backup.mjs acme docs 123 acme/docs 555
node scripts/configure-github-backup.mjs acme docs 123 acme/docs 555 --apply
```

The production web worker verifies GitHub identity, owner and private visibility on each run.
It checks again two minutes after success, with up to 30 seconds of idle polling delay plus
queue and transfer time. Consecutive commits can travel together. The worker does not need
a push webhook. It retries failures after ten minutes. A terminated worker releases its job by
lease expiry after five minutes. No backup failure blocks the managed write.

Check **Workspace Settings → GitHub backups** for the last verified time and any error. **Check
again** schedules a retry, at most once per 30 seconds. On divergence, preserve both histories
and investigate out of band. Never merge from the backup or force-reset it automatically.
For missing access, verify the installation, branch protection, workflow permissions and
destination visibility. Detaching the installation stops future copies for that installation.
It deletes neither managed repositories nor files already exported to GitHub. Revoke GitHub
access as well to interrupt an in-flight write.

### Verify a recovery point

For a recovery audit, use the operator database connection to compare the last verified
commit with the private destination's `refs/heads/main` and the current managed head.
A subsequent failure preserves this last known recovery point. A null SHA means no copy
has ever been verified. A newer managed commit may still be queued.

```sql
SELECT r.repo_slug, b.last_sha, b.last_success_at, b.last_checked_at, b.last_error
FROM github_backups b
JOIN workspace_repos r ON r.id = b.repo_id
JOIN workspaces w ON w.id = b.workspace_id
WHERE w.slug = 'acme' AND r.repo_slug = 'docs';
```
