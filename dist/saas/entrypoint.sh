#!/bin/sh
# Entrypoint for the SaaS image (dist/Dockerfile.saas).
# The image starts as root so a mounted /cache volume can be prepared before the gateway
# drops to UID/GID 2001. When started directly as git, it runs without a privilege transition.
set -eu
umask 077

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
GIT_UID=2001
GIT_GID=2001
cache_dir="${GITACL_CACHE_DIR:-/cache}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"

for d in "$cache_dir" "$state_dir"; do
  case "$d" in
    /*) ;;
    *) log "non-absolute path refused: '$d'"; exit 2 ;;
  esac
  if [ -L "$d" ]; then
    log "$d is a symlink: refused"
    exit 2
  fi
done

if [ "$(id -u)" = 0 ]; then
  for d in "$cache_dir" "$state_dir"; do
    mkdir -p "$d"
    if [ "$(stat -c %u "$d")" != "$GIT_UID" ] || [ "$(stat -c %g "$d")" != "$GIT_GID" ]; then
      chown "$GIT_UID:$GIT_GID" "$d"
    fi
    # Tighten mode as the target UID so containers without CAP_FOWNER succeed both when
    # cache_dir == state_dir and on restarts against an already UID-2001-owned volume.
    su-exec "$GIT_UID:$GIT_GID" chmod 0700 "$d"
  done
  export HOME=/home/git
  exec su-exec "$GIT_UID:$GIT_GID" /sbin/tini -g -- /usr/local/bin/gitfacet-saas "$@"
fi

if [ "$(id -u)" != "$GIT_UID" ]; then
  log "unexpected user $(id -u): gateway runs as root (then git) or as git ($GIT_UID)"
fi
exec /sbin/tini -g -- /usr/local/bin/gitfacet-saas "$@"
