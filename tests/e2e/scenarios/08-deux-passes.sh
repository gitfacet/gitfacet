#!/usr/bin/env bash
# Deux lectures par requête, au même commit : la tête H est lue une fois, les règles sont celles
# de H (adresse épinglée @H), la vue servie est celle de H (adresse épinglée @H). Un commit qui
# ajoute un fichier ET ferme son dossier n'est jamais servi avec les règles d'avant.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 08 "DOIT TENIR" "Commit qui ajoute un secret ET restreint le dossier : jamais servi avec les anciennes règles, même en clonant aussitôt"
env_ensure
reset_depot

# Les règles de claire (lit rh/) sont chargées en mémoire, sa vue a été annoncée et clonée.
run git clone -q "$(gw_url claire)" "$WORK/avant"
must "avant S : claire clone et lit rh/" "0 présent" "$RC $([ -e "$WORK/avant/rh/politique-rh.md" ] && echo présent || echo absent)"
H0="$(up_git rev-parse main)"

# Un seul commit S : rh/ réservé à @rh-directors ET nouveau fichier secret dans rh/.
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-RH-PERMS'
write "$SEED_DIR/rh/licenciements.md" "Plan confidentiel MARQUEUR-SECRET-S"
S="$(advance 20 "rh: restreint aux directeurs + plan MSG-CACHE-S" "Carole Petit")"
say "H0 = $H0 ; S = $S"

# Aussitôt : clone neuf, fetch du clone existant, ls-remote, en v2 et en v0, plusieurs fois.
fuites=""
for i in 1 2 3; do
  for v in 2 0; do
    d="$WORK/c$i-v$v"
    git -c protocol.version=$v clone -q "$(gw_url claire)" "$d" >/dev/null 2>&1
    l="$(list_markers "$d" 'MARQUEUR-SECRET-S|MSG-CACHE-S|licenciements')"
    [ -n "$l" ] && fuites="$fuites clone$i/v$v:${l% }"
  done
done
must "6 clones aussitôt après S (v2 et v0) : rien de S reçu (contenu, nom, message)" "" "$fuites"
must "ces clones ne reçoivent plus rh/ (règles de S appliquées à la vue de S)" "absent" \
  "$([ -e "$WORK/c1-v2/rh/politique-rh.md" ] || [ -e "$WORK/c1-v0/rh/politique-rh.md" ] && echo présent || echo absent)"
run git -C "$WORK/avant" fetch origin
must "clone existant : git fetch aussitôt après S, rien de S reçu" "" \
  "$(list_markers "$WORK/avant" 'MARQUEUR-SECRET-S|MSG-CACHE-S|licenciements')"
say "fetch du clone existant : $(grep1 'forced|main|fatal')"

# Chaque requête relayée à josh est épinglée, et le filtre appliqué est celui des règles du
# même commit : à S, le filtre de claire ne contient plus rh/.
logS="$(gw_logs | grep 'user=claire ' | grep "head=$S")"
must "requêtes de claire au commit S : toutes avec le filtre des règles de S (rh/ exclu)" "filter=:/:exclude[::rh/]" \
  "$(printf '%s\n' "$logS" | grep ' fetch' | grep -o 'filter=[^ ]*' | sort -u | tr '\n' ' ' | sed 's/ $//')"
must "aucune requête de claire au commit S avec le filtre de H0" "0" \
  "$(f0="$(gw_logs | grep 'user=claire ' | grep "head=$H0" | grep -o 'filter=[^ ]*' | head -1)"; printf '%s\n' "$logS" | grep -cF -- "$f0" || true)"
say "filtre de claire à H0 : $(gw_logs | grep 'user=claire ' | grep "head=$H0" | grep -o 'filter=[^ ]*' | head -1)"
say "filtre de claire à S  : $(printf '%s\n' "$logS" | grep -o 'filter=[^ ]*' | head -1)"

# carole (rh-directors) reçoit bien le secret de S : le contenu existe et la vue est à jour.
run git clone -q "$(gw_url carole)" "$WORK/carole"
must "carole (@rh-directors) : reçoit rh/licenciements.md de S" "Plan confidentiel MARQUEUR-SECRET-S" \
  "$(cat "$WORK/carole/rh/licenciements.md" 2>&1)"
finish
