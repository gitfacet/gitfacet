#!/usr/bin/env bash
# Postgres migration harness for web/ (criterion C-4):
# 1. starts a disposable Postgres container in Docker;
# 2. runs node db/migrate.mjs twice: the second pass applies nothing;
# 3. verifies github_installations, github_webhook_deliveries, workspace_service_accounts, and added columns;
# 4. verifies E6 and service-account tenant-binding constraints (reserved slug, ".." segment, machine_id);
# 5. verifies that modifying an applied migration file fails the runner.
set -euo pipefail

WEB="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$WEB"
PG_IMAGE="${PG_IMAGE:-postgres:17-alpine@sha256:cc4e2396139bef278ab10859a6c70354cdf388d845381a01ca0aadce12f104c0}"
NAME="gitfacet-mig-test-$$"
PASS="test-only-$$"
TMP="$(mktemp -d)"

cleanup() {
  docker rm -f "$NAME" >/dev/null 2>&1 || true
  rm -rf "$TMP"
}
trap cleanup EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }

[ -d node_modules/pg ] || npm ci --no-audit --no-fund >/dev/null

docker run -d --name "$NAME" -e POSTGRES_PASSWORD="$PASS" -e POSTGRES_DB=gitfacet -p 127.0.0.1::5432 "$PG_IMAGE" >/dev/null
PORT="$(docker port "$NAME" 5432/tcp | head -1 | sed 's/.*://')"
# Poll TCP on 127.0.0.1 with an actual query so temporary initdb socket startup never triggers a false ready/restart race.
pg_ready=0
for _ in $(seq 1 90); do
  if docker exec "$NAME" psql -h 127.0.0.1 -U postgres -d gitfacet -c 'SELECT 1' >/dev/null 2>&1; then
    pg_ready=1
    break
  fi
  [ "$(docker inspect -f '{{.State.Running}}' "$NAME" 2>/dev/null || echo false)" = "true" ] || break
  sleep 1
done
if [ "$pg_ready" != "1" ]; then
  # The container is removed on exit: show why it is not answering first.
  docker inspect -f 'container: {{.State.Status}}, exit code {{.State.ExitCode}}, OOM killed {{.State.OOMKilled}}' "$NAME" >&2 || true
  docker logs --tail 50 "$NAME" >&2 || true
  fail "Postgres did not start"
fi
export DATABASE_URL="postgresql://postgres:${PASS}@127.0.0.1:${PORT}/gitfacet"

psql_q() { docker exec "$NAME" psql -U postgres -d gitfacet -tAc "$1"; }

echo "== 1st pass"
node db/migrate.mjs | tee "$TMP/run1.log"
grep -q "migration applied: 0001_workspaces" "$TMP/run1.log" || fail "0001 not applied"
grep -q "migration applied: 0002_github_installations" "$TMP/run1.log" || fail "0002 not applied"
grep -q "migration applied: 0003_service_accounts" "$TMP/run1.log" || fail "0003 not applied"
grep -q "migration applied: 0004_client_credentials" "$TMP/run1.log" || fail "0004 not applied"
grep -q "migration applied: 0005_better_auth" "$TMP/run1.log" || fail "0005 not applied"
grep -q "migration applied: 0006_workspace_enrollments" "$TMP/run1.log" || fail "0006 not applied"
grep -q "migration applied: 0007_managed_github_storage" "$TMP/run1.log" || fail "0007 not applied"
grep -q "migration applied: 0008_byo_migration_provenance" "$TMP/run1.log" || fail "0008 not applied"

echo "== 2nd pass (nothing to apply)"
node db/migrate.mjs | tee "$TMP/run2.log"
grep -q "migration applied" "$TMP/run2.log" && fail "second pass applied something"
grep -q "database up to date" "$TMP/run2.log" || fail "second pass did not report database up to date"
[ "$(psql_q 'SELECT count(*) FROM schema_migrations')" = "8" ] || fail "schema_migrations must contain 8 rows"

echo "== Schema"
for t in github_installations github_webhook_deliveries workspace_service_accounts workspace_service_account_secrets schema_migrations user session organization member invitation jwks oauthClient workspace_enrollments; do
  [ "$(psql_q "SELECT to_regclass('public.\"$t\"') IS NOT NULL")" = "t" ] || fail "table $t missing"
done
for c in github_repo_id default_branch private enabled updated_at storage_provider repo_slug storage_org storage_installation_id storage_repo_name storage_repo_id migrated_from_github_repo_id provisioning_state provisioning_error; do
  [ "$(psql_q "SELECT count(*) FROM information_schema.columns WHERE table_name='workspace_repos' AND column_name='$c'")" = "1" ] \
    || fail "column workspace_repos.$c missing"
done
[ "$(psql_q "SELECT count(*) FROM information_schema.columns WHERE table_name='workspaces' AND column_name='updated_at'")" = "1" ] \
  || fail "column workspaces.updated_at missing"

echo "== E6 constraints"
# Each workspace belongs to a Better Auth organization (0005_better_auth.sql).
for o in org_ok org_bad org_other; do
  psql_q "INSERT INTO organization (id, name, slug, \"createdAt\") VALUES ('$o', '$o', '$o', now())" >/dev/null
done
if psql_q "INSERT INTO workspaces (org_id, slug, name) VALUES ('org_missing', 'missing', 'Missing')" >/dev/null 2>&1; then
  fail "workspace without an organization was accepted"
fi
psql_q "INSERT INTO workspaces (org_id, slug, name) VALUES ('org_ok', 'acme', 'Acme')" >/dev/null
if psql_q "INSERT INTO workspaces (org_id, slug, name) VALUES ('org_bad', 'api', 'Api')" >/dev/null 2>&1; then
  fail "reserved slug was accepted"
fi
WS="$(psql_q "SELECT id FROM workspaces WHERE slug='acme'")"
for bad in 'acme/..' 'acme/.hidden' 'acme/docs.git'; do
  if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo) VALUES ('$WS', '$bad')" >/dev/null 2>&1; then
    fail "repository name $bad was accepted"
  fi
done
psql_q "INSERT INTO workspace_repos (workspace_id, github_repo) VALUES ('$WS', 'acme/docs')" >/dev/null
REPO_ID="$(psql_q "SELECT id FROM workspace_repos WHERE github_repo='acme/docs'")"
# Managed rows are opaque, private, lowercase, and provisioned before they become ready.
psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrs', 'workspace', 'managed_github', 'gitfacet-repos', 77, 'r-0123456789abcdefghjkmnpqrs', 'provisioning', true, false)" >/dev/null
MANAGED_ID="$(psql_q "SELECT id FROM workspace_repos WHERE repo_slug='workspace'")"
psql_q "UPDATE workspace_repos SET storage_repo_id=88, github_repo_id=88, provisioning_state='ready', enabled=true WHERE id='$MANAGED_ID'" >/dev/null
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/not-opaque', 'badname', 'managed_github', 'gitfacet-repos', 78, 'not-opaque', 'provisioning', true, false)" >/dev/null 2>&1; then fail "non-opaque storage repository name was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrs', 'settings', 'managed_github', 'gitfacet-repos', 79, 'r-0123456789abcdefghjkmnpqrs', 'provisioning', true, false)" >/dev/null 2>&1; then fail "reserved managed slug was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrt', 'private-false', 'managed_github', 'gitfacet-repos', 80, 'r-0123456789abcdefghjkmnpqrt', 'provisioning', false, true)" >/dev/null 2>&1; then fail "managed public row was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrv', 'null-ready', 'managed_github', 'gitfacet-repos', 81, 'r-0123456789abcdefghjkmnpqrv', 'ready', true, true)" >/dev/null 2>&1; then fail "ready managed row without storage id was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrw', 'workspace', 'managed_github', 'gitfacet-repos', 82, 'r-0123456789abcdefghjkmnpqrw', 'provisioning', true, false)" >/dev/null 2>&1; then fail "duplicate managed slug was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, github_repo_id, storage_provider, migrated_from_github_repo_id) VALUES ('$WS', 'acme/byo-migrated', 555, 'byo_github', 555)" >/dev/null 2>&1; then fail "migrated_from_github_repo_id on byo_github row was accepted"; fi
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled, migrated_from_github_repo_id) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrx', 'migrated-zero', 'managed_github', 'gitfacet-repos', 77, 'r-0123456789abcdefghjkmnpqrx', 'provisioning', true, false, 0)" >/dev/null 2>&1; then fail "non-positive migrated_from_github_repo_id was accepted"; fi
psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, github_repo_id, storage_provider) VALUES ('$WS', 'acme/byo-promote', 555, 'byo_github')" >/dev/null
PROMO_ID="$(psql_q "SELECT id FROM workspace_repos WHERE github_repo='acme/byo-promote'")"
psql_q "UPDATE workspace_repos SET storage_provider='managed_github', github_app_installation_id=NULL, private=true, repo_slug='byo-promote', storage_org='gitfacet-repos', storage_installation_id=77, storage_repo_name='r-0123456789abcdefghjkmnpqry', storage_repo_id=556, migrated_from_github_repo_id=COALESCE(migrated_from_github_repo_id, CASE WHEN github_repo_id > 0 THEN github_repo_id ELSE NULL END), github_repo='gitfacet-repos/r-0123456789abcdefghjkmnpqry', github_repo_id=556, provisioning_state='ready', provisioning_error=NULL WHERE id='$PROMO_ID' AND storage_provider='byo_github'" >/dev/null
[ "$(psql_q "SELECT migrated_from_github_repo_id FROM workspace_repos WHERE id='$PROMO_ID'")" = "555" ] || fail "promotion did not preserve migrated_from_github_repo_id"
if psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, repo_slug, storage_provider, storage_org, storage_installation_id, storage_repo_name, provisioning_state, private, enabled, migrated_from_github_repo_id) VALUES ('$WS', 'gitfacet-repos/r-0123456789abcdefghjkmnpqrz', 'dup-provenance', 'managed_github', 'gitfacet-repos', 77, 'r-0123456789abcdefghjkmnpqrz', 'provisioning', true, false, 555)" >/dev/null 2>&1; then fail "duplicate migrated_from_github_repo_id was accepted"; fi
psql_q "INSERT INTO workspace_repos (workspace_id, github_repo, github_app_installation_id, github_repo_id, default_branch, private, enabled, storage_provider, provisioning_state) SELECT '$WS'::uuid, 'acme/byo-promote', NULL, 555::bigint, 'main', true, true, 'byo_github', 'ready' WHERE NOT EXISTS (SELECT 1 FROM workspace_repos WHERE migrated_from_github_repo_id = 555::bigint)" >/dev/null
[ "$(psql_q "SELECT count(*) FROM workspace_repos WHERE github_repo_id=555")" = "0" ] || fail "resurrected migrated BYO row on insert"
psql_q "INSERT INTO workspaces (org_id, slug, name) VALUES ('org_other', 'other', 'Other')" >/dev/null
WS_OTHER="$(psql_q "SELECT id FROM workspaces WHERE slug='other'")"
if psql_q "INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id) VALUES ('user_bad', '$WS', '$REPO_ID')" >/dev/null 2>&1; then
  fail "invalid machine_id was accepted"
fi
if psql_q "INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id) VALUES ('mch_cross123', '$WS_OTHER', '$REPO_ID')" >/dev/null 2>&1; then
  fail "cross-tenant service account binding was accepted"
fi
psql_q "INSERT INTO workspace_service_accounts (machine_id, workspace_id, repo_id) VALUES ('mch_test123', '$WS', '$REPO_ID')" >/dev/null

echo "== Migration modified after apply"
cp db/migrations/*.sql "$TMP/"
printf '\n-- modified after apply\n' >> "$TMP/0002_github_installations.sql"
if GITFACET_MIGRATIONS_DIR="$TMP" node db/migrate.mjs >"$TMP/run3.log" 2>&1; then
  cat "$TMP/run3.log"
  fail "runner should have failed"
fi
grep -q "modified after being applied" "$TMP/run3.log" || { cat "$TMP/run3.log"; fail "unexpected error message"; }
grep -q "$PASS" "$TMP/run3.log" && fail "password appears in output"

echo "== Startup skip"
GITFACET_MIGRATE_ON_START=0 DATABASE_URL='' node db/migrate.mjs --on-start | grep -q "skipped" || fail "GITFACET_MIGRATE_ON_START=0 ignored"

echo "OK: idempotent migrations, complete schema, E6 constraints active, checksum verified"
