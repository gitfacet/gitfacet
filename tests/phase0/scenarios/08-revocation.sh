#!/usr/bin/env bash
# Révocation : retrait d'un droit (changement de filtre) après un octroi.
. "$(dirname "$0")/../lib/common.sh"
scenario 08 "DOIT TENIR + OBS" "Après révocation, un clone neuf ne contient plus rien de rh/ ; on consigne ce que vit un clone existant"
env_ensure
setup_standard_upstream s08

reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
G="$(det_commit "$SEED_DIR" "partage: rh/ pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s08.git" main
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
C="$WORK/carole"
run git clone -q "$(view_url s08 "$F1")" "$C"; must "clone avec droit sur rh/" 0 "$RC"
head_g="$(git -C "$C" rev-parse HEAD)"; pre_g="$(git -C "$C" rev-parse HEAD~1)"

# Après l'octroi : un commit visible (company-brain), puis la révocation.
write "$SEED_DIR/company-brain/SKILL.md" "Skill v3 MARQUEUR-SKILL-V3"
det_commit "$SEED_DIR" "skill: v3" "Etienne Durand" >/dev/null
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write'
det_commit "$SEED_DIR" "révocation: carole retirée de rh/" "Etienne Durand" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s08.git" main

# birth_commit(carole, rh/) = aucun → rh/ disparaît du filtre.
F2='::company-brain/'
say "filtre avant : $F1"
say "filtre après : $F2"

run git clone -q "$(view_url s08 "$F2")" "$WORK/neuf"; must "clone neuf après révocation" 0 "$RC"
must "clone neuf : aucun chemin rh/ dans les objets" "0" \
  "$(git -C "$WORK/neuf" rev-list --all --objects | awk 'NF>1{print $2}' | grep -c '^rh')"
must "clone neuf : aucun contenu rh/ dans les objets" "" \
  "$(list_markers "$WORK/neuf" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS)')"

# Clone existant : même dépôt local, nouveau filtre.
git -C "$C" remote set-url origin "$(view_url s08 "$F2")"
b0="$(pack_bytes "$C")"; o0="$(obj_count "$C")"
run git -C "$C" fetch origin
obs "git fetch du clone existant" "mise à jour forcée (forced update)" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "mise à jour forcée (forced update)" || echo "avance normale")"
say "preuve : $(grep1 'forced update|->')"
say "téléchargé par ce fetch : $(( $(obj_count "$C") - o0 )) objets, $(( $(pack_bytes "$C") - b0 )) octets"
obs "objets reçus par ce fetch" "4" "$(( $(obj_count "$C") - o0 ))"
run git -C "$C" pull --ff-only origin main
obs "git pull --ff-only du clone existant" "refusé (historique divergent)" \
  "$([ "$RC" = 0 ] && echo "avance rapide" || echo "refusé (historique divergent)")"
obs "historique antérieur à l'octroi conservé (ancêtre commun = commit qui précédait G)" "conservé" \
  "$([ "$(git -C "$C" merge-base "$head_g" origin/main)" = "$pre_g" ] && echo conservé || echo "réécrit")"
obs "contenu rh/ encore présent dans le clone existant avant nettoyage local" "présent" \
  "$([ -n "$(list_markers "$C" 'MARQUEUR-SECRET-GRILLE-V2')" ] && echo présent || echo absent)"
git -C "$C" reset -q --hard origin/main
git -C "$C" reflog expire --expire=now --all
git -C "$C" gc -q --prune=now
obs "après reset --hard + reflog expire + gc --prune=now" "absent" \
  "$([ -n "$(list_markers "$C" 'MARQUEUR-SECRET-GRILLE-V2')" ] && echo présent || echo absent)"
finish
