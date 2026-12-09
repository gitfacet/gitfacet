#!/usr/bin/env bash
# Dossier ouvert à l'intérieur d'un dossier fermé, et exclusion puis ré-inclusion imbriquée.
. "$(dirname "$0")/../lib/common.sh"
scenario 15 "DOIT TENIR + OBS" "rh/public/ ouvert dans rh/ fermé, et rh/direction/notes-publiques/ rouvert dans rh/direction/ fermé"
env_ensure
setup_standard_upstream s15

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
reset_tick 9
write "$SEED_DIR/rh/public/charte.md" "Charte RH v1 MARQUEUR-RH-PUBLIC"
write "$SEED_DIR/rh/direction/plan.md" "Plan direction MARQUEUR-DIRECTION"
write "$SEED_DIR/rh/direction/notes-publiques/annonce.md" "Annonce MARQUEUR-NOTES-PUBLIQUES"
det_commit "$SEED_DIR" "rh: public, direction, notes publiques" "Carole Petit" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s15.git" main
RH_HIDDEN='MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS|DIRECTION)'

# --- (a) Bob lit company-brain/ et rh/public/, pas le reste de rh/.
FA=':[::company-brain/,::rh/public/]'
say "filtre (a) : $FA"
run git clone -q "$(view_url s15 "$FA")" "$WORK/a"; must "(a) clone" 0 "$RC"
must "(a) fichiers : rh/public/ à son vrai chemin, rien d'autre de rh/" "company-brain/SKILL.md rh/public/charte.md" "$(files "$WORK/a")"
must "(a) aucun contenu du reste de rh/ dans les objets" "" "$(list_markers "$WORK/a" "$RH_HIDDEN")"
must "(a) aucun nom de fichier voisin dans les arbres" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(\.permissions|grille-salaires.md|politique-rh.md|private|notes.md|direction|plan.md|notes-publiques|annonce.md)$' | tr '\n' ' ')"
must "(a) l'arbre rh/ ne contient que public" "public" "$(git -C "$WORK/a" ls-tree --name-only HEAD:rh | tr '\n' ' ' | sed 's/ $//')"
write "$WORK/a/rh/public/charte.md" "Charte RH v2 écrite par Bob"
write "$WORK/a/rh/public/faq.md" "FAQ écrite par Bob"
before="$(up_git git s15 rev-parse main)"
reset_tick 100
local_head="$(client_commit "$WORK/a" "bob: charte v2 et FAQ" "Bob Leroy")"
run git -C "$WORK/a" push origin HEAD:main
must "(a) push dans rh/public/ accepté" 0 "$RC"
must "(a) fichiers modifiés dans l'amont, au bon chemin" "rh/public/charte.md rh/public/faq.md" \
  "$(up_git git s15 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "(a) l'amont avance d'un commit, reste de rh/ intact" "$before $(up_git git s15 rev-parse "$before:rh/direction" "$before:rh/grille-salaires.md" | tr '\n' ' ')" \
  "$(up_git git s15 rev-parse main~1) $(up_git git s15 rev-parse main:rh/direction main:rh/grille-salaires.md | tr '\n' ' ')"
git -C "$WORK/a" fetch -q origin
must "(a) référence distante = commit local après push" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# Même règle, écrite à partir de « tout sauf rh/ » (scénario 14) : rh/public/ rouvert.
FA2=':exclude[:[::rh/]:exclude[::rh/public/]]'
say "filtre (a') : $FA2"
run git clone -q "$(view_url s15 "$FA2")" "$WORK/a2"; must "(a') clone « tout sauf rh/, mais rh/public/ »" 0 "$RC"
must "(a') fichiers : racine entière, rh/public/ seul de rh/" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/public/charte.md rh/public/faq.md" "$(files "$WORK/a2")"
must "(a') aucun contenu ni nom du reste de rh/" "" \
  "$(list_markers "$WORK/a2" "$RH_HIDDEN")$(all_tree_paths "$WORK/a2" | grep -E '^(grille-salaires.md|politique-rh.md|private|direction|notes-publiques)$' | tr '\n' ' ')"
probe() { local d="$WORK/p"; rm -rf "$d"; run git clone -q "$(view_url s15 "$1")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD 2>/dev/null)" = "$2" ] && echo "même vue" || echo "différente : $(files "$d" | sed 's/.*company-brain\/SKILL.md dev\/choix-tech.md//')"; }
# probe_path <filtre> <tête attendue> <chemin> : « même vue », ou présence du chemin attendu.
probe_path() {
  local r; r="$(probe "$1" "$2")"
  if [ "$r" = "même vue" ]; then echo "$r"
  elif git -C "$WORK/p" cat-file -e "HEAD:$3" 2>/dev/null; then echo "différente : $3/ présent"
  else echo "différente : $3/ absent"; fi
}
head_a2="$(git -C "$WORK/a2" rev-parse HEAD)"
obs "(a') écritures par composition :[:exclude[::rh/],::rh/public/] et :[::rh/public/,:exclude[::rh/]]" "même vue / même vue" \
  "$(probe ':[:exclude[::rh/],::rh/public/]' "$head_a2") / $(probe ':[::rh/public/,:exclude[::rh/]]' "$head_a2")"
obs "(a') écriture en chaîne :exclude[::rh/]:[:/,::rh/public/] (exclusion appliquée d'abord)" \
  "différente : rh/public/ absent" \
  "$(probe_path ':exclude[::rh/]:[:/,::rh/public/]' "$head_a2" rh/public)"

# --- (b) Claire lit rh/, sauf rh/direction/, mais rh/direction/notes-publiques/ est rouvert.
FB=':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]'
say "filtre (b) : $FB"
run git clone -q "$(view_url s15 "$FB")" "$WORK/b"; must "(b) clone" 0 "$RC"
must "(b) fichiers : rh/ sans rh/direction/, sauf notes-publiques/" \
  "rh/.permissions rh/direction/notes-publiques/annonce.md rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md rh/public/faq.md" \
  "$(files "$WORK/b")"
must "(b) aucun contenu ni nom de rh/direction/ hors notes-publiques/" "" \
  "$(list_markers "$WORK/b" 'MARQUEUR-DIRECTION')$(all_tree_paths "$WORK/b" | grep -E '^plan.md$')"
must "(b) l'arbre rh/direction/ ne contient que notes-publiques" "notes-publiques" \
  "$(git -C "$WORK/b" ls-tree --name-only HEAD:rh/direction | tr '\n' ' ' | sed 's/ $//')"
write "$WORK/b/rh/direction/notes-publiques/annonce.md" "Annonce v2 écrite par Claire"
before="$(up_git git s15 rev-parse main)"
reset_tick 110
local_head="$(client_commit "$WORK/b" "claire: annonce v2" "Claire Moreau")"
run git -C "$WORK/b" push origin HEAD:main
must "(b) push dans rh/direction/notes-publiques/ accepté, au bon chemin" "0 rh/direction/notes-publiques/annonce.md" \
  "$RC $(up_git git s15 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "(b) rh/direction/plan.md intact dans l'amont" "Plan direction MARQUEUR-DIRECTION" "$(up_git git s15 show main:rh/direction/plan.md)"
git -C "$WORK/b" fetch -q origin
must "(b) référence distante = commit local après push" "$local_head" "$(git -C "$WORK/b" rev-parse origin/main)"
head_b="$(git -C "$WORK/b" rev-parse HEAD)"
obs "(b) écriture par composition :[:[::rh/]:exclude[::rh/direction/],::rh/direction/notes-publiques/]" "même vue" \
  "$(probe ':[:[::rh/]:exclude[::rh/direction/],::rh/direction/notes-publiques/]' "$head_b")"
obs "(b) écriture en chaîne :[::rh/]:exclude[::rh/direction/]:[:/,::rh/direction/notes-publiques/]" \
  "différente : rh/direction/notes-publiques/ absent" \
  "$(probe_path ':[::rh/]:exclude[::rh/direction/]:[:/,::rh/direction/notes-publiques/]' "$head_b" rh/direction/notes-publiques)"
finish
