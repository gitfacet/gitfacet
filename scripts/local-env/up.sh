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
command -v python3 >/dev/null || { echo "python3 is required" >&2; exit 2; }
mkdir -p "$SCRIPT_DIR/.work"
chmod 700 "$SCRIPT_DIR/.work"

if [[ "$MODE" == oidc ]]; then
  "$SCRIPT_DIR/oidc-setup.sh"
fi

if [[ "$MODE" == saas ]]; then
  SAAS_FILE="$SCRIPT_DIR/.env.saas"
  [[ -f "$SAAS_FILE" ]] || {
    echo "SaaS mode needs $SAAS_FILE. Copy .env.saas.example there and fill GITHUB_APP_* (sign-in runs in the web app)." >&2
    exit 2
  }
  python3 - "$SAAS_FILE" "$SCRIPT_DIR/.work/saas.env" "$SCRIPT_DIR/.work/saas-gateway.env" <<'PY'
import os, secrets, sys

src, web_env, gw_env = sys.argv[1], sys.argv[2], sys.argv[3]
vals = {}
with open(src, encoding="utf-8") as fh:
    for lineno, raw in enumerate(fh, 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if "=" not in line:
            sys.exit(f"SaaS .env.saas line {lineno}: expected KEY=VALUE")
        k, v = line.split("=", 1)
        k, v = k.strip(), v.strip()
        if len(v) >= 2 and v[0] == v[-1] and v[0] in ("'", '"'):
            v = v[1:-1]
        vals[k] = v

required = [
    "OIDC_ISSUER",
    "GITHUB_APP_ID",
    "GITHUB_APP_SLUG",
    "GITHUB_APP_CLIENT_ID",
    "GITHUB_APP_CLIENT_SECRET",
    "GITHUB_APP_PRIVATE_KEY",
    "GITHUB_WEBHOOK_SECRET",
    "GITHUB_STATE_SECRET",
]
for key in required:
    if not vals.get(key):
        sys.exit(f"SaaS .env.saas: missing {key}. See .env.saas.example.")

issuer = vals["OIDC_ISSUER"]
if not issuer.startswith("https://") or any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in issuer):
    sys.exit("SaaS .env.saas: OIDC_ISSUER must be an https:// URL without whitespace or control characters.")

if not vals.get("OIDC_AUDIENCES") and not vals.get("OIDC_CLI_CLIENT_ID"):
    sys.exit("SaaS .env.saas: OIDC_AUDIENCES or OIDC_CLI_CLIENT_ID must be non-empty.")

if vals.get("OIDC_ORG_ID"):
    sys.exit("SaaS .env.saas: OIDC_ORG_ID must remain empty in SaaS mode.")

if len(vals["GITHUB_STATE_SECRET"]) < 32:
    sys.exit("SaaS .env.saas: GITHUB_STATE_SECRET must be at least 32 characters.")

secret = vals.get("INTERNAL_API_SECRET", "")
if secret:
    if len(secret) < 32:
        sys.exit("SaaS .env.saas: INTERNAL_API_SECRET must be at least 32 characters.")
    if any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in secret):
        sys.exit("SaaS .env.saas: INTERNAL_API_SECRET must not contain whitespace or control characters.")
effective_secret = secret or secrets.token_hex(32)

def write_private_env(path, lines):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    os.fchmod(fd, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as out:
        if lines:
            out.write("\n".join(lines) + "\n")

# Better Auth secret of the web app: generated when left empty (local sessions only).
auth_secret = vals.get("BETTER_AUTH_SECRET", "") or secrets.token_hex(32)
write_private_env(web_env, [f"INTERNAL_API_SECRET={effective_secret}", f"BETTER_AUTH_SECRET={auth_secret}"])

gw_allowlist = (
    "OIDC_ISSUER",
    "OIDC_AUDIENCES",
    "OIDC_CLI_CLIENT_ID",
    "OIDC_CLI_CLIENT_SECRET",
    "OIDC_MAX_LIFETIME_SECS",
    "OIDC_USER_CLAIM",
    "OIDC_MACHINE_TOKENS",
    "ORG_DOMAIN",
    "GITFACET_TOKEN_ENDPOINT",
    "GITFACET_MEMBERSHIP_TTL_SECS",
    "GITFACET_TOKEN_TTL_SECS",
    "GITFACET_CONTROL_TIMEOUT_MS",
    "JOSH_POOL_MAX_WORKERS",
)
gw_lines = [
    f"IDENTITY_PROVIDER={vals.get('IDENTITY_PROVIDER') or 'oidc'}",
    f"INTERNAL_API_SECRET={effective_secret}",
]
for key in gw_allowlist:
    val = vals.get(key, "")
    if val:
        if "\r" in val or "\n" in val:
            sys.exit(f"SaaS .env.saas: {key} must not contain newlines.")
        gw_lines.append(f"{key}={val}")
write_private_env(gw_env, gw_lines)
PY
fi

COMPOSE=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env")
if [[ "$MODE" == oidc ]]; then
  COMPOSE+=( -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml" --env-file "$SCRIPT_DIR/.work/compose.env" )
else
  COMPOSE+=( -f "$SCRIPT_DIR/docker-compose.yml" )
fi

# Switching modes removes containers from the previous profile while preserving named volumes.
CLEAN=(docker compose -p gitfacet-local --env-file "$ROOT/tests/phase0/versions.env" --env-file "$ROOT/tests/e2e/versions.env" -f "$SCRIPT_DIR/docker-compose.yml" -f "$SCRIPT_DIR/docker-compose.oidc.yml" --profile sandbox --profile oidc --profile saas)
"${CLEAN[@]}" down --remove-orphans >/dev/null 2>&1 || true

if [[ "$MODE" == oidc ]]; then
  export IDENTITY_PROVIDER=oidc
  export PUBLIC_URL=http://127.0.0.1:18080
elif [[ "$MODE" == sandbox ]]; then
  export IDENTITY_PROVIDER=dev
  export PUBLIC_URL=http://127.0.0.1:18080
else
  unset IDENTITY_PROVIDER PUBLIC_URL || true
fi

if [[ "$MODE" != saas ]]; then
  # Start and seed upstream before josh/gateway start so reference sync never races cold seeding.
  upstream_up=(--profile "$MODE" up -d)
  ((REBUILD)) && upstream_up+=(--build)
  upstream_up+=(upstream)
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" "${upstream_up[@]}"
  for _ in $(seq 1 30); do
    if "${COMPOSE[@]}" exec -T upstream test -r /etc/lighttpd/users 2>/dev/null; then break; fi
    sleep 0.25
  done
  if ! "${COMPOSE[@]}" exec -T upstream test -d /srv/private/acme/company-brain.git 2>/dev/null; then
    "$SCRIPT_DIR/seed-repo.sh"
  fi
fi

args=(--profile "$MODE" up -d)
[[ "$MODE" == oidc ]] && args+=(--force-recreate)
((REBUILD)) && args+=(--build)
args+=(--remove-orphans)
COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" "${args[@]}"

for _ in $(seq 1 120); do
  if curl -fs -o /dev/null http://127.0.0.1:18080/ready; then break; fi
  sleep 0.5
done
curl -fsS -o /dev/null http://127.0.0.1:18080/ready || {
  echo "Gateway did not become ready. Logs:" >&2
  "${COMPOSE[@]}" logs --tail=80 gateway gateway-saas >&2 || true
  exit 1
}

if [[ "$MODE" == saas ]]; then
  cat <<'CHEAT_SAAS'

GitFacet local environment is ready (saas).
Web UI:   http://127.0.0.1:3000
Gateway:  http://127.0.0.1:18080
Postgres: postgres://gitfacet:local-gitfacet-password@127.0.0.1:15432/gitfacet

Operations:
  bash scripts/local-env/status.sh
  bash scripts/local-env/down.sh [--volumes]
CHEAT_SAAS
elif [[ "$MODE" == oidc ]]; then
  cat <<'CHEAT_OIDC'

GitFacet local environment is ready (oidc).
Gateway:  http://127.0.0.1:18080
Metadata: http://127.0.0.1:18080/.well-known/oauth-protected-resource
Upstream: http://127.0.0.1:18081/acme/company-brain.git

OIDC clone examples (clones stay git-ignored under scripts/local-env/clones/):
  TOKEN=$(bash scripts/local-env/token.sh bob)
  git clone "http://bob:${TOKEN}@127.0.0.1:18080/acme/company-brain.git" scripts/local-env/clones/bob-oidc
  ADMIN_TOKEN=$(bash scripts/local-env/token.sh antoine)
  curl -u "antoine:${ADMIN_TOKEN}" http://127.0.0.1:18080/status

Operations:
  bash scripts/local-env/status.sh
  bash scripts/local-env/reset.sh
  bash scripts/local-env/down.sh [--volumes]
CHEAT_OIDC
else
  cat <<'CHEAT_SANDBOX'

GitFacet local environment is ready (sandbox).
Gateway:  http://127.0.0.1:18080
Upstream: http://127.0.0.1:18081/acme/company-brain.git

Sandbox clone examples (clones stay git-ignored under scripts/local-env/clones/):
  git clone http://antoine:antoine@127.0.0.1:18080/acme/company-brain.git scripts/local-env/clones/antoine
  git clone http://claire:claire@127.0.0.1:18080/acme/company-brain.git scripts/local-env/clones/claire
  git clone http://bob:bob@127.0.0.1:18080/acme/company-brain.git scripts/local-env/clones/bob
  git clone http://alice:alice@127.0.0.1:18080/acme/company-brain.git scripts/local-env/clones/alice
  curl -u antoine:antoine http://127.0.0.1:18080/status

Push and upstream inspection:
  git -C scripts/local-env/clones/bob push origin HEAD:main
  git clone http://svc:local-upstream-token@127.0.0.1:18081/acme/company-brain.git scripts/local-env/clones/upstream
  git -C scripts/local-env/clones/upstream log --oneline --all
  bash scripts/local-env/status.sh
  bash scripts/local-env/reset.sh
CHEAT_SANDBOX
fi
