#!/bin/sh
# Point d'entrée de l'image SaaS (dist/Dockerfile.saas).
#
# Ne lance pas josh-proxy : la passerelle gitfacet-saas lance elle-même un josh-proxy par
# espace de travail (JOSH_POOL_*). Ce script :
#   1. démarré en root (cas de Railway, qui monte les volumes en root) : prépare le cache de
#      josh ($JOSH_POOL_CACHE_DIR, défaut /cache/josh) et le dossier d'état pour l'utilisateur
#      git (UID/GID 2001), puis abandonne ses droits par su-exec ;
#   2. démarré directement en git (--user 2001:2001) : lance la passerelle telle quelle.
# Dans les deux cas, tini (déjà en UID 2001) remplace ce script comme processus n° 1 et lance
# la passerelle : il ramasse les processus git orphelins laissés par chaque josh-proxy arrêté,
# que la passerelle ne ramasse pas (ils resteraient zombies jusqu'à la limite de processus).
set -eu
umask 077

log() { printf 'entrypoint: %s\n' "$*" >&2; }

GIT_UID=2001
GIT_GID=2001
cache_dir="${JOSH_POOL_CACHE_DIR:-/cache/josh}"
state_dir="${GITACL_STATE_DIR:-/tmp/git-acl}"

# Chemins absolus seulement, jamais de lien symbolique (le volume est donné à git).
for d in "$cache_dir" "$state_dir"; do
  case "$d" in
    /*) ;;
    *) log "chemin non absolu refusé : « $d »"; exit 2 ;;
  esac
  if [ -L "$d" ]; then
    log "$d est un lien symbolique : refusé"
    exit 2
  fi
done

if [ "$(id -u)" = 0 ]; then
  # Seule la racine est reprise, et seulement si elle n'appartient pas déjà à git : les
  # sous-dossiers ont été créés par git lors d'un démarrage précédent (un volume neuf de
  # Railway appartient à root). chmod avant chown, sur un dossier encore à root : seules
  # CAP_CHOWN, CAP_SETUID et CAP_SETGID sont nécessaires (--cap-drop=ALL accepté).
  for d in "$cache_dir" "$state_dir"; do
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
  log "utilisateur $(id -u) inattendu : la passerelle tourne en root (puis git) ou en git ($GIT_UID)"
fi
exec /sbin/tini -g -- /usr/local/bin/gitfacet-saas "$@"
