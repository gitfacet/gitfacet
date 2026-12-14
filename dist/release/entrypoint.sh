#!/bin/sh
# Entrypoint for the distributable git-acl image (dist/Dockerfile).
#
# Composed mode:   GITACL_JOSH_URL set -> only the gateway runs, in front of that josh-proxy
#                  (which must be hardened the same way; the gateway checks this).
# All-in-one mode: otherwise -> the gateway starts and supervises one hardened josh-proxy through
#                  JoshPool. tini is PID 1, reaps orphaned children, and forwards signals to git-acl-gateway.
#
# Script-specific variables (all optional):
#   JOSH_REMOTE         josh-proxy upstream           (default https://github.com)
#   JOSH_POOL_CACHE_DIR josh-proxy cache directory    (default /tmp/josh-data)
#   PORT                host-assigned port            (-> GITACL_LISTEN=0.0.0.0:$PORT)
#   GITHUB_REPO         alias for GITACL_REPO         (owner/repo or GitHub URL)
#   GITHUB_TOKEN        alias for GITACL_UPSTREAM_TOKEN
set -eu
# Files and directories created here are readable only by the container user (SEC-20).
umask 077

log() { printf 'entrypoint: %s\n' "$*" >&2; }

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
  exec /sbin/tini -- /usr/local/bin/git-acl-gateway
fi

# --- All-in-one mode. ---
cache_dir="${JOSH_POOL_CACHE_DIR:-/tmp/josh-data}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"
listen="${GITACL_LISTEN:-0.0.0.0:${PORT:-8080}}"
listen_port="${listen##*:}"
check_port "gateway listen port" "$listen_port"

# Managed josh reads the private loopback reference service. Preserve the real upstream before
# replacing JOSH_REMOTE so the gateway can still synchronize and write to GitHub directly.
export GITACL_UPSTREAM_URL="${GITACL_UPSTREAM_URL:-${JOSH_REMOTE:-https://github.com}}"
reference_port="${GITACL_REFERENCE_PORT:-18001}"
case "$reference_port" in
  '' | *[!0-9]*) log "invalid GITACL_REFERENCE_PORT: '$reference_port' (expected port 0 to 65535)"; exit 2 ;;
esac
if [ "${#reference_port}" -gt 5 ] || [ "$reference_port" -gt 65535 ]; then
  log "invalid GITACL_REFERENCE_PORT: '$reference_port' (expected port 0 to 65535)"
  exit 2
fi
export GITACL_REFERENCE_PORT="$reference_port"
export JOSH_REMOTE="http://127.0.0.1:${reference_port}"

mkdir -p "$cache_dir" "$state_dir"
chmod 0700 "$cache_dir" "$state_dir"
export JOSH_POOL_CACHE_DIR="$cache_dir"
export JOSH_POOL_MAX_WORKERS="${JOSH_POOL_MAX_WORKERS:-1}"
log "starting git-acl-gateway with JoshPool (max workers $JOSH_POOL_MAX_WORKERS, cache $cache_dir)"
exec /sbin/tini -- /usr/local/bin/git-acl-gateway
