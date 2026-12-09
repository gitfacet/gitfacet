#!/usr/bin/env bash
# Chaque identité clone par la passerelle avec son seul nom et reçoit exactement sa vue,
# calculée par la passerelle à partir des fichiers de droits (aucun filtre écrit ici).
. "$(dirname "$0")/../lib/e2e.sh"
scenario 01 "DOIT TENIR + OBS" "Six identités clonent par la passerelle : vue exacte, aucun objet caché, objet caché refusé par identifiant"
env_ensure
reset_depot

# vue <identité> <fichiers attendus> <marqueurs interdits (regex)>
vue() {
  local who="$1" want="$2" bad="$3" dir="$WORK/v-$1"
  run git clone -q "$(gw_url "$who")" "$dir"
  must "$who : clone" 0 "$RC"
  must "$who : fichiers de la vue" "$want" "$(files_of "$dir")"
  [ -n "$bad" ] && must "$who : aucun objet caché (contenus, noms, messages)" "" "$(list_markers "$dir" "$bad")"
  say "$who : filtre calculé par la passerelle = $(last_filter "$who")"
}
CACHE_DIRECTION='MARQUEUR-SECRET-GRILLE|MARQUEUR-DIRECTION-PERMS|MSG-CACHE-GRILLE|grille\.md'
vue etienne ".org/admins.yaml .org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/direction/.permissions rh/direction/grille.md rh/politique-rh.md" ""
must "etienne (super-admin) : même tête que l'amont (vue non filtrée)" "$(up_git rev-parse main)" "$(git -C "$WORK/v-etienne" rev-parse HEAD)"
vue alice ".org/admins.yaml .org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/politique-rh.md" "$CACHE_DIRECTION"
vue carole ".org/admins.yaml .org/groups/dev.yaml .org/groups/employes.yaml .org/groups/rh-directors.yaml .org/groups/rh.yaml .permissions company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md rh/.permissions rh/direction/.permissions rh/direction/grille.md rh/politique-rh.md" ""
vue bob "company-brain/.permissions company-brain/SKILL.md dev/.permissions dev/choix-tech.md" \
  "$CACHE_DIRECTION|MARQUEUR-POLITIQUE|MARQUEUR-RH-PERMS|MARQUEUR-PERMS-RACINE|admins\.yaml"
# agent-brain : la brique d'identité oidc ne rend que des personnes (identifiant sans préfixe
# agent-) ; un agent n'obtient aucune identité. Format des agents à trancher : consigné en écart.
ecart "agent désigné dans les droits : lit son dossier (identite, agents)" "agent-brain lit company-brain/" \
  "jeton de agent-brain@acme.test → HTTP $(curl -s -o /dev/null -w '%{http_code}' -u "$(basic_as agent-brain)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "bob : le message du commit qui ne touchait que rh/ est absent" "" \
  "$(all_messages "$WORK/v-bob" | grep -E 'rh: politique' || true)"
obs "alice : message d'un commit mixte (rh/ visible + rh/direction/ caché), gardé tel quel" "MSG-MIXTE-C2" \
  "$(list_markers "$WORK/v-alice" 'MSG-MIXTE-C2' | sed 's/ $//')"

# Objet caché demandé par son identifiant, à travers la passerelle (josh durci).
SECRET="$(up_git rev-parse main:rh/direction/grille.md)"
run git -C "$WORK/v-alice" fetch -q origin "$SECRET"
must "alice : blob caché demandé par son identifiant à travers la passerelle → refusé" "refus" \
  "$([ "$RC" != 0 ] && echo refus || echo "obtenu")"
must "alice : le blob caché n'est pas dans son dépôt" "absent" \
  "$(git -C "$WORK/v-alice" cat-file -e "$SECRET" 2>/dev/null && echo présent || echo absent)"
say "preuve : $(grep1 'not our ref|error|fatal')"

# Écarts de forme avec la spécification du MVP (constatés, non corrigés).
ecart "chemin caché écrit avec barre finale dans l'exclusion (D23)" ":exclude[::rh/direction] (sans barre finale)" "$(last_filter alice)"
ecart ".org/ visible par toute personne humaine (resolution-droits, « Droits sur .org »)" \
  "bob (personne hors @employes) voit .org/" "bob ne voit pas .org/ : $(files_of "$WORK/v-bob" | grep -c '\.org/' || true) fichier"
ecart "agent jamais lecteur de .org/, @all n'inclut pas les agents" "notion d'agent (.org/agents.yaml)" \
  "aucune notion d'agent : agent-brain est un nom comme un autre, il recevrait .org/ s'il était dans employes.yaml"
obs "forme des filtres produits (droits de la tête seule, appliqués à tout l'historique)" \
  "filtre statique, aucun :rev" "$(gw_logs | grep -q 'rev(' && echo 'contient :rev' || echo 'filtre statique, aucun :rev')"
finish
