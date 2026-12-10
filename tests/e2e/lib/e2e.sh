# shellcheck shell=bash
# Bibliothèque du banc e2e. Réutilise tests/phase0/lib/common.sh (horloge déterministe,
# inspection des objets, DOIT TENIR / OBSERVATION) et remplace la partie Docker.
# Compatible bash 3.2 (macOS).

E2E_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Dossiers de travail sous le répertoire du banc (donc sous le répertoire personnel), ignorés par Git.
mkdir -p "$E2E_DIR/.work"
export TMPDIR="$E2E_DIR/.work"
# shellcheck disable=SC1091
. "$E2E_DIR/../phase0/lib/common.sh"
# shellcheck disable=SC1091
. "$E2E_DIR/versions.env"

# Nom du projet Docker Compose (et de l'image de la passerelle) : surchargeable pour faire
# tourner plusieurs bancs en même temps sur la même machine (GITACL_E2E_PROJECT=…).
PROJECT="${GITACL_E2E_PROJECT:-gitacl-e2e}"
export GITACL_E2E_PROJECT="$PROJECT"
# Fichiers du fournisseur d'identité simulé, propres à chaque projet.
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

# Adresse du dépôt par la passerelle pour une identité (nom d'utilisateur Basic ; mot de passe « x »).
# Le mot de passe est un jeton du fournisseur simulé (token_for, plus bas) ; le nom
# d'utilisateur (« x » par défaut, 2e argument) est ignoré par la passerelle.
gw_url() { echo "http://${2:-x}:$(token_for "$1")@127.0.0.1:${GW_PORT}/private/depot.git"; }
gwv_url() { echo "http://x:$(token_for "$1")@127.0.0.1:${GWV_PORT}/private/depot.git"; }

up_exec() { "${COMPOSE[@]}" exec -T upstream "$@"; }
up_git() { "${COMPOSE[@]}" exec -T -u lighttpd upstream git -C "$REPO_PATH" "$@"; }

# Écrit la branche (main par défaut) d'un dépôt local dans l'amont, directement (sans josh) :
# c'est « un commit poussé dans l'amont ». Le serveur amont n'est pas publié : paquet Git
# (bundle) passé par l'entrée standard de docker exec.
up_push() { # up_push <dossier> [référence locale] [référence amont]
  local d="$1" src="${2:-main}" dst="${3:-refs/heads/main}"
  git -C "$d" bundle create "$WORK/push.bundle" "$src" >/dev/null 2>&1
  "${COMPOSE[@]}" exec -T -u lighttpd upstream sh -c \
    "cat >/tmp/push.bundle && git -C $REPO_PATH fetch -q /tmp/push.bundle '+$src:$dst' && rm -f /tmp/push.bundle" <"$WORK/push.bundle"
}
new_depot() { up_exec new-repo private depot; }

# Attend la passerelle principale (josh vérifié durci, règles de la tête valides). La passerelle
# de comparaison, devant josh non durci, n'est jamais prête : elle refuse de démarrer (09).
wait_gateway() {
  local i
  for i in $(seq 1 120); do
    curl -fs -o /dev/null "$GATEWAY/ready" && return 0
    sleep 0.5
  done
  echo "passerelle pas prête" >&2; "${COMPOSE[@]}" logs --tail 30 passerelle >&2; return 1
}

env_up() {
  idp_files || return 1
  echo "Démarrage de l'environnement ($PROJECT, josh-proxy $JOSH_TAG, passerelle Rust de server/)..."
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --build --wait --quiet-pull >"$WORK/compose-up.log" 2>&1 || {
    cat "$WORK/compose-up.log" >&2; return 1; }
  resolve_ports
  # Jeu de données de référence, puis attente des passerelles (elles chargent les règles).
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

# Recrée la passerelle (conteneur neuf, donc règles en mémoire et dépôt des règles effacés).
# service_restart <service> : idem pour un autre service.
service_restart() {
  "${COMPOSE[@]}" rm -sf "$1" >/dev/null 2>&1
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --wait --no-deps "$1" >/dev/null 2>&1
  resolve_ports
}
gateway_restart() { service_restart passerelle; }
gw_logs() { "${COMPOSE[@]}" logs --no-color --no-log-prefix passerelle 2>/dev/null; }
# Dernier filtre journalisé par la passerelle pour une identité.
last_filter() { gw_logs | grep "user=$1 " | grep -o 'filter=[^ ]*' | tail -1 | cut -d= -f2-; }

# Relais HTTP local qui exécute une commande juste avant de transmettre la première demande
# d'objets (POST git-upload-pack) d'un clone : fait bouger main au milieu d'une opération.
# pause_proxy_start <commande> : exporte PAUSE_URL (même chemin que la passerelle) et PAUSE_LOG.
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
# Dépôt de démonstration réel. Le bundle est téléchargé une seule fois sur l'hôte,
# puis réinjecté dans l'amont Docker sans appel réseau lors des réinitialisations.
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
  echo "Téléchargement initial du bundle $DEMO_REPO_URL@$DEMO_REPO_REF" >&2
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
# Jeu de données, au format que la passerelle lit réellement (docs/permissions-spec.md v2).
# @all est intégré (toute personne authentifiée) : la racine est donc ouverte au groupe déclaré
# @employes, pour garder une personne hors de la racine. Chaque fichier porte un marqueur unique.
#   etienne : super-admin            alice : @employes + @dev, lit tout sauf rh/direction/
#   bob     : @dev seulement (hors @employes) : company-brain/ et dev/
#   claire  : @employes + @rh        carole : @employes + @rh + @rh-directors (lit rh/direction/)
#   agent-brain : company-brain/ seulement, nommément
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
  echo "C1=$(det_commit "$d" "init: règles et company-brain" "Etienne Durand")"
  write "$d/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n# MARQUEUR-RH-PERMS'
  write "$d/rh/politique-rh.md" "Politique RH v1 MARQUEUR-POLITIQUE-V1"
  write "$d/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-DIRECTION-PERMS'
  write "$d/rh/direction/grille.md" "Grille v1 MARQUEUR-SECRET-GRILLE-V1"
  echo "C2=$(det_commit "$d" "rh: politique et grille MSG-MIXTE-C2" "Carole Petit")"
  write "$d/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write'
  write "$d/dev/choix-tech.md" "ADR v1 MARQUEUR-DEV-V1"
  echo "C3=$(det_commit "$d" "dev: choix tech v1" "Bob Leroy")"
  write "$d/rh/direction/grille.md" "Grille v2 MARQUEUR-SECRET-GRILLE-V2"
  echo "C4=$(det_commit "$d" "direction: grille v2 MSG-CACHE-GRILLE-V2" "Carole Petit")"
  write "$d/company-brain/SKILL.md" "Skill v2 MARQUEUR-SKILL-V2"
  echo "C5=$(det_commit "$d" "skill: v2" "Etienne Durand")"
}
# Recrée le dépôt amont avec le jeu de référence ; exporte C1..C5 et SEED_DIR.
setup_e2e() {
  local src="$WORK/seed" line
  rm -rf "$src"; reset_tick 0
  new_depot
  seed_e2e "$src" >"$WORK/seed.ids"
  while IFS= read -r line; do export "${line?}"; done <"$WORK/seed.ids"
  up_push "$src"
  SEED_DIR="$src"; export SEED_DIR
}
# Début de scénario : jeu de référence dans l'amont, passerelle neuve (aucune règle en mémoire).
reset_depot() { setup_e2e; gateway_restart; wait_gateway; }
# Commit dans la copie de référence, écrit aussitôt dans l'amont. Affiche son identifiant.
advance() { # advance <tick> <message> <auteur> : à appeler après write(s) dans $SEED_DIR
  reset_tick "$1"; local c; c="$(det_commit "$SEED_DIR" "$2" "$3")"; up_push "$SEED_DIR"; echo "$c"
}
files_of() { git -C "$1" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ' | sed 's/ $//'; }

# ---------------------------------------------------------------------------
# Écart avec la spécification : consigné, compté à part, ne fait jamais échouer.
# ---------------------------------------------------------------------------
ECART_N=0
ecart() { # ecart <libellé> <ce que dit la spécification> <constaté>
  ECART_N=$((ECART_N + 1))
  echo "  ${C_W}[ÉCART SPEC]${C_0}         $1"
  echo "      spécification : $2"
  echo "      constaté      : $3"
}
finish() {
  local status kind
  if [ "$MUST_KO" -gt 0 ]; then status=ECHEC
  elif [ "$OBS_KO" -gt 0 ]; then status=ECART-OBS
  else status=OK; fi
  if [ "$MUST_N" -gt 0 ] && [ "$OBS_N" -gt 0 ]; then kind="DOIT TENIR + OBS"
  elif [ "$MUST_N" -gt 0 ]; then kind="DOIT TENIR"
  else kind="OBSERVATION"; fi
  if [ -n "${RESULTS_FILE:-}" ]; then
    printf '%s|%s|%s|%s|%s/%s|%s/%s|%s\n' "$SC_ID" "$kind" "$status" "$SC_DESC" \
      $((MUST_N - MUST_KO)) "$MUST_N" $((OBS_N - OBS_KO)) "$OBS_N" "$ECART_N" >>"$RESULTS_FILE"
  fi
  echo "  → $status (doit tenir : $((MUST_N - MUST_KO))/$MUST_N, observations conformes : $((OBS_N - OBS_KO))/$OBS_N, écarts à la spécification : $ECART_N)"
  [ "$OWN_ENV" = 1 ] && env_down
  cleanup_work
  [ "$MUST_KO" -eq 0 ]
  exit $?
}

# ---------------------------------------------------------------------------
# Faux fournisseur d'identité OpenID Connect (service idp, émetteur https://idp:8443).
# Tout est fabriqué ici avec openssl : autorité de test, certificat du nom « idp », clés de
# signature RSA A, B (publiables) et C (jamais publiée). Les jetons sont signés sur le poste.
# ---------------------------------------------------------------------------
IDP_ISSUER="https://idp:8443"

b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

# Écrit la clé publique <nom> au format JWK (identifiant de clé = <nom>).
idp_jwk() {
  local n
  n="$(openssl rsa -in "$IDP_DIR/keys/$1.pem" -noout -modulus 2>/dev/null | cut -d= -f2 | tr -d '\n' |
    perl -pe 's/([0-9A-F]{2})/chr hex $1/gie' | b64url)"
  printf '{"kty":"RSA","use":"sig","alg":"RS256","kid":"%s","n":"%s","e":"AQAB"}' "$1" "$n"
}
# idp_publish <nom>... : clés publiées à l'adresse jwks_uri.
idp_publish() {
  local k sep="" out='{"keys":['
  for k in "$@"; do out="$out$sep$(idp_jwk "$k")"; sep=","; done
  printf '%s]}' "$out" >"$IDP_DIR/www/jwks"
}

idp_files() {
  local d="$IDP_DIR" k
  rm -rf "$d"; mkdir -p "$d/tls" "$d/keys" "$d/www/.well-known"
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=autorite de test git-acl" \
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

# jwt_rs256 <clé> <charge JSON> [identifiant de clé annoncé] : jeton signé RS256.
jwt_rs256() {
  local h p
  h="$(printf '{"alg":"RS256","typ":"JWT","kid":"%s"}' "${3:-$1}" | b64url)"
  p="$(printf '%s' "$2" | b64url)"
  printf '%s.%s.%s' "$h" "$p" "$(printf '%s.%s' "$h" "$p" | openssl dgst -sha256 -sign "$IDP_DIR/keys/$1.pem" -binary | b64url)"
}
# jwt_hs256 <secret (fichier)> <charge JSON> <kid> : jeton HMAC (confusion d'algorithme).
jwt_hs256() {
  local h p
  h="$(printf '{"alg":"HS256","typ":"JWT","kid":"%s"}' "$3" | b64url)"
  p="$(printf '%s' "$2" | b64url)"
  printf '%s.%s.%s' "$h" "$p" "$(printf '%s.%s' "$h" "$p" | openssl dgst -sha256 -mac HMAC -macopt "key:$(cat "$1")" -binary | b64url)"
}
# jwt_none <charge JSON> : jeton sans signature (alg: none).
jwt_none() {
  printf '%s.%s.' "$(printf '{"alg":"none","typ":"JWT","kid":"A"}' | b64url)" "$(printf '%s' "$1" | b64url)"
}
# Charge d'un jeton de personne : claims_person <login> [champs JSON supplémentaires ou remplacés].
claims_person() {
  local now extra="${2:-}"; now="$(date +%s)"; [ -n "$extra" ] || extra='{}'
  jq -cn --arg iss "$IDP_ISSUER" --arg login "$1" --argjson now "$now" --argjson extra "$extra" \
    '{iss:$iss, aud:"gitacl-web", sub:("id-"+$login), iat:$now, exp:($now+3600),
      email:($login+"@acme.test"), email_verified:true, hd:"acme.test"} + $extra'
}

# « git en tant que X » : seul endroit où le banc fabrique l'identité présentée à la passerelle.
# token_for <identifiant> : jeton valide du fournisseur simulé pour <identifiant>@acme.test
# (clé A, toujours publiée). gw_url, gwv_url, pause_url et basic_as l'appellent : changer la
# façon de présenter une identité se fait ici, sans toucher aux scénarios.
token_for() { jwt_rs256 A "$(claims_person "$1")"; }
# basic_as <identifiant> : « utilisateur:mot de passe » pour curl -u (jeton en mot de passe).
basic_as() { printf 'x:%s' "$(token_for "$1")"; }
wait_ready() { # wait_ready <adresse> [essais]
  local i; for i in $(seq 1 "${2:-120}"); do curl -fs -o /dev/null "$1/ready" && return 0; sleep 0.5; done; return 1
}
