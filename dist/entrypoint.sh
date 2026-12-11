#!/bin/sh
# Entrypoint for the distributable git-acl image (dist/Dockerfile).
#
# Composed mode:   GITACL_JOSH_URL set -> only the gateway runs, in front of that josh-proxy
#                  (which must be hardened the same way; the gateway checks this).
# All-in-one mode: otherwise -> hardened josh-proxy listens locally on JOSH_INTERNAL_PORT, the
#                  gateway listens on PORT (Railway) or GITACL_LISTEN, and this script
#                  supervises both: if either exits, the other is stopped and the container exits.
#                  The gateway maintains josh's internal repo packs itself (GITACL_JOSH_DIR,
#                  GITACL_REPACK_SOFT_PACKS / GITACL_REPACK_HARD_PACKS thresholds).
#
# Script-specific variables (all optional):
#   JOSH_REMOTE         josh-proxy upstream           (default https://github.com)
#   JOSH_INTERNAL_PORT  local josh-proxy port         (default 18000)
#   JOSH_LOCAL_DIR      josh-proxy cache directory    (default /tmp/josh-data)
#   PORT                host-assigned port            (-> GITACL_LISTEN=0.0.0.0:$PORT)
#   GITHUB_REPO         alias for GITACL_REPO         (owner/repo or GitHub URL)
#   GITHUB_TOKEN        alias for GITACL_UPSTREAM_TOKEN
set -eu
# Files and directories created here are readable only by the container user (SEC-20).
umask 077

log() { printf 'entrypoint: %s\n' "$*" >&2; }

# Stop signals are handled from the start (this script is PID 1 in all-in-one mode: a signal
# without a handler would be ignored). Before the children exist, a signal stops what was
# started and exits 0; afterwards, it starts the drain below (#84).
josh_pid=''
gw_pid=''
signalled=0
# Shutdown order (#84): the gateway first (TERM: it refuses new connections and lets requests
# in flight finish, for at most GITACL_DRAIN_SECS, default 30 s), josh-proxy only once the
# gateway has exited, since the requests being drained still read from it. The host's delay
# between the stop signal and a forced kill must be at least GITACL_DRAIN_SECS plus a few
# seconds. TERM rather than INT: a background process of a non-interactive shell starts with
# INT ignored, so an INT sent before the gateway sets up its own handling would be lost.
stop_gateway() { [ -z "$gw_pid" ] || kill -TERM "$gw_pid" 2>/dev/null || true; }
# Waits for a child and sets `status` to its exit code. `wait` comes first: a child that has
# already exited no longer answers `kill -0`, but its status is kept until `wait` collects it.
# A trap interrupts `wait` early (status above 128 while the child still runs): wait again.
wait_exit() {
  status=0
  while :; do
    if wait "$1" 2>/dev/null; then status=0; else status=$?; fi
    kill -0 "$1" 2>/dev/null || break
  done
}
# josh-proxy gets TERM, then KILL if it is still running 5 s later.
stop_josh() {
  [ -n "$josh_pid" ] || return 0
  kill -TERM "$josh_pid" 2>/dev/null || return 0
  ( sleep 5; kill -KILL "$josh_pid" 2>/dev/null && log "josh-proxy ignored TERM: killed" ) &
  watchdog=$!
  wait_exit "$josh_pid"
  kill "$watchdog" 2>/dev/null || true
}
# shellcheck disable=SC2329 # invoked by the trap below
on_signal() {
  signalled=1
  if [ -n "$gw_pid" ]; then
    stop_gateway
  else
    log "shutdown requested during startup"
    stop_josh
    exit 0
  fi
}
trap on_signal TERM INT

# Git hardening, always exported: forbids fetching unadvertised objects by SHA (otherwise a
# client could read hidden files), disables HTTP redirects, disables file:// and ext::
# protocols (SEC-21).
# josh-proxy inherits this; the gateway refuses to start in front of an unhardened josh.
export GIT_CONFIG_COUNT=6
export GIT_CONFIG_KEY_0=uploadpack.allowAnySHA1InWant
export GIT_CONFIG_VALUE_0=false
export GIT_CONFIG_KEY_1=uploadpack.allowReachableSHA1InWant
export GIT_CONFIG_VALUE_1=false
export GIT_CONFIG_KEY_2=uploadpack.allowTipSHA1InWant
export GIT_CONFIG_VALUE_2=false
export GIT_CONFIG_KEY_3=http.followRedirects
export GIT_CONFIG_VALUE_3=false
export GIT_CONFIG_KEY_4=protocol.file.allow
export GIT_CONFIG_VALUE_4=never
export GIT_CONFIG_KEY_5=protocol.ext.allow
export GIT_CONFIG_VALUE_5=never

# Port: digits only, 1 to 65535; otherwise exit with code 2.
check_port() {
  case "$2" in
    '' | *[!0-9]*) log "invalid $1: '$2' (expected port 1 to 65535)"; exit 2 ;;
  esac
  if [ "${#2}" -gt 5 ] || [ "$2" -lt 1 ] || [ "$2" -gt 65535 ]; then
    log "invalid $1: '$2' (expected port 1 to 65535)"
    exit 2
  fi
}

# Host-assigned port (Railway sets PORT).
if [ -z "${GITACL_LISTEN:-}" ] && [ -n "${PORT:-}" ]; then
  export GITACL_LISTEN="0.0.0.0:${PORT}"
fi

# Repository: accepts owner/repo, https://github.com/owner/repo(.git), or git@github.com:owner/repo.git.
if [ -z "${GITACL_REPO:-}" ] && [ -n "${GITHUB_REPO:-}" ]; then
  repo=$(printf '%s' "$GITHUB_REPO" | sed -e 's#^[a-zA-Z][a-zA-Z0-9+.-]*://[^/]*/##' \
    -e 's#^git@[^:]*:##' -e 's#/*$##' -e 's#\.git$##' -e 's#^/*##')
  export GITACL_REPO="$repo"
fi

# Upstream service token.
if [ -z "${GITACL_UPSTREAM_TOKEN:-}" ] && [ -n "${GITHUB_TOKEN:-}" ]; then
  export GITACL_UPSTREAM_TOKEN="$GITHUB_TOKEN"
fi

# --- Composed mode: external josh-proxy. ---
if [ -n "${GITACL_JOSH_URL:-}" ]; then
  if [ -n "${GITACL_LISTEN:-}" ]; then
    check_port "GITACL_LISTEN port" "${GITACL_LISTEN##*:}"
  fi
  exec /usr/local/bin/git-acl-gateway
fi

# --- All-in-one mode. ---
josh_port="${JOSH_INTERNAL_PORT:-18000}"
josh_dir="${JOSH_LOCAL_DIR:-/tmp/josh-data}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"
listen="${GITACL_LISTEN:-0.0.0.0:${PORT:-8080}}"
listen_port="${listen##*:}"
check_port JOSH_INTERNAL_PORT "$josh_port"
check_port "gateway listen port" "$listen_port"
if [ -n "${JOSH_MAX_PACKS:-}" ]; then
  log "JOSH_MAX_PACKS is ignored: the gateway repacks packs itself (GITACL_REPACK_SOFT_PACKS)"
fi

if [ "$josh_port" = "$listen_port" ]; then
  log "JOSH_INTERNAL_PORT ($josh_port) must differ from the gateway port ($listen_port)"
  exit 2
fi

mkdir -p "$josh_dir" "$state_dir"
chmod 0700 "$josh_dir" "$state_dir"

# josh-proxy with no gateway secrets in its environment (SEC-21). When an upstream token is
# set, josh requires auth (SEC-16): the gateway sends it on every call.
set -- --local "$josh_dir" --remote "${JOSH_REMOTE:-https://github.com}" --port "$josh_port" --gc
if [ -n "${GITACL_UPSTREAM_TOKEN:-}" ]; then
  set -- "$@" --require-auth
fi
env -u GITACL_UPSTREAM_TOKEN -u GITHUB_TOKEN -u OIDC_CLI_CLIENT_SECRET -u INTERNAL_API_SECRET \
  /usr/bin/josh-proxy "$@" &
josh_pid=$!
log "hardened josh-proxy started (pid $josh_pid, port $josh_port -> ${JOSH_REMOTE:-https://github.com})"
log "josh-proxy listens on all interfaces, port $josh_port: publish only the gateway port"

export GITACL_JOSH_URL="http://127.0.0.1:${josh_port}"
# Josh directory: the gateway counts and repacks its packs (#16), never interrupting an
# in-progress write.
export GITACL_JOSH_DIR="$josh_dir"
/usr/local/bin/git-acl-gateway &
gw_pid=$!
log "git-acl-gateway started (pid $gw_pid, listening on $listen)"

# Supervision without `wait -n` (absent in POSIX sh): short interruptible sleep.
while [ "$signalled" = 0 ] && kill -0 "$josh_pid" 2>/dev/null && kill -0 "$gw_pid" 2>/dev/null; do
  sleep 1 &
  wait $! 2>/dev/null || true
done

if [ "$signalled" = 1 ]; then
  log "shutdown requested: draining the gateway, then stopping josh-proxy"
  wait_exit "$gw_pid"
  gw_status=$status
  stop_josh
  # Exit code of the gateway: 0 only if it drained and exited cleanly. 143 (killed by TERM)
  # means the signal arrived before the gateway set up its own handling, during its startup:
  # nothing was in flight, so this is a clean stop.
  if [ "$gw_status" = 143 ]; then
    log "git-acl-gateway stopped during its startup"
    gw_status=0
  fi
  [ "$gw_status" = 0 ] || log "git-acl-gateway exited with code $gw_status during shutdown"
  exit "$gw_status"
fi

# One process exited on its own: abnormal (even with code 0), stop the other one and exit
# non-zero so the host restarts the container.
if kill -0 "$gw_pid" 2>/dev/null; then
  first=josh-proxy
  first_pid=$josh_pid
else
  first=git-acl-gateway
  first_pid=$gw_pid
fi
wait_exit "$first_pid"
rc=$status
log "$first exited (code $rc); stopping the other process"
stop_gateway
wait_exit "$gw_pid"
stop_josh
[ "$rc" = 0 ] && rc=1
exit "$rc"
