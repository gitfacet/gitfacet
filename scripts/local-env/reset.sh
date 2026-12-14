#!/usr/bin/env bash
# Reset upstream and private gateway state, then seed the canonical three commits again.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
volumes=0
[[ "${1:-}" == --volumes ]] && volumes=1
[[ $# -gt 1 || ( $# -eq 1 && $volumes -eq 0 ) ]] && { echo "Usage: bash scripts/local-env/reset.sh [--volumes]" >&2; exit 2; }
if ((volumes)); then
  mode=sandbox
  if docker ps --filter name=gitfacet-local-idp-1 --format '{{.Names}}' | grep -q .; then mode=oidc; fi
  if docker ps --filter name=gitfacet-local-web-1 --format '{{.Names}}' | grep -q .; then mode=saas; fi
  bash "$SCRIPT_DIR/down.sh" --volumes
  if [[ "$mode" == oidc ]]; then bash "$SCRIPT_DIR/up.sh" --oidc; elif [[ "$mode" == saas ]]; then bash "$SCRIPT_DIR/up.sh" --saas; else bash "$SCRIPT_DIR/up.sh"; fi
  exit 0
fi
COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml")
"${COMPOSE[@]}" exec -T upstream sh -eu -c 'rm -rf /srv/private/acme/company-brain.git && /usr/local/bin/new-repo private acme/company-brain' >/dev/null
"${COMPOSE[@]}" exec -T gateway sh -eu -c 'rm -rf /reference/* /state/*' 2>/dev/null || true
bash "$SCRIPT_DIR/seed-repo.sh"
for _ in $(seq 1 120); do curl -fsS -o /dev/null http://127.0.0.1:18080/ready && { echo "Reset complete."; exit 0; }; sleep .5; done
echo "Gateway did not become ready after reset." >&2; exit 1
