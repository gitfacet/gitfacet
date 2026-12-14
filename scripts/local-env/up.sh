#!/usr/bin/env bash
# Start the one-command local manual environment.
set -euo pipefail
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$SCRIPT_DIR/../.." && pwd)
MODE=sandbox
REBUILD=0
usage() {
  cat <<'HELP'
Usage: bash scripts/local-env/up.sh [--oidc|--saas] [--rebuild]

Starts GitFacet locally. The default sandbox mode uses dev identities. OIDC adds the
local HTTPS issuer and token helper. SaaS starts Postgres, the Next.js control plane,
and the SaaS gateway and requires scripts/local-env/.env.saas.
HELP
}
while (($#)); do
  case "$1" in
    --oidc) [[ "$MODE" == sandbox ]] || { echo "Choose one of --oidc and --saas." >&2; exit 2; }; MODE=oidc ;;
    --saas) [[ "$MODE" == sandbox ]] || { echo "Choose one of --oidc and --saas." >&2; exit 2; }; MODE=saas ;;
    --rebuild) REBUILD=1 ;;
    --help|-h) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
command -v docker >/dev/null || { echo "docker is required" >&2; exit 2; }
command -v curl >/dev/null || { echo "curl is required" >&2; exit 2; }
mkdir -p "$SCRIPT_DIR/.work"
if [[ "$MODE" == oidc ]]; then
  "$SCRIPT_DIR/oidc-setup.sh"
fi
if [[ "$MODE" == saas ]]; then
  SAAS_FILE="$SCRIPT_DIR/.env.saas"
  if [[ ! -f "$SAAS_FILE" ]]; then
    echo "SaaS mode needs $SAAS_FILE. Copy .env.saas.example there and fill CLERK_*, GITHUB_APP_*, OIDC_*, and a 32+ character INTERNAL_API_SECRET." >&2
    exit 2
  fi
  set -a
  # shellcheck disable=SC1090
  . "$SAAS_FILE"
  set +a
  [[ -n "${INTERNAL_API_SECRET:-}" && ${#INTERNAL_API_SECRET} -ge 32 ]] || { echo "SaaS .env.saas: INTERNAL_API_SECRET must be at least 32 characters." >&2; exit 2; }
  for key in OIDC_ISSUER CLERK_SECRET_KEY GITHUB_APP_ID GITHUB_APP_CLIENT_ID GITHUB_APP_CLIENT_SECRET GITHUB_APP_PRIVATE_KEY GITHUB_WEBHOOK_SECRET GITHUB_STATE_SECRET; do
    [[ -n "${!key:-}" ]] || { echo "SaaS .env.saas: missing $key. See .env.saas.example." >&2; exit 2; }
  done
fi
COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env")
if [[ "$MODE" == oidc ]]; then
  COMPOSE+=( -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml" --env-file "$SCRIPT_DIR/.work/compose.env" )
else
  COMPOSE+=( -f "$SCRIPT_DIR/docker-compose.yml" )
fi
if [[ "$MODE" == saas ]]; then
  COMPOSE+=( --env-file "$SCRIPT_DIR/.env.saas" )
fi
# Switching modes removes containers from the previous profile while preserving named volumes.
CLEAN=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml" --profile sandbox --profile oidc --profile saas)
"${CLEAN[@]}" down --remove-orphans >/dev/null 2>&1 || true
if [[ "$MODE" == oidc ]]; then
  IDENTITY_PROVIDER=oidc
else
  IDENTITY_PROVIDER=dev
fi
export IDENTITY_PROVIDER
export PUBLIC_URL=http://127.0.0.1:18080
args=(--profile "$MODE" up -d)
[[ "$MODE" == oidc ]] && args+=(--force-recreate)
((REBUILD)) && args+=(--build)
args+=(--remove-orphans)
COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" "${args[@]}"
if [[ "$MODE" != saas ]]; then
  if ! "${COMPOSE[@]}" exec -T upstream test -d /srv/private/acme/company-brain.git 2>/dev/null; then
    "$SCRIPT_DIR/seed-repo.sh"
  fi
fi
for _ in $(seq 1 120); do
  if curl -fsS -o /dev/null http://127.0.0.1:18080/ready; then break; fi
  sleep 0.5
done
curl -fsS -o /dev/null http://127.0.0.1:18080/ready || { echo "Gateway did not become ready. Logs:" >&2; "${COMPOSE[@]}" logs --tail=80 gateway gateway-saas >&2 || true; exit 1; }
cat <<CHEAT

GitFacet local environment is ready (${MODE}).
Gateway:  http://127.0.0.1:18080
Upstream: http://127.0.0.1:18081/acme/company-brain.git

Sandbox clone examples
  git clone http://antoine:antoine@127.0.0.1:18080/acme/company-brain.git clones/antoine
  git clone http://claire:claire@127.0.0.1:18080/acme/company-brain.git clones/claire
  git clone http://bob:bob@127.0.0.1:18080/acme/company-brain.git clones/bob
  git clone http://alice:alice@127.0.0.1:18080/acme/company-brain.git clones/alice
  curl -u antoine:antoine http://127.0.0.1:18080/status

OIDC clone example
  TOKEN=\$(bash scripts/local-env/token.sh bob)
  git clone "http://bob:\${TOKEN}@127.0.0.1:18080/acme/company-brain.git" clones/bob-oidc

Push and upstream inspection
  git -C clones/bob checkout -b manual-test
  git -C clones/bob push origin HEAD:main
  git clone http://svc:local-upstream-token@127.0.0.1:18081/acme/company-brain.git /tmp/company-brain-upstream
  git -C /tmp/company-brain-upstream log --oneline --all
  bash scripts/local-env/status.sh
  bash scripts/local-env/reset.sh
CHEAT
