# shellcheck shell=bash
# Library for the E2E suite. Reuses tests/phase0/lib/common.sh (deterministic clock,
# object inspection, MUST HOLD / OBSERVATION) and overrides the Docker layer.
# Compatible with bash 3.2 (macOS).

E2E_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Working directories under the suite directory (therefore inside $HOME), ignored by Git.
mkdir -p "$E2E_DIR/.work"
# Opt-in marker for external/host worktree cleanup tools; in-repo cleanup uses tests/e2e/run.sh down.
if [ ! -f "$E2E_DIR/.work/.storage-generated" ]; then
  printf 'version=1\ngenerator=tests/e2e/lib/e2e.sh\n' > "$E2E_DIR/.work/.storage-generated"
fi
export TMPDIR="$E2E_DIR/.work"
# shellcheck disable=SC1091
. "$E2E_DIR/../phase0/lib/common.sh"
# shellcheck disable=SC1091
. "$E2E_DIR/versions.env"

# Docker Compose project name (and gateway image tag): overridable so multiple suites can run
# concurrently on the same host (GITACL_E2E_PROJECT=…).
PROJECT="${GITACL_E2E_PROJECT:-gitacl-e2e}"
export GITACL_E2E_PROJECT="$PROJECT"
# Mock identity provider files, scoped per project.
IDP_DIR="$E2E_DIR/.work/idp-$PROJECT"
export IDP_DIR
COMPOSE=(docker compose -p "$PROJECT" --env-file "$PHASE0_DIR/versions.env" --env-file "$E2E_DIR/versions.env"
  -f "$E2E_DIR/compose.yaml" ${E2E_EXPLORE:+-f "$E2E_DIR/compose.explore.yaml"})
REPO_PATH=/srv/private/depot.git

resolve_ports() {
  GW_PORT="$("${COMPOSE[@]}" port passerelle 8080 2>/dev/null | sed 's/.*://')"
  GWV_PORT="$("${COMPOSE[@]}" port passerelle-vanilla 8080 2>/dev/null | sed 's/.*://')"
  GATEWAY="http://127.0.0.1:${GW_PORT}"
  GATEWAY_VANILLA="http://127.0.0.1:${GWV_PORT}"
  if [ -n "${E2E_EXPLORE:-}" ]; then
    JOSH_PORT="$("${COMPOSE[@]}" port josh 8000 2>/dev/null | sed 's/.*://')"
    JOSH="http://svc:jeton-de-service-amont@127.0.0.1:${JOSH_PORT}"
  fi
  export GW_PORT GWV_PORT GATEWAY GATEWAY_VANILLA
}

# Repository URL through the gateway for an identity (HTTP Basic password is a token from the mock
# provider via token_for below; username defaults to "x" as 2nd arg and is ignored by the gateway).
gw_url() { echo "http://${2:-x}:$(token_for "$1")@127.0.0.1:${GW_PORT}/private/depot.git"; }
gwv_url() { echo "http://x:$(token_for "$1")@127.0.0.1:${GWV_PORT}/private/depot.git"; }

up_exec() { "${COMPOSE[@]}" exec -T upstream "$@"; }
up_git() { "${COMPOSE[@]}" exec -T -u lighttpd upstream git -C "$REPO_PATH" "$@"; }

# Writes a branch (main by default) from a local repo directly into upstream (bypassing josh):
# simulates "a commit pushed upstream". The upstream server is not exposed on the host: a Git
# bundle is piped through docker exec stdin.
up_push() { # up_push <dir> [local-ref] [upstream-ref]
  local d="$1" src="${2:-main}" dst="${3:-refs/heads/main}"
  git -C "$d" bundle create "$WORK/push.bundle" "$src" >/dev/null 2>&1
  "${COMPOSE[@]}" exec -T -u lighttpd upstream sh -c \
    "cat >/tmp/push.bundle && git -C $REPO_PATH fetch -q /tmp/push.bundle '+$src:$dst' && rm -f /tmp/push.bundle" <"$WORK/push.bundle"
}
new_depot() { up_exec new-repo private depot; }

# Waits for the main gateway (hardened josh verified, HEAD rules valid). The comparison gateway in
# front of unhardened josh never becomes ready: it refuses to start (scenario 09).
wait_gateway() {
  local i
  for i in $(seq 1 120); do
    curl -fs -o /dev/null "$GATEWAY/ready" && return 0
    sleep 0.5
  done
  echo "gateway not ready" >&2; "${COMPOSE[@]}" logs --tail 30 passerelle >&2; return 1
}

env_up() {
  idp_files || return 1
  echo "Starting environment ($PROJECT, josh-proxy $JOSH_TAG, Rust gateway from server/)..."
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --build --wait --quiet-pull >"$WORK/compose-up.log" 2>&1 || {
    cat "$WORK/compose-up.log" >&2; return 1; }
  resolve_ports
  # Seed reference dataset, then wait for gateways (they load the rules).
  setup_e2e
  wait_gateway
}
env_down() { "${COMPOSE[@]}" down -v --remove-orphans -t 3 >/dev/null 2>&1 || true; rm -rf "$IDP_DIR"; }

env_ensure() {
  if [ "${GITACL_ENV_MANAGED:-0}" = 1 ]; then
    trap cleanup_work EXIT
    resolve_ports
  else
    trap 'env_down; cleanup_work' EXIT
    env_down
    env_up || exit 3
    OWN_ENV=1
  fi
}

# Recreates the gateway (fresh container, clearing in-memory rules and local rules repo).
# service_restart <service>: same for another service.
service_restart() {
  "${COMPOSE[@]}" rm -sf "$1" >/dev/null 2>&1
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --wait --no-deps "$1" >/dev/null 2>&1
  resolve_ports
}
gateway_restart() { service_restart passerelle; }
gw_logs() { "${COMPOSE[@]}" logs --no-color --no-log-prefix passerelle 2>/dev/null; }
# Last filter logged by the gateway for an identity.
last_filter() { gw_logs | grep "user=$1 " | grep -o 'filter=[^ ]*' | tail -1 | cut -d= -f2-; }

# Local HTTP relay that runs a command right before forwarding the first object request
# (POST git-upload-pack) of a clone: moves main mid-operation.
# pause_proxy_start <command>: exports PAUSE_PORT and PAUSE_LOG.
pause_proxy_start() {
  PAUSE_LOG="$WORK/pause-$$-$RANDOM.log"; : >"$PAUSE_LOG"
  local pf="$PAUSE_LOG.port"; rm -f "$pf"
  python3 -I "$E2E_DIR/lib/pause-proxy.py" "$GATEWAY" "$pf" "$1" 2>>"$PAUSE_LOG" &
  PAUSE_PID=$!
  local i; for i in $(seq 1 50); do [ -s "$pf" ] && break; sleep 0.1; done
  PAUSE_PORT="$(cat "$pf")"
  export PAUSE_LOG PAUSE_PID PAUSE_PORT
}
pause_url() { echo "http://x:$(token_for "$1")@127.0.0.1:${PAUSE_PORT}/private/depot.git"; }
pause_proxy_stop() { kill "$PAUSE_PID" 2>/dev/null; wait "$PAUSE_PID" 2>/dev/null; true; }

# ---------------------------------------------------------------------------
# Real demo repository. The bundle is downloaded once on the host and re-injected
# into Docker upstream without network calls on resets.
# ---------------------------------------------------------------------------
DEMO_REPO_URL="${DEMO_REPO_URL:-https://github.com/etdej/git-acl-demo}"
DEMO_REPO_REF="${DEMO_REPO_REF:-a98ef33}"

ensure_demo_bundle() {
  local cache_dir="$E2E_DIR/.cache" bundle="$E2E_DIR/.cache/demo-${DEMO_REPO_REF}.bundle"
  local temporary
  mkdir -p "$cache_dir"
  if [ -s "$bundle" ] && git bundle list-heads "$bundle" >/dev/null 2>&1; then
    return 0
  fi
  rm -f "$bundle"
  temporary="$(mktemp -d "$cache_dir/.demo-fetch.XXXXXX")"
  echo "Initial download of bundle $DEMO_REPO_URL@$DEMO_REPO_REF" >&2
  if ! git clone --mirror "$DEMO_REPO_URL" "$temporary/mirror" >&2 ||
    ! git -C "$temporary/mirror" rev-parse --verify "${DEMO_REPO_REF}^{commit}" >/dev/null 2>&1 ||
    ! git -C "$temporary/mirror" bundle create "$temporary/demo.bundle" --all >/dev/null 2>&1; then
    rm -rf "$temporary"
    return 1
  fi
  mv "$temporary/demo.bundle" "$bundle"
  rm -rf "$temporary"
}

setup_demo() {
  local bundle="$E2E_DIR/.cache/demo-${DEMO_REPO_REF}.bundle"
  ensure_demo_bundle || return 1
  new_depot || return 1
  "${COMPOSE[@]}" exec -T -u lighttpd upstream sh -c \
    'cat >/tmp/demo.bundle && git -C /srv/private/depot.git fetch -q /tmp/demo.bundle refs/heads/main && sha=$(git -C /srv/private/depot.git rev-parse FETCH_HEAD) && git -C /srv/private/depot.git update-ref refs/heads/main "$sha" && git -C /srv/private/depot.git symbolic-ref HEAD refs/heads/main && rm -f /tmp/demo.bundle' \
    <"$bundle" || return 1
  DEMO_SHA="$(up_git rev-parse main)"
  export DEMO_SHA
}

reset_demo() {
  setup_demo || return 1
  gateway_restart || return 1
  wait_gateway
}

# ---------------------------------------------------------------------------
# Reference dataset, in the exact format read by the gateway (docs/permissions-spec.md v2).
# @all is built-in (every authenticated user): root is therefore opened to the declared group
# @employes so one user stays outside root. Every file carries a unique marker.
#   etienne : super-admin            alice : @employes + @dev, reads all except rh/direction/
#   bob     : @dev only (not in @employes): company-brain/ and dev/
#   claire  : @employes + @rh        carole : @employes + @rh + @rh-directors (reads rh/direction/)
#   agent-brain : company-brain/ only, by explicit name
# ---------------------------------------------------------------------------
seed_e2e() {
  local d="$1"
  git init -q "$d"
  write "$d/.org/users.yaml" $'version: 2\nusers:\n  alice:\n    email: alice@externe.example\n  bob:\n    email: bob@externe.example\n  carole:\n    email: carole@externe.example\n  claire:\n    email: claire@externe.example\n  etienne:\n    admin: true\n    email: etienne@externe.example'
  write "$d/.org/groups/employes.yaml" $'version: 1\nmembers:\n  - alice\n  - carole\n  - claire'
  write "$d/.org/groups/dev.yaml" $'version: 1\nmembers:\n  - alice\n  - bob'
  write "$d/.org/groups/rh.yaml" $'version: 1\nmembers:\n  - carole\n  - claire'
  write "$d/.org/groups/rh-directors.yaml" $'version: 1\nmembers:\n  - carole'
  write "$d/.permissions" $'version: 2\ngrants:\n  "@employes": read\n# MARQUEUR-PERMS-RACINE'
  write "$d/company-brain/.permissions" $'version: 2\ngrants:\n  "@dev": write\n  "agent-brain": read'
  write "$d/company-brain/SKILL.md" "Skill v1 MARQUEUR-SKILL-V1"
  echo "C1=$(det_commit "$d" "init: rules and company-brain" "Etienne Durand")"
  write "$d/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n# MARQUEUR-RH-PERMS'
  write "$d/rh/politique-rh.md" "HR Policy v1 MARQUEUR-POLITIQUE-V1"
  write "$d/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-DIRECTION-PERMS'
  write "$d/rh/direction/grille.md" "Salary grid v1 MARQUEUR-SECRET-GRILLE-V1"
  echo "C2=$(det_commit "$d" "rh: policy and salary grid MSG-MIXTE-C2" "Carole Petit")"
  write "$d/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write'
  write "$d/dev/choix-tech.md" "ADR v1 MARQUEUR-DEV-V1"
  echo "C3=$(det_commit "$d" "dev: tech choices v1" "Bob Leroy")"
  write "$d/rh/direction/grille.md" "Salary grid v2 MARQUEUR-SECRET-GRILLE-V2"
  echo "C4=$(det_commit "$d" "direction: salary grid v2 MSG-CACHE-GRILLE-V2" "Carole Petit")"
  write "$d/company-brain/SKILL.md" "Skill v2 MARQUEUR-SKILL-V2"
  echo "C5=$(det_commit "$d" "skill: v2" "Etienne Durand")"
}
# Recreates upstream repository with reference dataset; exports C1..C5 and SEED_DIR.
setup_e2e() {
  local src="$WORK/seed" line
  rm -rf "$src"; reset_tick 0
  new_depot
  seed_e2e "$src" >"$WORK/seed.ids"
  while IFS= read -r line; do export "${line?}"; done <"$WORK/seed.ids"
  up_push "$src"
  SEED_DIR="$src"; export SEED_DIR
}
# Scenario start: reference dataset in upstream, fresh gateway (no rules in memory).
reset_depot() { setup_e2e; gateway_restart; wait_gateway; }
# Commit in reference clone and push straight to upstream. Prints its commit SHA.
advance() { # advance <tick> <message> <author>: call after write(s) in $SEED_DIR
  reset_tick "$1"; local c; c="$(det_commit "$SEED_DIR" "$2" "$3")"; up_push "$SEED_DIR"; echo "$c"
}
files_of() { git -C "$1" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//'; }

# ---------------------------------------------------------------------------
# Specification gap: logged and counted separately, never fails a run.
# ---------------------------------------------------------------------------
ECART_N=0
ecart() { # ecart <label> <spec says> <observed>
  ECART_N=$((ECART_N + 1))
  echo "  ${C_W}[SPEC GAP]${C_0}           $1"
  echo "      spec          : $2"
  echo "      observed      : $3"
}
finish() {
  local status kind
  if [ "$MUST_KO" -gt 0 ]; then status=FAIL
  elif [ "$OBS_KO" -gt 0 ]; then status=OBS-GAP
  else status=OK; fi
  if [ "$MUST_N" -gt 0 ] && [ "$OBS_N" -gt 0 ]; then kind="MUST HOLD + OBS"
  elif [ "$MUST_N" -gt 0 ]; then kind="MUST HOLD"
  else kind="OBSERVATION"; fi
  if [ -n "${RESULTS_FILE:-}" ]; then
    printf '%s|%s|%s|%s|%s/%s|%s/%s|%s\n' "$SC_ID" "$kind" "$status" "$SC_DESC" \
      $((MUST_N - MUST_KO)) "$MUST_N" $((OBS_N - OBS_KO)) "$OBS_N" "$ECART_N" >>"$RESULTS_FILE"
  fi
  echo "  -> $status (must hold: $((MUST_N - MUST_KO))/$MUST_N, matching observations: $((OBS_N - OBS_KO))/$OBS_N, spec gaps: $ECART_N)"
  [ "$OWN_ENV" = 1 ] && env_down
  cleanup_work
  [ "$MUST_KO" -eq 0 ]
  exit $?
}

# ---------------------------------------------------------------------------
# Mock OpenID Connect identity provider (idp service, issuer https://idp:8443).
# Built locally with openssl: test CA, certificate for "idp", RSA signing keys
# A, B (publishable) and C (never published). Tokens are signed on the host.
# ---------------------------------------------------------------------------
IDP_ISSUER="https://idp:8443"

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

# Writes public key <name> in JWK format (key ID = <name>).
idp_jwk() {
  local n
  n="$(openssl rsa -in "$IDP_DIR/keys/$1.pem" -noout -modulus 2>/dev/null | cut -d= -f2 | tr -d '\n' |
    perl -pe 's/([0-9A-F]{2})/chr hex $1/gie' | b64url)"
  printf '{"kty":"RSA","use":"sig","alg":"RS256","kid":"%s","n":"%s","e":"AQAB"}' "$1" "$n"
}
# idp_publish <name>... : keys published at jwks_uri.
idp_publish() {
  local k sep="" out='{"keys":['
  for k in "$@"; do out="$out$sep$(idp_jwk "$k")"; sep=","; done
  printf '%s]}' "$out" >"$IDP_DIR/www/jwks"
}

idp_files() {
  local d="$IDP_DIR" k
  rm -rf "$d"; mkdir -p "$d/tls" "$d/keys" "$d/www/.well-known"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=git-acl test CA" \
    -keyout "$d/tls/ca.key" -out "$d/tls/ca.pem" 2>/dev/null || return 1
  openssl req -newkey rsa:2048 -nodes -subj "/CN=idp" -keyout "$d/tls/idp.key" -out "$d/tls/idp.csr" 2>/dev/null || return 1
  printf 'subjectAltName=DNS:idp\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' >"$d/tls/ext"
  openssl x509 -req -in "$d/tls/idp.csr" -CA "$d/tls/ca.pem" -CAkey "$d/tls/ca.key" -CAcreateserial \
    -days 2 -extfile "$d/tls/ext" -out "$d/tls/idp.pem" 2>/dev/null || return 1
  for k in A B C; do openssl genrsa -out "$d/keys/$k.pem" 2048 2>/dev/null || return 1; done
  printf '{"issuer":"%s","jwks_uri":"%s/jwks","id_token_signing_alg_values_supported":["RS256"]}' \
    "$IDP_ISSUER" "$IDP_ISSUER" >"$d/www/.well-known/openid-configuration"
  idp_publish A
  cat >"$d/lighttpd.conf" <<'CONF'
server.document-root = "/idp/www"
server.port = 8443
server.username = "lighttpd"
server.groupname = "lighttpd"
server.modules = ( "mod_openssl" )
ssl.engine = "enable"
ssl.pemfile = "/idp/tls/idp.pem"
ssl.privkey = "/idp/tls/idp.key"
mimetype.assign = ( "" => "application/json" )
CONF
  chmod -R a+rX "$d"
}

# jwt_rs256 <key> <JSON payload> [announced kid]: RS256-signed token.
jwt_rs256() {
  local h p
  h="$(printf '{"alg":"RS256","typ":"JWT","kid":"%s"}' "${3:-$1}" | b64url)"
  p="$(printf '%s' "$2" | b64url)"
  printf '%s.%s.%s' "$h" "$p" "$(printf '%s.%s' "$h" "$p" | openssl dgst -sha256 -sign "$IDP_DIR/keys/$1.pem" -binary | b64url)"
}
# jwt_hs256 <secret-file> <JSON payload> <kid>: HMAC token (algorithm confusion test).
jwt_hs256() {
  local h p
  h="$(printf '{"alg":"HS256","typ":"JWT","kid":"%s"}' "$3" | b64url)"
  p="$(printf '%s' "$2" | b64url)"
  printf '%s.%s.%s' "$h" "$p" "$(printf '%s.%s' "$h" "$p" | openssl dgst -sha256 -mac HMAC -macopt "key:$(cat "$1")" -binary | b64url)"
}
# jwt_none <JSON payload>: unsigned token (alg: none).
jwt_none() {
  printf '%s.%s.' "$(printf '{"alg":"none","typ":"JWT","kid":"A"}' | b64url)" "$(printf '%s' "$1" | b64url)"
}
# Human token payload: claims_person <login> [extra or overridden JSON fields].
claims_person() {
  local now extra="${2:-}"; now="$(date +%s)"; [ -n "$extra" ] || extra='{}'
  jq -cn --arg iss "$IDP_ISSUER" --arg login "$1" --argjson now "$now" --argjson extra "$extra" \
    '{iss:$iss, aud:"gitacl-web", sub:("id-"+$login), iat:$now, exp:($now+3600),
      email:($login+"@acme.test"), email_verified:true, hd:"acme.test"} + $extra'
}

# "git as X": single place where the suite mints the identity presented to the gateway.
# token_for <login>: valid token from mock provider for <login>@acme.test
# (key A, always published). gw_url, gwv_url, pause_url, and basic_as call it so changing how
# identities are presented happens here without touching scenarios.
token_for() { jwt_rs256 A "$(claims_person "$1")"; }
# basic_as <login>: "user:password" for curl -u (token as password).
basic_as() { printf 'x:%s' "$(token_for "$1")"; }
wait_ready() { # wait_ready <url> [attempts]
  local i; for i in $(seq 1 "${2:-120}"); do curl -fs -o /dev/null "$1/ready" && return 0; sleep 0.5; done; return 1
}
