#!/usr/bin/env bash
# Push à travers une vue coupée dans le temps (:rev + no-splice).
. "$(dirname "$0")/../lib/common.sh"
scenario 07 "DOIT TENIR" "Un push à travers la vue :rev + no-splice arrive correctement dans l'amont, sans divergence"
env_ensure
setup_standard_upstream s07

# Clone avant octroi, octroi au commit G, puis avance rapide (comme le scénario 06).
F0='::company-brain/'
git clone -q "$(view_url s07 "$F0")" "$WORK/c"
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": write'
G="$(det_commit "$SEED_DIR" "partage: rh/ en écriture pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s07.git" main
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
V="$(view_url s07 "$F1")"
say "filtre : $F1"
git -C "$WORK/c" remote set-url origin "$V"
run git -C "$WORK/c" pull -q --ff-only origin main; must "avance rapide après octroi" 0 "$RC"

# Carole modifie un fichier apparu à l'octroi et un fichier visible depuis toujours.
write "$WORK/c/rh/politique-rh.md" "Politique RH v2 écrite par Carole"
write "$WORK/c/company-brain/SKILL.md" "Skill v3 écrite par Carole"
reset_tick 100
local_head="$(client_commit "$WORK/c" "carole: politique v2 et skill v3" "Carole Petit")"
run git -C "$WORK/c" push origin HEAD:main
must "push accepté" 0 "$RC"
say "$(grep1 'JOSH_PUSH|REWRITE|error')"
must "l'amont avance d'un commit posé sur G" "$G" "$(up_git git s07 rev-parse main~1)"
must "fichiers modifiés dans l'amont" "company-brain/SKILL.md rh/politique-rh.md" \
  "$(up_git git s07 diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
must "contenu poussé présent dans l'amont" "Politique RH v2 écrite par Carole" "$(up_git git s07 show main:rh/politique-rh.md)"
must "dev/, .org/, rh/grille-salaires.md inchangés" \
  "$(up_git git s07 rev-parse "$G:dev" "$G:.org" "$G:rh/grille-salaires.md" | tr '\n' ' ')" \
  "$(up_git git s07 rev-parse main:dev main:.org main:rh/grille-salaires.md | tr '\n' ' ')"
git -C "$WORK/c" fetch -q origin
must "référence distante = commit local après push (aucune réécriture)" "$local_head" "$(git -C "$WORK/c" rev-parse origin/main)"
run git clone -q "$V" "$WORK/neuf"
must "clone neuf : même tête que le clone local" "$local_head" "$(git -C "$WORK/neuf" rev-parse HEAD)"
must "clone neuf : toujours aucun contenu rh/ antérieur à G" "" "$(list_markers "$WORK/neuf" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL')"
finish
