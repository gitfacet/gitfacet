# PostgreSQL backup and restore runbook

This runbook covers the GitFacet SaaS PostgreSQL logical backups, encrypted off-Railway copies, and restoration verification. The encrypted object and its manifest are uploaded to the configured S3-compatible bucket. The plaintext dump is deleted with the temporary working directory.

## Targets and objectives

| Environment | Backup source | Off-site prefix | RPO target | RTO target |
|---|---|---|---:|---:|
| staging | Railway `postgres` volume and logical dump | `postgres-backups/staging/` | 24 hours | 2 hours |
| production | Railway `postgres` volume and logical dump | `postgres-backups/prod/` | 24 hours | 4 hours |
| `gitfacet-tfstate` | Railway `postgres` volume native backup | N/A | 24 hours | 4 hours |

The scheduled GitHub workflow runs daily at 03:00 UTC for both `staging` and `production` when the repository variable `PG_BACKUP_ENABLED=true` is set (matching `PROD_INFRA_ENABLED` and `SAAS_CD_ENABLED`, because GitHub evaluates job-level `if:` before attaching the Environment). A manual dispatch targets either `staging` or `production` and can skip the restore verification only when an operator has a documented reason.

The jobs run on the self-hosted machine named by `GITFACET_CD_RUNNER`, then `GITFACET_CI_RUNNER`, without a GitHub-hosted fallback. Pull-request code runs on the same machine; [Security boundaries](../ci.md#security-boundaries) records why this is accepted. That machine must be on: GitHub cancels a job that no runner has taken within 24 hours, and that day then has no off-site backup.

## One-time Railway native backup toggle

Railway native volume backups are a separate safety net. Enable them manually for the `postgres` volume in each of these Railway projects and environments:

1. `gitfacet-saas` / `staging`
2. `gitfacet-saas-prod` / `production`
3. `gitfacet-tfstate` / its production environment

In the Railway dashboard, open the project and environment, select the `postgres` service, open the `postgres-volume` volume, choose **Backups**, and enable the automated schedule. Record the schedule and the first successful backup in the change log.

Check the read-only status from a machine with the Railway token. The command never changes the provider:

```bash
export RAILWAY_API_TOKEN='…'
bash infra/scripts/railway-pg-backup-status.sh --project gitfacet-saas --environment staging
bash infra/scripts/railway-pg-backup-status.sh --project gitfacet-saas-prod --environment production
bash infra/scripts/railway-pg-backup-status.sh --project gitfacet-tfstate --environment production
```

If the script exits non-zero, follow the exact dashboard instruction it prints. Do not treat an enabled off-site export as a replacement for the native volume backup.

## Cloudflare R2 and secret storage

Create a private R2 bucket dedicated to PostgreSQL backups. Create a scoped API token with object read, write, list, and delete permissions only for that bucket. Keep these secrets in each GitHub Environment (`staging` and `production`):

- `BACKUP_DATABASE_URL`: PostgreSQL connection string pointing at Railway's **public TCP proxy endpoint** with `?sslmode=require` (the scheduled GitHub Actions jobs run outside Railway's private network where `DATABASE_URL` lives, and existing deployment workflows do not store a database URL in GitHub secrets)
- `BACKUP_S3_ENDPOINT`: Cloudflare R2 account endpoint (`https://<account-id>.r2.cloudflarestorage.com`)
- `BACKUP_S3_BUCKET`: private backup bucket name
- `S3_ACCESS_KEY_ID` and `S3_SECRET_ACCESS_KEY`: bucket-scoped R2 credentials (`BACKUP_S3_*` / `S3_*` take precedence over any `AWS_*` variables in operator shells)

Generate a high-entropy `BACKUP_ENCRYPTION_KEY`. Store the same value in both places below:

- the GitHub Environment secret `BACKUP_ENCRYPTION_KEY`
- an offline password manager entry with the environment and rotation date

The shell wrappers (`pg-backup.sh` and `pg-restore.sh`) read `BACKUP_ENCRYPTION_KEY` from the environment; the underlying `pg-backup-crypto.py` helper also accepts `--key-file` pointing at a mode-0600 file. The key is never accepted as a command-line argument and must never be printed. Set the repository variable `PG_BACKUP_ENABLED=true` only after the database URL, bucket, token, and key have been tested in staging.

## Staging restore drill

Run the complete drill before enabling production exports or after changing the encryption key, R2 token, PostgreSQL image, or restore tooling:

```bash
bash infra/tests/test-pg-backup-restore.sh
```

For a real staging verification, dispatch **PostgreSQL backup and restore drill** with `environment=staging` and `verify_restore=true`. Confirm the workflow uploaded both the `.pgbak` object and JSON manifest, then inspect the restore step for `schema_migrations` and the core table counts. Keep the workflow run URL and manifest digest with the operational record.

A local operator can restore a selected object into a disposable database without modifying Railway:

```bash
export DATABASE_URL='postgresql://…/gitfacet_restored'
export BACKUP_ENCRYPTION_KEY='…'
export BACKUP_S3_ENDPOINT='https://<account-id>.r2.cloudflarestorage.com'
export BACKUP_S3_BUCKET='gitfacet-postgres-backups'
export S3_ACCESS_KEY_ID='…'
export S3_SECRET_ACCESS_KEY='…'
bash infra/scripts/pg-restore.sh --from-s3 --latest --env-name staging
```

The restore command authenticates the tag before invoking OpenSSL. It refuses a populated target unless `--yes-overwrite-target` and a matching `--expected-db` are supplied, and an overwrite also requires `--clean --if-exists`.

## Production disaster recovery

1. Declare the incident and record the UTC start time. Freeze deploys and writes if the database is still reachable.
2. Identify the latest verified `.pgbak` object and its manifest. Check the ciphertext SHA-256 and the environment label. If the latest object fails authentication, use the previous verified object.
3. Provision a new Railway PostgreSQL service or an approved recovery database. Restrict access to the recovery operators and set `DATABASE_URL` to that database. Never put the production URL in a command argument or log.
4. Restore the selected object into the empty database:

   ```bash
   export DATABASE_URL='postgresql://…/gitfacet_restored'
   export BACKUP_ENCRYPTION_KEY='…'
   export BACKUP_S3_ENDPOINT='https://<account-id>.r2.cloudflarestorage.com'
   export BACKUP_S3_BUCKET='gitfacet-postgres-backups'
   export S3_ACCESS_KEY_ID='…'
   export S3_SECRET_ACCESS_KEY='…'
   bash infra/scripts/pg-restore.sh --from-s3 --key 'postgres-backups/prod/<timestamp>.pgbak' --env-name prod
   ```

5. Prefer restoring into a new empty recovery database (Steps 3–4). If reusing a populated target is unavoidable, stop and verify the database name before using the explicit overwrite guard (`pg-restore.sh` runs `DROP SCHEMA IF EXISTS public CASCADE; CREATE SCHEMA public;` before restoring so tables added by post-backup migrations are cleared cleanly and Step 6's `migrate.mjs` can re-apply them idempotently). With the encryption and S3 variables exported from Step 4, point `DATABASE_URL` at the target database (`gitfacet` here) so it matches `--expected-db`:

   ```bash
   export DATABASE_URL='postgresql://…/gitfacet'
   bash infra/scripts/pg-restore.sh --from-s3 --key 'postgres-backups/prod/<timestamp>.pgbak' \
     --env-name prod --yes-overwrite-target --expected-db gitfacet --clean --if-exists
   ```

6. Run the migrations against the restored database and require `database up to date`:

   ```bash
   (cd web && node db/migrate.mjs)
   ```

7. Deploy or point the web service at the recovered database through the normal CI deployment path. Verify `/api/health` returns HTTP 200 with `{"ok":true}`, then exercise sign-in and a read-only workspace request.
8. Record the source object key, manifest digest, restore duration, migration result, health response, and the final UTC recovery time. Re-enable scheduled exports and native Railway backups after the incident review.

The RPO is the interval since the last successful encrypted export. The RTO includes recovery database provisioning, object download, restore, migrations, and health checks. Escalate when either target is at risk.
