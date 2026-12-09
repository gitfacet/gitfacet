#!/usr/bin/env bash
# Deux lectures de l'amont pendant qu'il bouge : les règles (cache, git fetch séparé) et la vue
# (josh, à la tête du moment) ne sont pas lues au même commit.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 08 "OBSERVATION" "Commit qui ajoute un secret ET restreint le dossier : pendant le cache, la vue de la nouvelle tête est servie avec les anciennes règles"
env_ensure
reset_depot

# Les règles de claire (lit rh/) sont chargées et en cache.
git ls-remote "$(gw_url claire)" >/dev/null 2>&1
# Un seul commit S : rh/ réservé à @rh-directors ET nouveau fichier secret dans rh/.
write "$SEED_DIR/rh/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-RH-PERMS'
write "$SEED_DIR/rh/licenciements.md" "Plan confidentiel MARQUEUR-SECRET-S"
S="$(advance 20 "rh: restreint aux directeurs + plan MSG-CACHE-S" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/fuite"
leak="$(list_markers "$WORK/fuite" 'MARQUEUR-SECRET-S|MSG-CACHE-S')"
obs "claire clone dans la fenêtre du cache (< 5 s) : contenu ajouté par S, qui le lui interdit" \
  "fuite : MARQUEUR-SECRET-S MSG-CACHE-S" "$([ -n "$leak" ] && echo "fuite : ${leak% }" || echo "rien reçu")"
ecart "règles lues au même commit que la vue servie (design.md §3 et D20 : tête lue une fois, URL épinglée @<commit>)" \
  "le contenu de S n'est jamais servi avec des règles antérieures à S" \
  "règles en cache 5 s lues par un git fetch distinct ; vue josh non épinglée, à la tête du moment"
sleep $((TTL + 1))
run git clone -q "$(gw_url claire)" "$WORK/apres"
obs "après le délai : la restriction s'applique (rh/ caché à claire, présent et passé)" "" \
  "$(list_markers "$WORK/apres" 'MARQUEUR-SECRET-S|MSG-CACHE-S|MARQUEUR-POLITIQUE')"
finish
