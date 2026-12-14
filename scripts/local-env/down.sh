#!/usr/bin/env bash
# Stop every local profile. --volumes also removes state and generated manual artifacts.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
remove=0
[[ "${1:-}" == --volumes ]] && remove=1
[[ $# -gt 1 || ( $# -eq 1 && $remove -eq 0 ) ]] && { echo "Usage: bash scripts/local-env/down.sh [--volumes]" >&2; exit 2; }
COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml")
args=(--profile oidc --profile saas --profile sandbox down --remove-orphans)
((remove)) && args+=(--volumes)
"${COMPOSE[@]}" "${args[@]}" || true
if ((remove)); then rm -rf "$SCRIPT_DIR/.work" "$SCRIPT_DIR/clones"; fi
