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
gw_url() { echo "http://$1:${2:-x}@127.0.0.1:${GW_PORT}/private/depot.git"; }
gwv_url() { echo "http://$1:x@127.0.0.1:${GWV_PORT}/private/depot.git"; }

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
  echo "Démarrage de l'environnement ($PROJECT, josh-proxy $JOSH_TAG, passerelle Rust de server/)..."
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --build --wait --quiet-pull >"$WORK/compose-up.log" 2>&1 || {
    cat "$WORK/compose-up.log" >&2; return 1; }
  resolve_ports
  # Jeu de données de référence, puis attente des passerelles (elles chargent les règles).
  setup_e2e
  wait_gateway
}
env_down() { "${COMPOSE[@]}" down -v --remove-orphans -t 3 >/dev/null 2>&1 || true; }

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
gateway_restart() {
  "${COMPOSE[@]}" rm -sf passerelle >/dev/null 2>&1
  COMPOSE_PROGRESS=plain BUILDKIT_PROGRESS=plain "${COMPOSE[@]}" up -d --wait passerelle >/dev/null 2>&1
  resolve_ports
}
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
pause_url() { echo "http://$1:x@127.0.0.1:${PAUSE_PORT}/private/depot.git"; }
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
# Jeu de données, au format que la passerelle lit réellement (docs/permissions-spec.md v2 :
# @all = .org/groups/all.yaml, files: accepté). Chaque fichier porte un marqueur unique.
#   etienne : super-admin            alice : @all + @dev, lit tout sauf rh/direction/
#   bob     : @dev seulement (hors @all) : company-brain/ et dev/
#   claire  : @all + @rh             carole : @all + @rh + @rh-directors (lit rh/direction/)
#   agent-brain : company-brain/ seulement, nommément
# ---------------------------------------------------------------------------
seed_e2e() {
  local d="$1"
  git init -q "$d"
  write "$d/.org/admins.yaml" $'version: 1\nadmins:\n  - etienne'
  write "$d/.org/groups/all.yaml" $'version: 1\nmembers:\n  - alice\n  - carole\n  - claire'
  write "$d/.org/groups/dev.yaml" $'version: 1\nmembers:\n  - alice\n  - bob'
  write "$d/.org/groups/rh.yaml" $'version: 1\nmembers:\n  - carole\n  - claire'
  write "$d/.org/groups/rh-directors.yaml" $'version: 1\nmembers:\n  - carole'
  write "$d/.permissions" $'version: 2\ngrants:\n  "@all": read\n# MARQUEUR-PERMS-RACINE'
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
