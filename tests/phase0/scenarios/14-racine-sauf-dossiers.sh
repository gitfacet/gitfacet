#!/usr/bin/env bash
# Racine lisible, sauf certains sous-dossiers : « tout » moins des dossiers, sans énumérer.
. "$(dirname "$0")/../lib/common.sh"
scenario 14 "DOIT TENIR + OBS" "« Tout sauf rh/direction/ » s'écrit :exclude[::rh/direction/] : nouveaux dossiers visibles sans changer le filtre"
env_ensure
setup_standard_upstream s14

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
FULL_C8=".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md"

# Un dossier fermé rh/direction/, créé par un commit qui ne touche que lui.
reset_tick 9
write "$SEED_DIR/rh/direction/plan.md" "Plan direction v1 MARQUEUR-DIRECTION-V1"
det_commit "$SEED_DIR" "direction: plan v1 MSG-DIRECTION-V1" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14.git" main

# Construction retenue : une exclusion seule au premier niveau (pas d'inclusion).
F=':exclude[::rh/direction/]'
V="$(view_url s14 "$F")"
say "filtre : $F"
run git clone -q "$V" "$WORK/a"; must "clone de la vue" 0 "$RC"
must "fichiers de la vue : tout sauf rh/direction/" "$FULL_C8" "$(files "$WORK/a")"
must "aucun contenu ni message de rh/direction/ dans les objets" "" \
  "$(list_markers "$WORK/a" 'MARQUEUR-DIRECTION-V[0-9]|MSG-DIRECTION-V[0-9]')"
must "aucun nom de chemin de rh/direction/ dans les arbres" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(direction|plan.md)$' | tr '\n' ' ')"
must "le commit qui ne touche que rh/direction/ disparaît de la vue" "8" "$(git -C "$WORK/a" rev-list --count HEAD)"

# Nouveau dossier à la racine (marketing/) et nouveau fichier dans le dossier exclu.
reset_tick 12
write "$SEED_DIR/marketing/plan-com.md" "Plan com MARQUEUR-MARKETING"
write "$SEED_DIR/rh/direction/budget.md" "Budget MARQUEUR-DIRECTION-V2"
det_commit "$SEED_DIR" "marketing et budget direction MSG-DIRECTION-V2" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14.git" main
head_a="$(git -C "$WORK/a" rev-parse HEAD)"
run git -C "$WORK/a" pull -q --ff-only origin main
must "avance rapide du clone, filtre inchangé" "0 $head_a" "$RC $(git -C "$WORK/a" rev-parse HEAD~1)"
must "le nouveau dossier marketing/ apparaît sans changer le filtre" "Plan com MARQUEUR-MARKETING" \
  "$(git -C "$WORK/a" show HEAD:marketing/plan-com.md 2>&1)"
must "le fichier ajouté plus tard dans rh/direction/ n'apparaît pas (contenu, nom)" " " \
  "$(list_markers "$WORK/a" 'MARQUEUR-DIRECTION-V[0-9]') $(all_tree_paths "$WORK/a" | grep -E '^(direction|budget.md|plan.md)$' | tr '\n' ' ')"
obs "message d'un commit mixte (marketing/ + rh/direction/) : visible, comme au scénario 03" \
  "visible : MSG-DIRECTION-V2" \
  "$(n=$(list_markers "$WORK/a" 'MSG-DIRECTION-V2'); [ -n "$n" ] && echo "visible : ${n% }" || echo "caché")"

# Push d'un fichier à la racine et d'un fichier dans dev/.
before="$(up_git git s14 rev-parse main)"
write "$WORK/a/LISEZMOI.md" "Lisez-moi poussé par Bob"
write "$WORK/a/dev/choix-tech.md" "ADR v3 poussée par Bob"
reset_tick 100
local_head="$(client_commit "$WORK/a" "bob: lisez-moi et ADR v3" "Bob Leroy")"
run git -C "$WORK/a" push origin HEAD:main
must "push accepté" 0 "$RC"
must "l'amont avance d'un commit posé sur l'ancienne tête" "$before" "$(up_git git s14 rev-parse main~1)"
must "fichiers modifiés dans l'amont" "LISEZMOI.md dev/choix-tech.md" \
  "$(up_git git s14 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "contenus poussés présents dans l'amont" "Lisez-moi poussé par Bob|ADR v3 poussée par Bob" \
  "$(up_git git s14 show main:LISEZMOI.md)|$(up_git git s14 show main:dev/choix-tech.md)"
must "rh/direction/ intact dans l'amont" "$(up_git git s14 rev-parse "$before:rh/direction")" "$(up_git git s14 rev-parse main:rh/direction)"
git -C "$WORK/a" fetch -q origin
must "référence distante = commit local après push (aucune réécriture)" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# Écritures équivalentes, et une écriture qui ne marche pas.
probe() { local d="$WORK/p"; rm -rf "$d"; run git clone -q "$(view_url s14 "$1")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD)" = "$(git -C "$WORK/a" rev-parse origin/main)" ] && echo "même vue" || echo "différente (code $RC)"; }
obs "écritures :/:exclude[…] et :nop:exclude[…]" "même vue / même vue" \
  "$(probe ':/:exclude[::rh/direction/]') / $(probe ':nop:exclude[::rh/direction/]')"

# --- Combinaison avec la coupure dans le temps : rh/direction/ exclu avant G, visible après.
setup_standard_upstream s14b
reset_tick 9
write "$SEED_DIR/rh/direction/plan.md" "Plan direction v1 MARQUEUR-DIRECTION-V1"
det_commit "$SEED_DIR" "direction: plan v1 MSG-DIRECTION-V1" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14b.git" main
git clone -q "$(view_url s14b "$F")" "$WORK/old"                 # clone avant l'ouverture
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 12
write "$SEED_DIR/rh/direction/plan.md" "Plan direction v2 MARQUEUR-DIRECTION-V2"
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ngrants:\n  "bob": write'
G="$(det_commit "$SEED_DIR" "partage: rh/direction/ pour bob" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14b.git" main
# Période « tout » = nop (filtre identité) ; :/ et [:/] donnent la même vue.
FT=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:nop)]"
say "G = $G"
say "filtre avec coupure : $FT"
run git clone -q "$(view_url s14b "$FT")" "$WORK/new"; must "clone après ouverture" 0 "$RC"
must "rh/direction/ visible dans son état à G" "Plan direction v2 MARQUEUR-DIRECTION-V2" "$(git -C "$WORK/new" show HEAD:rh/direction/plan.md 2>&1)"
must "contenu et message de rh/direction/ antérieurs à G absents" "" \
  "$(list_markers "$WORK/new" 'MARQUEUR-DIRECTION-V1|MSG-DIRECTION-V1')"
git -C "$WORK/old" remote set-url origin "$(view_url s14b "$FT")"
run git -C "$WORK/old" pull -q --ff-only origin main
must "l'ancien clone avance en rapide, historique intact" "0 $old_head" "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
must "ancien clone et clone neuf ont la même tête" "$(git -C "$WORK/new" rev-parse HEAD)" "$(git -C "$WORK/old" rev-parse HEAD)"
write "$WORK/old/rh/direction/plan.md" "Plan direction v3 écrit par Bob"
write "$WORK/old/racine.md" "Racine écrite par Bob"
reset_tick 100
local_head="$(client_commit "$WORK/old" "bob: plan v3 et racine" "Bob Leroy")"
run git -C "$WORK/old" push origin HEAD:main
must "push à travers la vue coupée : accepté" 0 "$RC"
must "l'amont avance d'un commit posé sur G" "$G" "$(up_git git s14b rev-parse main~1)"
must "fichiers modifiés dans l'amont" "racine.md rh/direction/plan.md" \
  "$(up_git git s14b diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
git -C "$WORK/old" fetch -q origin
must "référence distante = commit local après push" "$local_head" "$(git -C "$WORK/old" rev-parse origin/main)"
probe_t() { local d="$WORK/pt"; rm -rf "$d"; run git clone -q "$(view_url s14b ":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:$1)]")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD)" = "$local_head" ] && echo "même vue" || echo "différente (code $RC)"; }
obs "période « tout » écrite _:/ ou _:[:/] au lieu de _:nop" "même vue / même vue" "$(probe_t '/') / $(probe_t '[:/]')"
finish
