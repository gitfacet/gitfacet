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
