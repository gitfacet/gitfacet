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
# Probe over TCP, never the Unix socket: the image's entrypoint first runs a temporary server
# (socket only) to create the database, stops it, then starts the real one. A socket probe can
# succeed on the temporary server and the next one land in the restart gap (seen on the slower
# self-hosted runners). Only the final server listens on TCP.
ready() { docker exec "$NAME" pg_isready -h 127.0.0.1 -U postgres -d gitfacet; }
for _ in $(seq 1 60); do
  ready >/dev/null 2>&1 && break
  sleep 1
done
if ! ready >/dev/null; then
  # The container is removed on exit: show why it is not answering first.
  docker inspect -f 'container: {{.State.Status}}, exit code {{.State.ExitCode}}, OOM killed {{.State.OOMKilled}}' "$NAME" >&2 || true
  docker logs --tail 50 "$NAME" >&2 || true
  fail "Postgres did not start"
fi
# Then wait for an actual query, over TCP too.
for _ in $(seq 1 30); do
  docker exec "$NAME" psql -h 127.0.0.1 -U postgres -d gitfacet -c 'SELECT 1' >/dev/null 2>&1 && break
  sleep 1
done
export DATABASE_URL="postgresql://postgres:${PASS}@127.0.0.1:${PORT}/gitfacet"

psql_q() { docker exec "$NAME" psql -U postgres -d gitfacet -tAc "$1"; }

echo "== 1st pass"
node db/migrate.mjs | tee "$TMP/run1.log"
grep -q "migration applied: 0001_workspaces" "$TMP/run1.log" || fail "0001 not applied"
grep -q "migration applied: 0002_github_installations" "$TMP/run1.log" || fail "0002 not applied"
grep -q "migration applied: 0003_service_accounts" "$TMP/run1.log" || fail "0003 not applied"
grep -q "migration applied: 0004_client_credentials" "$TMP/run1.log" || fail "0004 not applied"
grep -q "migration applied: 0005_better_auth" "$TMP/run1.log" || fail "0005 not applied"

echo "== 2nd pass (nothing to apply)"
node db/migrate.mjs | tee "$TMP/run2.log"
grep -q "migration applied" "$TMP/run2.log" && fail "second pass applied something"
grep -q "database up to date" "$TMP/run2.log" || fail "second pass did not report database up to date"
[ "$(psql_q 'SELECT count(*) FROM schema_migrations')" = "5" ] || fail "schema_migrations must contain 5 rows"

echo "== Schema"
for t in github_installations github_webhook_deliveries workspace_service_accounts workspace_service_account_secrets schema_migrations user session organization member invitation jwks oauthClient; do
  [ "$(psql_q "SELECT to_regclass('public.\"$t\"') IS NOT NULL")" = "t" ] || fail "table $t missing"
done
for c in github_repo_id default_branch private enabled updated_at; do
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
