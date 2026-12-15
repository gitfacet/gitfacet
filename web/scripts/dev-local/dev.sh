#!/usr/bin/env bash
# Runs the fake GitHub and `next dev` against the local database set up by setup.sh.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WEB=$(cd "$HERE/../.." && pwd)
STATE="$WEB/.dev-local"
[ -f "$STATE/dev.env" ] || { echo "run scripts/dev-local/setup.sh first" >&2; exit 1; }
set -a; . "$STATE/dev.env"; set +a
# Postgres may have stopped (reboot): start it again.
pg_ctl -D "$STATE/pg" status >/dev/null 2>&1 || LC_ALL=C pg_ctl -D "$STATE/pg" -o "-p $DEV_PG_PORT -h 127.0.0.1 -k '$STATE'" -l "$STATE/postgres.log" -w start >/dev/null
node "$HERE/fake-github.mjs" &
FAKE=$!
trap 'kill $FAKE 2>/dev/null || true' EXIT INT TERM
cd "$WEB"
npx next dev --port "${PORT:-3100}"
