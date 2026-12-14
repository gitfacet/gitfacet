#!/usr/bin/env bash
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml" --profile sandbox --profile oidc --profile saas)
mode=sandbox
if "${COMPOSE[@]}" ps --format '{{.Service}}' 2>/dev/null | grep -qx idp; then mode=oidc; fi
if "${COMPOSE[@]}" ps --format '{{.Service}}' 2>/dev/null | grep -qx web; then mode=saas; fi
echo "Mode: $mode"
echo "Gateway: http://127.0.0.1:18080"
echo "Health: $(curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:18080/healthz 2>/dev/null || echo 000)"
echo "Ready:  $(curl -sS -o /dev/null -w '%{http_code}' http://127.0.0.1:18080/ready 2>/dev/null || echo 000)"
echo "Personas: antoine (admin), claire (rh), bob (dev), alice (dev after commit 3)"
"${COMPOSE[@]}" ps
