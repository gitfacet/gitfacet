#!/usr/bin/env bash
# Restore the latest (or named) encrypted off-site backup into a disposable PostgreSQL container.
# shellcheck shell=bash
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
pg_image="${PG_BACKUP_IMAGE:-postgres:18-alpine@sha256:8b91ad9fee480dd9c050dd82285299bd6922db2a7cf19afb00fdb936ec561ce5}"
env_name=''
object_key=''

usage() {
  cat >&2 <<'EOF'
usage: pg-verify-restore.sh --env-name staging|prod [--key OBJECT-KEY]
EOF
  exit 64
}
while (($#)); do
  case $1 in
    --env-name) (($# >= 2)) || usage; env_name=$2; shift 2 ;;
    --key) (($# >= 2)) || usage; object_key=$2; shift 2 ;;
    -h|--help) usage ;;
    *) echo "pg-verify-restore.sh: unknown option: $1" >&2; usage ;;
  esac
done
[[ $env_name == staging || $env_name == prod ]] || { echo 'pg-verify-restore.sh: --env-name must be staging or prod' >&2; exit 64; }
command -v docker >/dev/null 2>&1 || { echo 'pg-verify-restore.sh: docker is required' >&2; exit 1; }

name="gitfacet-backup-verify-${GITHUB_RUN_ID:-$$}-${env_name}"
password="verify-${GITHUB_RUN_ID:-$$}-${RANDOM}-$(date +%s)"
# -v: the anonymous volume holds the restored database in clear.
cleanup() { docker rm -fv "$name" >/dev/null 2>&1 || true; }
trap cleanup EXIT

docker run -d --name "$name" -e POSTGRES_PASSWORD="$password" -e POSTGRES_DB=restore -p 127.0.0.1::5432 "$pg_image" >/dev/null
pg_ready=0
for _ in $(seq 1 90); do
  if docker exec "$name" psql -h 127.0.0.1 -U postgres -d restore -c 'SELECT 1' >/dev/null 2>&1; then
    pg_ready=1
    break
  fi
  [[ $(docker inspect -f '{{.State.Running}}' "$name" 2>/dev/null || echo false) == true ]] || break
  sleep 1
done
if ((pg_ready != 1)); then
  docker inspect -f 'container: {{.State.Status}}, exit code {{.State.ExitCode}}, OOM killed {{.State.OOMKilled}}' "$name" >&2 || true
  docker logs --tail 50 "$name" >&2 || true
  exit 1
fi
port=$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://')
[[ -n $port ]] || { echo 'pg-verify-restore.sh: failed to determine PostgreSQL host port' >&2; exit 1; }
export DATABASE_URL="postgresql://postgres:${password}@127.0.0.1:${port}/restore"
if [[ -n $object_key ]]; then
  bash "$here/pg-restore.sh" --from-s3 --key "$object_key" --env-name "$env_name"
else
  bash "$here/pg-restore.sh" --from-s3 --latest --env-name "$env_name"
fi
