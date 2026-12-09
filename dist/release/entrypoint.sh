#!/bin/sh
# Point d'entrée de l'image distribuable git-acl (dist/Dockerfile).
#
# Mode composé   : GITACL_JOSH_URL défini → seule la passerelle tourne, devant ce josh-proxy
#                  (qui doit être durci de la même façon ; la passerelle le vérifie).
# Mode tout-en-un : sinon → josh-proxy durci écoute en local sur JOSH_INTERNAL_PORT, la
#                  passerelle écoute sur PORT (Railway) ou GITACL_LISTEN, et ce script les
#                  surveille : si l'un s'arrête, l'autre est arrêté et le conteneur sort.
#
# Variables propres à ce script (toutes facultatives) :
#   JOSH_REMOTE         amont de josh-proxy           (défaut https://github.com)
#   JOSH_INTERNAL_PORT  port local de josh-proxy      (défaut 18000)
#   JOSH_LOCAL_DIR      cache de josh-proxy           (défaut /tmp/josh-data)
#   PORT                port imposé par l'hébergeur   (→ GITACL_LISTEN=0.0.0.0:$PORT)
#   GITHUB_REPO         alias de GITACL_REPO          (owner/repo ou URL GitHub)
#   GITHUB_TOKEN        alias de GITACL_UPSTREAM_TOKEN
set -eu

log() { printf 'entrypoint: %s\n' "$*" >&2; }

# Durcissement Git, toujours exporté : interdit de demander un objet par son empreinte hors
# des références annoncées (sinon un client pourrait lire un fichier qu'il ne voit pas).
# josh-proxy en hérite ; la passerelle refuse de démarrer devant un josh non durci.
export GIT_CONFIG_COUNT=3
export GIT_CONFIG_KEY_0=uploadpack.allowAnySHA1InWant
export GIT_CONFIG_VALUE_0=false
export GIT_CONFIG_KEY_1=uploadpack.allowReachableSHA1InWant
export GIT_CONFIG_VALUE_1=false
export GIT_CONFIG_KEY_2=uploadpack.allowTipSHA1InWant
export GIT_CONFIG_VALUE_2=false

# Port imposé par l'hébergeur (Railway fournit PORT).
if [ -z "${GITACL_LISTEN:-}" ] && [ -n "${PORT:-}" ]; then
  export GITACL_LISTEN="0.0.0.0:${PORT}"
fi

# Dépôt : accepte owner/repo, https://github.com/owner/repo(.git) ou git@github.com:owner/repo.git.
if [ -z "${GITACL_REPO:-}" ] && [ -n "${GITHUB_REPO:-}" ]; then
  repo=$(printf '%s' "$GITHUB_REPO" | sed -e 's#^[a-zA-Z][a-zA-Z0-9+.-]*://[^/]*/##' \
    -e 's#^git@[^:]*:##' -e 's#/*$##' -e 's#\.git$##' -e 's#^/*##')
  export GITACL_REPO="$repo"
fi

# Jeton de service vers l'amont.
if [ -z "${GITACL_UPSTREAM_TOKEN:-}" ] && [ -n "${GITHUB_TOKEN:-}" ]; then
  export GITACL_UPSTREAM_TOKEN="$GITHUB_TOKEN"
fi

# --- Mode composé : josh-proxy fourni à part. ---
if [ -n "${GITACL_JOSH_URL:-}" ]; then
  exec /usr/local/bin/git-acl-gateway
fi

# --- Mode tout-en-un. ---
josh_port="${JOSH_INTERNAL_PORT:-18000}"
josh_dir="${JOSH_LOCAL_DIR:-/tmp/josh-data}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"
listen="${GITACL_LISTEN:-0.0.0.0:${PORT:-8080}}"
listen_port="${listen##*:}"

if [ "$josh_port" = "$listen_port" ]; then
  log "JOSH_INTERNAL_PORT ($josh_port) doit différer du port de la passerelle ($listen_port)"
  exit 2
fi

mkdir -p "$josh_dir" "$state_dir"

/usr/bin/josh-proxy --local "$josh_dir" --remote "${JOSH_REMOTE:-https://github.com}" \
  --port "$josh_port" --gc &
josh_pid=$!
log "josh-proxy durci démarré (pid $josh_pid, 127.0.0.1:$josh_port → ${JOSH_REMOTE:-https://github.com})"

export GITACL_JOSH_URL="http://127.0.0.1:${josh_port}"
/usr/local/bin/git-acl-gateway &
gw_pid=$!
log "git-acl-gateway démarrée (pid $gw_pid, écoute $listen)"

# Arrêt demandé : la passerelle ne s'arrête proprement que sur INT (elle attend la fin des
# requêtes en cours), d'où INT pour elle ; TERM pour josh-proxy.
stop_all() {
  kill -INT "$gw_pid" 2>/dev/null || true
  kill -TERM "$josh_pid" 2>/dev/null || true
}
signalled=0
trap 'signalled=1; stop_all' TERM INT

# Surveillance sans `wait -n` (absent de sh POSIX) : courte attente interruptible par un signal.
while kill -0 "$josh_pid" 2>/dev/null && kill -0 "$gw_pid" 2>/dev/null; do
  sleep 1 &
  wait $! 2>/dev/null || true
done

if kill -0 "$gw_pid" 2>/dev/null; then
  first=josh-proxy
  first_pid=$josh_pid
else
  first=git-acl-gateway
  first_pid=$gw_pid
fi
rc=0
wait "$first_pid" 2>/dev/null || rc=$?
[ "$signalled" = 1 ] || log "$first s'est arrêté (code $rc) ; arrêt de l'autre processus"

stop_all
wait "$gw_pid" 2>/dev/null || true
wait "$josh_pid" 2>/dev/null || true

# Arrêt demandé par un signal : sortie normale. Sinon, l'arrêt d'un des deux processus est
# anormal (même avec le code 0) : sortie en erreur pour que l'hébergeur redémarre.
[ "$signalled" = 1 ] && exit 0
[ "$rc" = 0 ] && rc=1
exit "$rc"
