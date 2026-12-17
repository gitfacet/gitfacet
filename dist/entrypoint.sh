#!/bin/sh
# Entrypoint for the distributable git-acl image.
set -eu

umask 077

export GIT_CONFIG_NOSYSTEM=1
export GIT_CONFIG_GLOBAL=/dev/null

# Keep Git fetches and protocol handlers confined to advertised, local-safe data.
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

log() { printf 'entrypoint: %s\n' "$*" >&2; }
check_port() {
  case "$2" in
    '' | *[!0-9]*) log "invalid $1: '$2' (expected port 1 to 65535)"; exit 2 ;;
  esac
  if [ "${#2}" -gt 5 ] || [ "$2" -lt 1 ] || [ "$2" -gt 65535 ]; then
    log "invalid $1: '$2' (expected port 1 to 65535)"
    exit 2
  fi
}

if [ -z "${GITACL_LISTEN:-}" ] && [ -n "${PORT:-}" ]; then
  export GITACL_LISTEN="0.0.0.0:${PORT}"
fi
export GITACL_LISTEN="${GITACL_LISTEN:-0.0.0.0:8080}"
check_port "gateway listen port" "${GITACL_LISTEN##*:}"

if [ -z "${GITACL_REPO:-}" ] && [ -n "${GITHUB_REPO:-}" ]; then
  repo=$(printf '%s' "$GITHUB_REPO" | sed -e 's#^[a-zA-Z][a-zA-Z0-9+.-]*://[^/]*/##' \
    -e 's#^git@[^:]*:##' -e 's#/*$##' -e 's#\.git$##' -e 's#^/*##')
  export GITACL_REPO="$repo"
fi

if [ -z "${GITACL_UPSTREAM_TOKEN:-}" ] && [ -n "${GITHUB_TOKEN:-}" ]; then
  export GITACL_UPSTREAM_TOKEN="$GITHUB_TOKEN"
fi
export GITACL_UPSTREAM_URL="${GITACL_UPSTREAM_URL:-https://github.com}"

cache_dir="${GITACL_CACHE_DIR:-/cache}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"
for d in "$cache_dir" "$state_dir"; do
  mkdir -p "$d"
  if [ "$(stat -c %u "$d")" = "$(id -u)" ]; then
    chmod 0700 "$d"
  fi
done
export GITACL_CACHE_DIR="$cache_dir" GITACL_STATE_DIR="$state_dir"

exec /sbin/tini -- /usr/local/bin/git-acl-gateway
