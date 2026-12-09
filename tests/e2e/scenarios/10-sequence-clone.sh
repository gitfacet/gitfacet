#!/usr/bin/env bash
# Suite exacte des appels HTTP d'un clone, lue dans les journaux de la passerelle et de josh.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 10 "DOIT TENIR + OBS" "Séquence d'un clone : requêtes client, requêtes passerelle → josh, récupérations josh → amont"
env_ensure
reset_depot
jlog() { "${COMPOSE[@]}" logs --no-color --no-log-prefix josh 2>/dev/null; }
sleep $((TTL + 1))   # cache des règles expiré : le clone déclenche aussi leur relecture
g0="$(gw_logs | wc -l)"; j0="$(jlog | wc -l)"
run git -c protocol.version=2 clone -q "$(gw_url alice)" "$WORK/c"
must "clone d'alice" 0 "$RC"
sleep 1
G="$(gw_logs | tail -n +$((g0 + 1)))"; J="$(jlog | tail -n +$((j0 + 1)))"
say "journal de la passerelle :"
printf '%s\n' "$G" | grep -E 'fetch|règles' | sed -E 's/^[^ ]+ +//; s/^/      /'
paths="$(printf '%s\n' "$J" | grep -oE 'url.path="?[^ "]*' | sed -E 's/url.path="?//')"
# josh répète les champs de la requête sur chaque ligne de journal : doublons consécutifs fusionnés.
say "requêtes reçues par josh, dans l'ordre (méthode, chemin) :"
printf '%s\n' "$J" | grep 'url.path' | grep -oE 'http\.request\.method="?[A-Z]+|url.path="?[^ "]*' | paste - - \
  | sed -E 's/http\.request\.method="?//; s/url\.path="?//' | uniq | sed 's/^/      /'
nf="$(printf '%s\n' "$J" | grep -c 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \[' || true)"
say "récupérations josh → amont pendant ce clone : $nf"
must "toute requête client relayée porte le filtre d'alice" "0" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -vc 'filter=:' || true)"
must "josh ne reçoit aucune requête sans filtre" "" \
  "$(printf '%s\n' "$paths" | grep -E '^/private/depot\.git/' || true)"
obs "requêtes relayées pour le clone (client en protocole v2, josh répond en v0 : une seule négociation)" "info/refs git-upload-pack" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -oE 'rest=[^ ]*' | sed 's/rest=//' | tr '\n' ' ' | sed 's/ $//')"
obs "relecture des règles : une requête josh avec le filtre des fichiers de droits" "oui" \
  "$(printf '%s\n' "$paths" | grep -q 'permissions' && echo oui || echo non)"
finish
