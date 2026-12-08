#!/usr/bin/env bash
# Stabilité des identifiants : indispensable pour un conteneur sans état.
. "$(dirname "$0")/../lib/common.sh"
scenario 09 "DOIT TENIR + OBS" "La même vue donne les mêmes identifiants de commit, même après redémarrage à vide de josh-proxy"
env_ensure
setup_standard_upstream s09

FA=':[::company-brain/,::dev/]'
FB=":~(history=\"no-splice\")[:rev(<$C6:[::company-brain/],_:[::company-brain/,::rh/]):exclude[::rh/private/]]"
heads() { # tête de la vue A et de la vue B, via un clone neuf
  local a b
  rm -rf "$WORK/a" "$WORK/b"
  git clone -q "$(view_url s09 "$FA")" "$WORK/a" && a="$(git -C "$WORK/a" rev-parse HEAD)"
  git clone -q "$(view_url s09 "$FB")" "$WORK/b" && b="$(git -C "$WORK/b" rev-parse HEAD)"
  echo "${a:-erreur} ${b:-erreur}"
}
say "vue A : $FA"
say "vue B : $FB"
h1="$(heads)"; h2="$(heads)"
must "deux demandes successives : mêmes identifiants" "$h1" "$h2"
josh_restart_clean
h3="$(heads)"
must "après redémarrage à vide de josh-proxy (cache effacé) : mêmes identifiants" "$h1" "$h3"
# Valeurs figées : l'amont est déterministe, donc ces identifiants ne doivent changer
# qu'avec une version de josh qui modifie le calcul (à surveiller lors d'une montée de version).
obs "identifiant de tête de la vue A" "0fc80e6fd4ec4e707a52a0295e2413bfacd16032" "${h3% *}"
obs "identifiant de tête de la vue B (coupure dans le temps + exclusion)" \
  "cc45e2bc4984a8f68d17a7375434659888d976ee" "${h3#* }"
finish
