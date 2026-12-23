#!/usr/bin/env bash
# Verify and restore an encrypted PostgreSQL logical backup.
# shellcheck shell=bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
crypto="$here/pg-backup-crypto.py"
pg_image="${PG_BACKUP_IMAGE:-postgres:18-alpine@sha256:8b91ad9fee480dd9c050dd82285299bd6922db2a7cf19afb00fdb936ec561ce5}"
input=''
from_s3=0
object_key=''
latest=0
yes_overwrite=0
expected_db=''
clean=0
if_exists=0
env_name=''

usage() {
  cat >&2 <<'EOF'
usage: pg-restore.sh (--input FILE.pgbak | --from-s3 (--key OBJECT-KEY | --latest))
  [--env-name staging|prod] [--yes-overwrite-target --expected-db NAME] [--clean --if-exists]
DATABASE_URL and BACKUP_ENCRYPTION_KEY are read from the environment only.
EOF
  exit 64
}
while (($#)); do
  case $1 in
    --input) (($# >= 2)) || usage; input=$2; shift 2 ;;
    --from-s3) from_s3=1; shift ;;
    --key) (($# >= 2)) || usage; object_key=$2; shift 2 ;;
    --latest) latest=1; shift ;;
    --yes-overwrite-target) yes_overwrite=1; shift ;;
    --expected-db) (($# >= 2)) || usage; expected_db=$2; shift 2 ;;
    --clean) clean=1; shift ;;
    --if-exists) if_exists=1; shift ;;
    --env-name) (($# >= 2)) || usage; env_name=$2; shift 2 ;;
    -h|--help) usage ;;
    *) echo "pg-restore.sh: unknown option: $1" >&2; usage ;;
  esac
done
[[ -n ${DATABASE_URL:-} ]] || { echo 'pg-restore.sh: DATABASE_URL is required' >&2; exit 1; }
[[ -n ${BACKUP_ENCRYPTION_KEY:-} ]] || { echo 'pg-restore.sh: BACKUP_ENCRYPTION_KEY is required' >&2; exit 1; }
if ((from_s3 == 1)); then
  ((latest + ${#object_key} > 0)) || { echo 'pg-restore.sh: --from-s3 requires --key or --latest' >&2; exit 64; }
  if ((latest == 1)) && [[ -n $object_key ]]; then
    echo 'pg-restore.sh: use only one of --key and --latest' >&2
    exit 64
  fi
  [[ -n $env_name ]] || { echo 'pg-restore.sh: --from-s3 requires --env-name' >&2; exit 64; }
  [[ -z $input ]] || { echo 'pg-restore.sh: choose --input or --from-s3' >&2; exit 64; }
else
  [[ -n $input ]] || { echo 'pg-restore.sh: --input or --from-s3 is required' >&2; exit 64; }
  if ((latest == 0)) && [[ -n $object_key ]]; then
    echo 'pg-restore.sh: --key/--latest require --from-s3' >&2
    exit 64
  fi
  if ((latest == 1)); then
    echo 'pg-restore.sh: --key/--latest require --from-s3' >&2
    exit 64
  fi
fi
if ((yes_overwrite == 1)) && [[ -z $expected_db ]]; then
  echo 'pg-restore.sh: --yes-overwrite-target requires --expected-db' >&2
  exit 64
fi
if [[ -n $expected_db && $expected_db =~ [^A-Za-z0-9_-] ]]; then
  echo 'pg-restore.sh: --expected-db contains invalid characters' >&2
  exit 64
fi

umask 077
tmp=$(mktemp -d)
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT
python3 - "$tmp/pg.env" "$tmp/docker.env" <<'PY'
import os
import shlex
import sys
import urllib.parse
url = os.environ["DATABASE_URL"]
parsed = urllib.parse.urlsplit(url)
if parsed.scheme not in ("postgres", "postgresql") or not parsed.hostname or not parsed.path.lstrip("/"):
    raise SystemExit("pg-restore.sh: DATABASE_URL must be a PostgreSQL URL")
values = {
    "PGHOST": parsed.hostname,
    "PGPORT": str(parsed.port or 5432),
    "PGUSER": urllib.parse.unquote(parsed.username or "postgres"),
    "PGPASSWORD": urllib.parse.unquote(parsed.password or ""),
    "PGDATABASE": urllib.parse.unquote(parsed.path.lstrip("/").split("/", 1)[0]),
}
query = urllib.parse.parse_qs(parsed.query)
if query.get("sslmode"):
    values["PGSSLMODE"] = query["sslmode"][0]
docker_values = dict(values)
if sys.platform == "darwin" and values["PGHOST"] in ("127.0.0.1", "localhost", "::1"):
    docker_values["PGHOST"] = "host.docker.internal"
with open(sys.argv[1], "w", encoding="utf-8") as shell_file:
    for key, value in values.items(): shell_file.write(f"export {key}={shlex.quote(value)}\n")
with open(sys.argv[2], "w", encoding="utf-8") as docker_file:
    for key, value in docker_values.items(): docker_file.write(f"{key}={value}\n")
PY
# shellcheck disable=SC1091
source "$tmp/pg.env"
chmod 600 "$tmp/pg.env" "$tmp/docker.env"
[[ -n $PGDATABASE ]] || { echo 'pg-restore.sh: target database is empty' >&2; exit 1; }

docker_net_args=()
if [[ $(uname -s) != Darwin ]]; then
  docker_net_args=(--network host)
fi

major=0
if command -v pg_restore >/dev/null 2>&1; then
  version=$(pg_restore --version 2>/dev/null || true)
  [[ $version =~ [[:space:]]([0-9]+)\. ]] && major=${BASH_REMATCH[1]}
fi
run_query() {
  local sql=$1
  if command -v psql >/dev/null 2>&1 && ((major >= 18)); then
    psql --no-psqlrc --tuples-only --no-align --command="$sql" --dbname="$PGDATABASE"
  else
    docker run --rm "${docker_net_args[@]}" --env-file "$tmp/docker.env" "$pg_image" \
      psql --no-psqlrc --tuples-only --no-align --command="$sql" --dbname="$PGDATABASE"
  fi
}
run_restore() {
  local dump=$1
  local flags=(--no-owner --no-privileges --exit-on-error)
  ((clean == 1)) && flags+=(--clean)
  ((if_exists == 1)) && flags+=(--if-exists)
  if ((major >= 18)); then
    pg_restore "${flags[@]}" --dbname="$PGDATABASE" "$dump"
  else
    docker run --rm -i "${docker_net_args[@]}" --env-file "$tmp/docker.env" "$pg_image" \
      pg_restore "${flags[@]}" --dbname="$PGDATABASE" <"$dump"
  fi
}

if ((from_s3 == 1)); then
  prefix=${BACKUP_S3_PREFIX:-postgres-backups}
  prefix=${prefix%/}/$env_name
  if ((latest == 1)); then
    object_key=$(python3 "$crypto" s3-latest --prefix "$prefix/")
  fi
  input="$tmp/download.pgbak"
  python3 "$crypto" s3-get --key "$object_key" --output "$input"
fi
[[ -f $input ]] || { echo "pg-restore.sh: backup not found: $input" >&2; exit 1; }

decrypted="$tmp/backup.dump"
# pg-backup-crypto verifies the authentication tag before invoking openssl.
python3 "$crypto" decrypt --input "$input" --output "$decrypted"

tables=$(run_query "SELECT quote_ident(tablename) FROM pg_catalog.pg_tables WHERE schemaname = 'public' ORDER BY tablename")
nonempty=0
while IFS= read -r table; do
  [[ -n $table ]] || continue
  if [[ $(run_query "SELECT EXISTS (SELECT 1 FROM public.$table LIMIT 1)" | tr -d '[:space:]') == t ]]; then
    nonempty=1
    break
  fi
done <<<"$tables"
if ((nonempty == 1)); then
  if ((yes_overwrite == 0)); then
    echo "pg-restore.sh: target database '$PGDATABASE' is not empty; pass --yes-overwrite-target --expected-db '$PGDATABASE'" >&2
    exit 1
  fi
  [[ $expected_db == "$PGDATABASE" ]] || {
    echo "pg-restore.sh: --expected-db '$expected_db' does not match target database '$PGDATABASE'" >&2
    exit 1
  }
else
  if [[ -n $expected_db && $expected_db != "$PGDATABASE" ]]; then
    echo "pg-restore.sh: --expected-db '$expected_db' does not match target database '$PGDATABASE'" >&2
    exit 1
  fi
fi
if ((yes_overwrite == 1)); then
  ((clean == 1 && if_exists == 1)) || {
    echo 'pg-restore.sh: overwriting requires both --clean and --if-exists' >&2
    exit 64
  }
  run_query "DROP SCHEMA IF EXISTS public CASCADE; CREATE SCHEMA public;" >/dev/null
fi
run_restore "$decrypted"

schema_exists=$(run_query "SELECT to_regclass('public.schema_migrations') IS NOT NULL" | tr -d '[:space:]')
[[ $schema_exists == t ]] || { echo 'pg-restore.sh: post-restore schema_migrations table is missing' >&2; exit 1; }
core_tables=(workspaces github_installations workspace_repos workspace_service_accounts workspace_service_account_secrets user organization member jwks)
for table in "${core_tables[@]}"; do
  quoted=$(printf '%s' "$table" | sed 's/"/""/g')
  count=$(run_query "SELECT count(*) FROM public.\"$quoted\"" | tr -d '[:space:]')
  [[ $count =~ ^[0-9]+$ ]] || { echo "pg-restore.sh: could not count table $table" >&2; exit 1; }
  printf '%s: %s rows\n' "$table" "$count"
done
printf 'schema_migrations: %s rows\n' "$(run_query 'SELECT count(*) FROM public.schema_migrations' | tr -d '[:space:]')"
printf 'restored database: %s\n' "$PGDATABASE"
