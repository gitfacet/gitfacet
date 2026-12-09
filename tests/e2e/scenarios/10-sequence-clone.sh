#!/usr/bin/env bash
# Suite exacte des appels HTTP d'un clone, lue dans les journaux de la passerelle et de josh.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 10 "DOIT TENIR + OBS" "Séquence d'un clone : requêtes client, requêtes passerelle → josh (toutes épinglées sur la même tête), récupérations josh → amont"
env_ensure
reset_depot
jlog() { "${COMPOSE[@]}" logs --no-color --no-log-prefix josh 2>/dev/null; }
# Nouveau commit : la passerelle n'a pas encore lu les règles de cette tête.
write "$SEED_DIR/dev/sequence.md" "séquence"
H="$(advance 20 "dev: séquence" "Bob Leroy")"
g0="$(gw_logs | wc -l)"; j0="$(jlog | wc -l)"
run git -c protocol.version=2 clone -q "$(gw_url alice)" "$WORK/c"
must "clone d'alice" 0 "$RC"
sleep 1
G="$(gw_logs | tail -n +$((g0 + 1)))"; J="$(jlog | tail -n +$((j0 + 1)))"
say "journal de la passerelle :"
printf '%s\n' "$G" | grep -E 'fetch|règles' | sed -E 's/^[^ ]+ +//; s/^/      /'
paths="$(printf '%s\n' "$J" | grep -oE 'url.path="?[^ "]*' | sed -E 's/url.path="?//')"
# josh répète les champs de la requête sur chaque ligne de journal : doublons consécutifs fusionnés.
SEQ="$(printf '%s\n' "$J" | grep 'url.path' | grep -oE 'http\.request\.method="?[A-Z]+|url.path="?[^ "]*' | paste - - \
  | sed -E "s/http\.request\.method=\"?//; s/url\.path=\"?//; s/$H/<H>/g" | uniq)"
say "requêtes reçues par josh, dans l'ordre (méthode, chemin ; <H> = tête de main) :"
printf '%s\n' "$SEQ" | sed 's/^/      /'
nf="$(printf '%s\n' "$J" | grep -c 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \[' || true)"
say "récupérations josh → amont pendant ce clone : $nf"
must "toute requête client relayée porte le filtre d'alice et la tête H" "0" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -vcE "user=alice head=$H filter=:" || true)"
must "josh ne reçoit aucune requête Git sans épinglage sur H" "" \
  "$(printf '%s\n' "$paths" | grep -E '^/private/depot\.git' | grep -v "^/private/depot\.git@$H" || true)"
must "requêtes relayées pour le clone (client en protocole v2, servi en v0 : une seule négociation)" "info/refs git-upload-pack" \
  "$(printf '%s\n' "$G" | grep ' fetch' | grep -oE 'rest=[^ ]*' | sed 's/rest=//' | tr '\n' ' ' | sed 's/ $//')"
must "règles lues une fois, à l'adresse épinglée sur H avec le filtre des fichiers de droits" "1" \
  "$(printf '%s\n' "$SEQ" | grep '@<H>:\[::\*\*/.permissions' | grep -c 'info/refs' || true)"
obs "interface de requêtes de josh : deux fois, pour l'annonce seulement (tête, puis historique des droits à H ; la demande d'objets suit l'annonce)" "2" \
  "$(printf '%s\n' "$SEQ" | grep -c 'graphql' || true)"
finish
