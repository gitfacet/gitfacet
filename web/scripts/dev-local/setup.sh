#!/usr/bin/env bash
# Local development without Railway or GitHub: a Postgres of its own (Homebrew `initdb`/`pg_ctl`),
# a fake GitHub API, and a seeded workspace. Safe to rerun: it rebuilds the database each time.
# State lives in web/.dev-local/ (gitignored). See README.md next to this script.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WEB=$(cd "$HERE/../.." && pwd)
STATE="$WEB/.dev-local"
# The Postgres port: DEV_PG_PORT, else the one an earlier run picked, else 15433.
PG_PORT=${DEV_PG_PORT:-$(sed -n 's/^DEV_PG_PORT=//p' "$STATE/dev.env" 2>/dev/null || true)}
PG_PORT=${PG_PORT:-15433}
GH_PORT=${FAKE_GITHUB_PORT:-18090}
APP=${DEV_APP_URL:-http://localhost:3100}
DB=gitfacet_local

for tool in initdb pg_ctl psql openssl node; do
  command -v "$tool" >/dev/null || { echo "missing: $tool (brew install postgresql, node, openssl)" >&2; exit 1; }
done
mkdir -p "$STATE"

# Whether something already listens on a local port.
port_busy() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }

# Postgres, listening on 127.0.0.1 only, trust auth (local disposable data). No Unix socket
# (`-k ''`): its path, inside a worktree, can pass the 103-byte limit of macOS; everything uses TCP.
if [ ! -d "$STATE/pg" ]; then
  LC_ALL=C initdb -D "$STATE/pg" -U postgres --auth=trust --locale=C --encoding=UTF8 >/dev/null
fi
if pg_ctl -D "$STATE/pg" status >/dev/null 2>&1; then
  # Already running: keep its port (the fourth line of postmaster.pid).
  PG_PORT=$(sed -n 4p "$STATE/pg/postmaster.pid")
else
  if [ -z "${DEV_PG_PORT:-}" ]; then
    # Another checkout's local Postgres may hold the port: take the next free one.
    while port_busy "$PG_PORT"; do PG_PORT=$((PG_PORT + 1)); done
  fi
  LC_ALL=C pg_ctl -D "$STATE/pg" -o "-p $PG_PORT -h 127.0.0.1 -k ''" -l "$STATE/postgres.log" -w start >/dev/null
fi
PGOPTIONS=--client-min-messages=warning psql -h 127.0.0.1 -p "$PG_PORT" -U postgres -qc "DROP DATABASE IF EXISTS $DB WITH (FORCE)" -c "CREATE DATABASE $DB" postgres

# Local-only secrets, generated once.
[ -f "$STATE/github-app.pem" ] || openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$STATE/github-app.pem" 2>/dev/null
secret() { [ -f "$STATE/$1" ] || openssl rand -hex 32 >"$STATE/$1"; cat "$STATE/$1"; }

cat >"$STATE/dev.env" <<ENV
DATABASE_URL=postgresql://postgres@127.0.0.1:$PG_PORT/$DB
BETTER_AUTH_SECRET=$(secret auth.secret)
BETTER_AUTH_URL=$APP
APP_URL=$APP
INTERNAL_API_SECRET=$(secret internal.secret)
GITACL_PUBLIC_URL=http://127.0.0.1:8081
GITHUB_APP_ID=1
GITHUB_APP_SLUG=gitfacet-local
GITHUB_APP_CLIENT_ID=local
GITHUB_APP_CLIENT_SECRET=local
GITHUB_APP_PRIVATE_KEY=$(base64 <"$STATE/github-app.pem" | tr -d '\n')
GITHUB_WEBHOOK_SECRET=$(secret webhook.secret)
GITHUB_STATE_SECRET=$(secret state.secret)
GITHUB_API_URL=http://127.0.0.1:$GH_PORT
GITHUB_WEB_URL=http://127.0.0.1:$GH_PORT/web
FAKE_GITHUB_PORT=$GH_PORT
DEV_PG_PORT=$PG_PORT
ENV

set -a; . "$STATE/dev.env"; set +a
(cd "$WEB" && node db/migrate.mjs)
(cd "$WEB" && node scripts/dev-local/seed.mjs)
echo "ready: run scripts/dev-local/dev.sh, then open $APP (see scripts/dev-local/README.md)"
