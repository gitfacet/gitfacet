#!/usr/bin/env bash
# Reset upstream and private gateway state, then seed the canonical three commits again.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
volumes=0
[[ "${1:-}" == --volumes ]] && volumes=1
[[ $# -gt 1 || ( $# -eq 1 && $volumes -eq 0 ) ]] && { echo "Usage: bash scripts/local-env/reset.sh [--volumes]" >&2; exit 2; }

mode=sandbox
if docker ps --filter name=gitfacet-local-idp-1 --format '{{.Names}}' | grep -q .; then mode=oidc; fi
if docker ps --filter name=gitfacet-local-web-1 --format '{{.Names}}' | grep -q .; then mode=saas; fi

if ((volumes)); then
  bash "$SCRIPT_DIR/down.sh" --volumes
  if [[ "$mode" == oidc ]]; then
    bash "$SCRIPT_DIR/up.sh" --oidc
  elif [[ "$mode" == saas ]]; then
    bash "$SCRIPT_DIR/up.sh" --saas
  else
    bash "$SCRIPT_DIR/up.sh"
  fi
  exit 0
fi

if [[ "$mode" == saas ]]; then
  echo "SaaS mode has no local seed upstream. Use: bash scripts/local-env/reset.sh --volumes" >&2
  exit 2
fi

COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml")
if [[ "$mode" == oidc ]]; then
  COMPOSE+=(-f "$SCRIPT_DIR/docker-compose.oidc.yml" --env-file "$SCRIPT_DIR/.work/compose.env")
  export IDENTITY_PROVIDER=oidc
  export PUBLIC_URL=http://127.0.0.1:18080
else
  export IDENTITY_PROVIDER=dev
  export PUBLIC_URL=http://127.0.0.1:18080
fi

"${COMPOSE[@]}" exec -T upstream sh -eu -c 'rm -rf /srv/private/acme/company-brain.git && /usr/local/bin/new-repo private acme/company-brain' >/dev/null
"${COMPOSE[@]}" --profile "$mode" stop gateway josh >/dev/null
"${COMPOSE[@]}" --profile "$mode" run --rm --no-deps --entrypoint sh gateway -c 'rm -rf /reference/* /state/*' >/dev/null
bash "$SCRIPT_DIR/seed-repo.sh"
"${COMPOSE[@]}" --profile "$mode" up -d --force-recreate --no-deps josh gateway >/dev/null

for _ in $(seq 1 120); do
  if curl -fs -o /dev/null http://127.0.0.1:18080/ready; then
    echo "Reset complete ($mode)."
    exit 0
  fi
  sleep 0.5
done
echo "Gateway did not become ready after reset." >&2
exit 1