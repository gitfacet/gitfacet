#!/usr/bin/env bash
# Explorations de l'étape 0 sur josh-proxy r26.08.28 durci (questions a à f du README).
# Rejouable : démarre upstream + josh (josh publié sur 127.0.0.1 par compose.explore.yaml,
# pour l'interroger directement), affiche les commandes et les réponses réelles, détruit tout.
# Usage : tests/e2e/explorations.sh
set -u -o pipefail
export E2E_EXPLORE=1
. "$(dirname "$0")/lib/e2e.sh"
trap 'env_down; cleanup_work' EXIT
env_down
echo "Démarrage (upstream + josh durci publié pour l'exploration)..."
"${COMPOSE[@]}" up -d --build --wait --quiet-pull upstream josh >"$WORK/up.log" 2>&1 || { cat "$WORK/up.log"; exit 3; }
resolve_ports
J="$JOSH"                                   # http://svc:jeton@127.0.0.1:<port>, josh direct
FD=':[::.org/,::**/.permissions]'           # filtre « fichiers de droits seulement »
titre() { echo; echo "=== $*"; }
cmd() { echo "\$ $*"; }
# gq <requête> : POST GraphQL à josh, réponse JSON compacte.
gq() {
  local body; body="$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"
  curl -s -H 'content-type: application/json' --data-binary "{\"query\":\"$body\"}" "$J/~/graphql/private/depot.git" | tr -d '\n' | sed 's/  */ /g'
  echo
}
josh_fetches() { "${COMPOSE[@]}" logs --no-color josh 2>/dev/null | grep -c 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \['; }

setup_e2e
H="$(up_git rev-parse main)"
echo "dépôt amont /private/depot.git, tête $H ; commits C1..C5 = $C1 $C2 $C3 $C4 $C5"

titre "a. Tête d'origine de main"
cmd "git ls-remote <josh>/private/depot.git      (adresse sans filtre)"
git ls-remote "$J/private/depot.git"
cmd 'graphql { refs { name rev { hash } } }'
gq '{ refs { name rev { hash } } }'
cmd 'graphql { rev(at: "refs/heads/main") { hash } }'
gq '{ rev(at: "refs/heads/main") { hash } }'

titre "b. Filtre « fichiers de droits seulement »"
for f in '::**/.permissions' "$FD" '::*/.permissions' ':[::.org/,::.permissions]'; do
  cmd "graphql files de rev(at: H, filter: \"$f\")"
  gq "{ rev(at: \"$H\", filter: \"$f\") { hash files { path } } }"
done
cmd "git ls-remote <josh>/private/depot.git@<H>$FD.git      (adresse épinglée sur H)"
git ls-remote "$J/private/depot.git@$H$(enc_filter "$FD").git"
rm -rf "$WORK/d1"; git clone -q "$J/private/depot.git@$H$(enc_filter "$FD").git" "$WORK/d1"
echo "clone épinglé : fichiers = $(files_of "$WORK/d1") ; $(obj_count "$WORK/d1") objets, $(pack_bytes "$WORK/d1") octets de paquet"
rm -rf "$WORK/d2"; git clone -q "$J/private/depot.git$(enc_filter "$FD").git" "$WORK/d2"
echo "clone non épinglé (forme de la passerelle d'Étienne) : $(obj_count "$WORK/d2") objets, $(pack_bytes "$WORK/d2") octets"

titre "c. GraphQL : ce qu'on peut lire"
cmd 'graphql introspection : types et champs (arguments entre parenthèses)'
curl -s -H 'content-type: application/json' --data-binary '{"query":"{ __schema { types { name fields { name args { name } } } } }"}' \
  "$J/~/graphql/private/depot.git" | jq -r '.data.__schema.types[] | select(.fields != null and (.name | startswith("__") | not))
    | "  \(.name) : " + ([.fields[] | .name + (if (.args | length) > 0 then "(" + ([.args[].name] | join(",")) + ")" else "" end)] | join(" "))'
cmd 'texte d'"'"'un fichier à une révision, sans filtre'
gq "{ rev(at: \"$C2\") { file(path: \"rh/direction/.permissions\") { text } } }"
cmd "texte d'un fichier à une révision, avec filtre $FD (chemin dans la vue)"
gq "{ rev(at: \"$H\", filter: \"$FD\") { file(path: \"rh/.permissions\") { text } } }"
cmd 'historique non filtré : identifiants, fichiers changés'
gq '{ rev(at: "refs/heads/main") { history(limit: 2) { hash summary changedFiles { from { path } to { path } } } } }'
cmd 'renommage exact (git mv) : comment changedFiles le montre'
write "$SEED_DIR/rh/notes.md" "notes"; advance 30 "rh: notes" "Carole Petit" >/dev/null
git -C "$SEED_DIR" mv rh/notes.md rh/direction/notes.md; R="$(advance 31 "rh: notes déplacées" "Carole Petit")"
cmd "graphql rev(at: \"<identifiant $R, nouveau pour josh>\")"
gq "{ rev(at: \"$R\") { hash } }"
cmd 'graphql rev(at: "refs/heads/main") history(limit: 1) changedFiles'
gq '{ rev(at: "refs/heads/main") { hash history(limit: 1) { summary changedFiles { from { path hash } to { path hash } } } } }'
echo "(pas de champ « renommage » : une suppression et un ajout ; le même hash de contenu permet de les apparier)"
cmd 'history sans argument limit'
gq '{ rev(at: "refs/heads/main") { history { summary } } }'

titre "d. Fraîcheur : commit écrit directement dans l'amont"
n0="$(josh_fetches)"
gq '{ rev(at: "refs/heads/main") { hash } }' >/dev/null
echo "une requête GraphQL → $(( $(josh_fetches) - n0 )) récupération(s) depuis l'amont dans le journal de josh"
write "$SEED_DIR/dev/fraicheur.md" "frais"; NEW="$(advance 40 "dev: fraîcheur" "Bob Leroy")"
echo "nouvelle tête amont : $NEW"
cmd 'graphql immédiatement après'; gq '{ rev(at: "refs/heads/main") { hash } }'
write "$SEED_DIR/dev/fraicheur.md" "frais 2"; NEW2="$(advance 41 "dev: fraîcheur 2" "Bob Leroy")"
cmd "git ls-remote non filtré immédiatement après (tête $NEW2)"; git ls-remote "$J/private/depot.git" | head -1
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "@dev": write\n# fraîcheur 3'; NEW3="$(advance 42 "dev: droits modifiés (fraîcheur 3)" "Bob Leroy")"
cmd "git fetch de la vue $FD immédiatement après un commit qui change dev/.permissions (tête $NEW3)"
git -C "$WORK/d2" fetch -q origin 2>&1; echo "dernier commit de la vue des droits : $(git -C "$WORK/d2" log -1 --format=%s origin/main)"
n1="$(josh_fetches)"; git -C "$WORK/d2" fetch -q origin; n2="$(josh_fetches)"
echo "un git fetch (info/refs + upload-pack) → $((n2 - n1)) récupération(s) depuis l'amont"
n1="$(josh_fetches)"; sleep 15; n2="$(josh_fetches)"
echo "15 s sans requête → $((n2 - n1)) récupération(s) (pas de rafraîchissement de fond)"
echo "requêtes qui ont déclenché une récupération (url.path du journal de josh) :"
"${COMPOSE[@]}" logs --no-color josh 2>/dev/null | grep 'fetch_refs_from_url: josh_proxy: fetch_refs_from_url \[' \
  | grep -oE 'url.path=[^ ]*' | sed -E 's/@[0-9a-f]{40}/@<H>/; s/%[0-9A-F]{2}//g' | sort | uniq -c

titre "e. États des droits avec identifiants d'origine, en une requête GraphQL"
Q="{ rev(at: \\\"refs/heads/main\\\") { hash rev(filter: \\\"$FD\\\") { history(limit: 1000) { summary rev(original: true) { hash } changedFiles { to { path } from { path } } } } } }"
cmd "graphql $Q"
gq "{ rev(at: \"refs/heads/main\") { hash rev(filter: \"$FD\") { history(limit: 1000) { summary rev(original: true) { hash } } } } }"
echo "contrôle dans l'amont (git log des fichiers de droits, identifiants d'origine) :"
up_git log --format='%H %s' -- .org .permissions '*.permissions'

titre "f. Coût de la première passe"
mesure() { # mesure <libellé> : temps de la requête GraphQL complète et du git fetch de la vue des droits
  local t0 t1 i
  for i in 1 2 3; do
    t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    gq "{ rev(at: \"refs/heads/main\") { hash rev(filter: \"$FD\") { history(limit: 100000) { rev(original: true) { hash } files { path text } } } } }" >/dev/null
    t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
    echo "$1 GraphQL essai $i : $(echo "$t1 - $t0" | bc) s"
  done
  rm -rf "$WORK/f"; t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time')
  git clone -q "$J/private/depot.git$(enc_filter "$FD").git" "$WORK/f"
  t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); echo "$1 clone de la vue des droits : $(echo "$t1 - $t0" | bc) s"
  t0=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); git -C "$WORK/f" fetch -q origin
  t1=$(perl -MTime::HiRes=time -e 'printf "%.3f", time'); echo "$1 git fetch sans changement : $(echo "$t1 - $t0" | bc) s"
}
restart_josh() { "${COMPOSE[@]}" rm -sfv josh >/dev/null 2>&1; "${COMPOSE[@]}" up -d --wait josh >/dev/null 2>&1; resolve_ports; J="$JOSH"; }
restart_josh; mesure "petit dépôt, josh à froid :"; mesure "petit dépôt, à chaud :"
echo "construction du dépôt gonflé (seed_bulk, ~47 Mio, 250 commits) + règles..."
new_depot; rm -rf "$WORK/bulk"; seed_bulk "$WORK/bulk"
write "$WORK/bulk/.org/users.yaml" $'version: 2\nusers:\n  etienne:\n    admin: true\n    email: etienne@externe.example'
write "$WORK/bulk/.permissions" $'version: 2\ngrants:\n  "etienne": admin'
reset_tick 900; det_commit "$WORK/bulk" "règles" >/dev/null
up_push "$WORK/bulk"
restart_josh; mesure "dépôt gonflé, josh à froid :"; mesure "dépôt gonflé, à chaud :"
rm -rf "$WORK/f2"; git clone -q "$J/private/depot.git@$(up_git rev-parse main)$(enc_filter "$FD").git" "$WORK/f2"
echo "dépôt gonflé, vue des droits épinglée : $(obj_count "$WORK/f2") objets, $(pack_bytes "$WORK/f2") octets"
echo; echo "Fin des explorations."
