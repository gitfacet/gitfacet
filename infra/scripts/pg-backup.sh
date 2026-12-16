#!/usr/bin/env bash
# Create an authenticated, encrypted logical PostgreSQL backup and optionally upload it.
# shellcheck shell=bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
crypto="$here/pg-backup-crypto.py"
pg_image="${PG_BACKUP_IMAGE:-postgres:17-alpine@sha256:cc4e2396139bef278ab10859a6c70354cdf388d845381a01ca0aadce12f104c0}"
output=''
upload=0
retain_days=''
env_name=''

usage() {
  cat >&2 <<'EOF'
usage: pg-backup.sh --output PATH [--env-name staging|prod] [--upload] [--retain-days N]
DATABASE_URL and BACKUP_ENCRYPTION_KEY are read from the environment only.
EOF
  exit 64
}
while (($#)); do
  case $1 in
    --output) (($# >= 2)) || usage; output=$2; shift 2 ;;
    --upload) upload=1; shift ;;
    --retain-days) (($# >= 2)) || usage; retain_days=$2; shift 2 ;;
    --env-name) (($# >= 2)) || usage; env_name=$2; shift 2 ;;
    -h|--help) usage ;;
    *) echo "pg-backup.sh: unknown option: $1" >&2; usage ;;
  esac
done
[[ -n ${DATABASE_URL:-} ]] || { echo 'pg-backup.sh: DATABASE_URL is required' >&2; exit 1; }
[[ -n ${BACKUP_ENCRYPTION_KEY:-} ]] || { echo 'pg-backup.sh: BACKUP_ENCRYPTION_KEY is required' >&2; exit 1; }
[[ -n $output ]] || { echo 'pg-backup.sh: --output is required' >&2; exit 64; }
if [[ -n $env_name && $env_name != staging && $env_name != prod ]]; then
  echo 'pg-backup.sh: --env-name must be staging or prod' >&2
  exit 64
fi
if [[ -n $retain_days && ! $retain_days =~ ^[1-9][0-9]*$ ]]; then
  echo 'pg-backup.sh: --retain-days must be a positive integer (>= 1)' >&2
  exit 64
fi
if ((upload == 1)) && [[ -z ${BACKUP_S3_ENDPOINT:-${S3_ENDPOINT:-${R2_ENDPOINT:-}}} ]]; then
  echo 'pg-backup.sh: --upload requires S3/R2 configuration' >&2
  exit 1
fi

umask 077
tmp=$(mktemp -d)
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT

# Convert the libpq URL to PG* variables without putting the URL on any child command line.
python3 - "$tmp/pg.env" "$tmp/docker.env" <<'PY'
import os
import shlex
import sys
import urllib.parse

url = os.environ["DATABASE_URL"]
parsed = urllib.parse.urlsplit(url)
if parsed.scheme not in ("postgres", "postgresql") or not parsed.hostname or not parsed.path.lstrip("/"):
    raise SystemExit("pg-backup.sh: DATABASE_URL must be a PostgreSQL URL")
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
host = values["PGHOST"]
docker_values = dict(values)
if sys.platform == "darwin" and host in ("127.0.0.1", "localhost", "::1"):
    docker_values["PGHOST"] = "host.docker.internal"
with open(sys.argv[1], "w", encoding="utf-8") as shell_file:
    for key, value in values.items():
        shell_file.write(f"export {key}={shlex.quote(value)}\n")
with open(sys.argv[2], "w", encoding="utf-8") as docker_file:
    for key, value in docker_values.items():
        docker_file.write(f"{key}={value}\n")
PY
# shellcheck disable=SC1091
source "$tmp/pg.env"
chmod 600 "$tmp/pg.env" "$tmp/docker.env"

docker_net_args=()
if [[ $(uname -s) != Darwin ]]; then
  docker_net_args=(--network host)
fi

major=0
if command -v pg_dump >/dev/null 2>&1; then
  version=$(pg_dump --version 2>/dev/null || true)
  [[ $version =~ [[:space:]]([0-9]+)\. ]] && major=${BASH_REMATCH[1]}
fi
run_dump() {
  local destination=$1
  if ((major >= 17)); then
    pg_dump --format=custom --compress=6 --no-owner --no-privileges --file="$destination" --dbname="$PGDATABASE"
  else
    # Docker's container filesystem is isolated, so stream the custom dump to stdout.
    docker run --rm "${docker_net_args[@]}" --env-file "$tmp/docker.env" "$pg_image" \
      pg_dump --format=custom --compress=6 --no-owner --no-privileges --dbname="$PGDATABASE" >"$destination"
  fi
}
run_query() {
  local sql=$1
  if command -v psql >/dev/null 2>&1 && ((major >= 17)); then
    psql --no-psqlrc --tuples-only --no-align --command="$sql" --dbname="$PGDATABASE"
  else
    docker run --rm "${docker_net_args[@]}" --env-file "$tmp/docker.env" "$pg_image" \
      psql --no-psqlrc --tuples-only --no-align --command="$sql" --dbname="$PGDATABASE"
  fi
}

plain="$tmp/backup.dump"
run_dump "$plain"
plain_size=$(wc -c <"$plain" | tr -d ' ')
manifest_count=$(run_query "SELECT count(*) FROM schema_migrations" | tr -d '[:space:]')
[[ $manifest_count =~ ^[0-9]+$ ]] || { echo 'pg-backup.sh: could not read schema_migrations count' >&2; exit 1; }

if [[ $output == *.pgbak ]]; then
  backup=$output
else
  backup="$output.pgbak"
fi
manifest="${backup%.pgbak}.json"
mkdir -p "$(dirname "$backup")"
BACKUP_ENCRYPTION_KEY="$BACKUP_ENCRYPTION_KEY" python3 "$crypto" encrypt --input "$plain" --output "$backup"
sha256=$(if command -v sha256sum >/dev/null 2>&1; then sha256sum "$backup" | awk '{print $1}'; else shasum -a 256 "$backup" | awk '{print $1}'; fi)
cipher_size=$(wc -c <"$backup" | tr -d ' ')
timestamp=$(date -u +%Y-%m-%dT%H:%M:%SZ)
python3 - "$manifest" "$timestamp" "${env_name:-unknown}" "$sha256" "$plain_size" "$cipher_size" "$manifest_count" <<'PY'
import json
import sys
from pathlib import Path
path, timestamp, environment, digest, plain_size, cipher_size, migrations = sys.argv[1:]
data = {
    "timestamp_utc": timestamp,
    "environment": environment,
    "ciphertext_sha256": digest,
    "plaintext_bytes": int(plain_size),
    "ciphertext_bytes": int(cipher_size),
    "schema_migrations_count": int(migrations),
}
Path(path).write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")
Path(path).chmod(0o600)
PY

if ((upload == 1)); then
  [[ -n $env_name ]] || { echo 'pg-backup.sh: --upload requires --env-name' >&2; exit 64; }
  prefix=${BACKUP_S3_PREFIX:-postgres-backups}
  prefix=${prefix%/}/$env_name
  object_stamp="$(date -u +%Y%m%dT%H%M%SZ)-$$"
  object_key="$prefix/$(basename "${backup%.pgbak}")-${object_stamp}.pgbak"
  manifest_key="${object_key%.pgbak}.json"
  python3 "$crypto" s3-put --key "$object_key" --file "$backup"
  python3 "$crypto" s3-put --key "$manifest_key" --file "$manifest"
  if [[ -n $retain_days ]]; then
    python3 "$crypto" s3-prune --prefix "$prefix/" --retain-days "$retain_days" \
      --keep-key "$object_key" --keep-key "$manifest_key" >/dev/null
  fi
  printf 'uploaded backup object: %s\nuploaded manifest object: %s\n' "$object_key" "$manifest_key"
fi
printf 'backup: %s\nmanifest: %s\n' "$backup" "$manifest"
