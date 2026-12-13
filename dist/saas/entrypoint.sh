#!/bin/sh
# Entrypoint for the SaaS image (dist/Dockerfile.saas).
#
# Does not spawn josh-proxy: the gitfacet-saas gateway spawns one josh-proxy per active
# workspace itself (JOSH_POOL_*). This script:
#   1. started as root (Railway mounts volumes as root): prepares the josh cache
#      ($JOSH_POOL_CACHE_DIR, default /cache/josh) and state directory for user git
#      (UID/GID 2001), then drops privileges via su-exec;
#   2. started directly as git (--user 2001:2001): launches the gateway as-is.
# In both cases, tini (already UID 2001) replaces this script as PID 1 and runs the gateway:
# it reaps orphaned git processes left behind by stopped josh-proxy instances (otherwise they
# would remain zombies until the process limit).
set -eu
umask 077

log() { printf 'entrypoint: %s\n' "$*" >&2; }

GIT_UID=2001
GIT_GID=2001
cache_dir="${JOSH_POOL_CACHE_DIR:-/cache/josh}"
reference_dir="${GITACL_REFERENCE_DIR:-/cache/reference}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"

# Absolute paths only, never symlinks (the volume is handed to user git).
for d in "$cache_dir" "$reference_dir" "$state_dir"; do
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
  # Only the root directory is chowned, and only if not already owned by git: subdirectories
  # were created by git on a previous boot (a fresh Railway volume is owned by root). chmod
  # before chown, while still owned by root: only CAP_CHOWN, CAP_SETUID, and CAP_SETGID are
  # required (--cap-drop=ALL works).
  for d in "$cache_dir" "$reference_dir" "$state_dir"; do
    mkdir -p "$d"
    if [ "$(stat -c %u "$d")" != "$GIT_UID" ]; then
      chmod 0700 "$d"
      chown "$GIT_UID:$GIT_GID" "$d"
    fi
  done
  export HOME=/home/git
  exec su-exec "$GIT_UID:$GIT_GID" /sbin/tini -g -- /usr/local/bin/gitfacet-saas "$@"
fi

if [ "$(id -u)" != "$GIT_UID" ]; then
  log "unexpected user $(id -u): gateway runs as root (then git) or as git ($GIT_UID)"
fi
exec /sbin/tini -g -- /usr/local/bin/gitfacet-saas "$@"
