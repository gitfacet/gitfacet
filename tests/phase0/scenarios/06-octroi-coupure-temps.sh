#!/usr/bin/env bash
# Droit accordé en cours de route (birth_commit) : coupure dans le temps.
. "$(dirname "$0")/../lib/common.sh"
scenario 06 "DOIT TENIR + OBS" "Un droit accordé au commit G montre rh/ à partir de G seulement, et l'ancien clone avance en rapide"
env_ensure
setup_standard_upstream s06

# Carole voit company-brain/ ; elle clone avant l'octroi.
F0='::company-brain/'
run git clone -q "$(view_url s06 "$F0")" "$WORK/old"; must "clone avant octroi" 0 "$RC"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"

# Octroi : un admin ajoute Carole dans rh/.permissions (commit G = C9, poussé dans l'amont).
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read\n# MARQUEUR-RH-PERMS'
G="$(det_commit "$SEED_DIR" "partage: rh/ en lecture pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06.git" main

# Construction retenue : un seul :rev au premier niveau, un filtre complet par période,
# enveloppé dans no-splice.
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "G = $G"
say "filtre après octroi : $F1"

run git clone -q "$(view_url s06 "$F1")" "$WORK/new"; must "clone après octroi" 0 "$RC"
must "fichiers de la vue après octroi" \
  "company-brain/SKILL.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" \
  "$(git -C "$WORK/new" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"
must "(a) contenu rh/ antérieur à G absent des objets (grille v1)" "" \
  "$(list_markers "$WORK/new" 'MARQUEUR-SECRET-GRILLE-V1')"
must "(a) messages des commits rh/ antérieurs à G absents" "" \
  "$(all_content "$WORK/new" | LC_ALL=C grep -aoE 'MSG-CACHE-[A-Z-]+|MSG-MIXTE|rh: politique RH v1' | sort -u | tr '\n' ' ')"
must "(a) rh/ apparaît pour la première fois dans le commit G" "partage: rh/ en lecture pour carole" \
  "$(git -C "$WORK/new" log --reverse --format=%s -- rh | head -1)"

git -C "$WORK/old" remote set-url origin "$(view_url s06 "$F1")"
run git -C "$WORK/old" pull --ff-only origin main
must "(b) l'ancien clone fait git pull en avance rapide" 0 "$RC"
must "(b) l'historique déjà cloné est intact (ancienne tête = parent de G dans la vue)" "$old_head" \
  "$(git -C "$WORK/old" rev-parse HEAD~1)"
must "(b) ancien clone et clone neuf ont la même tête" "$(git -C "$WORK/new" rev-parse HEAD)" \
  "$(git -C "$WORK/old" rev-parse HEAD)"

# --- (c) Deuxième octroi plus tard (dev/ au commit G2) : un :rev à trois périodes.
head_f1="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 20
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "carole": read'
G2="$(det_commit "$SEED_DIR" "partage: dev/ pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06.git" main
F2=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],<$G2:[::company-brain/,::rh/],_:[::company-brain/,::dev/,::rh/])]"
say "filtre après le 2e octroi : $F2"
git -C "$WORK/old" remote set-url origin "$(view_url s06 "$F2")"
run git -C "$WORK/old" pull --ff-only origin main
must "(c) 2e octroi : avance rapide, l'historique de la vue précédente est intact" "0 $head_f1" \
  "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
must "(c) 2e octroi : contenu dev/ antérieur à G2 absent (ADR v1)" "" "$(list_markers "$WORK/old" 'MARQUEUR-DEV-V1|dev: choix tech v1')"
must "(c) 2e octroi : dev/ visible dans son état à G2 (ADR v2)" "ADR v2 MARQUEUR-DEV-V2" \
  "$(git -C "$WORK/old" show HEAD:dev/choix-tech.md 2>&1)"

# --- Variantes consignées
FS=":rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])"
run git clone -q "$(view_url s06 "$FS")" "$WORK/splice"
obs "même filtre SANS no-splice : l'historique antérieur de rh/ est greffé" \
  "fuite : MARQUEUR-SECRET-GRILLE-V1 MSG-CACHE-RH-SEUL" \
  "$(n=$(list_markers "$WORK/splice" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL'); [ -n "$n" ] && echo "fuite : ${n% }" || echo "pas de fuite")"
say "preuve : $(git -C "$WORK/splice" log --graph --format=%s | head -6 | tr '\n' '/' )"

FD=":~(history=\"no-splice\")[:[::company-brain/,:rev(<=$C8:empty)[::rh/]]]"
run git clone -q "$(view_url s06 "$FD")" "$WORK/doc"
obs "syntaxe des documents :rev(<=SHA:empty)[::rh/]" "refusée par josh (HTTP 500)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'error: 500' && echo "refusée par josh (HTTP 500)" || echo "acceptée (code $RC)")"

FC=":~(history=\"no-splice\")[:[::company-brain/,:rev(<$G:empty,_:[::rh/])]]"
run git clone -q "$(view_url s06 "$FC")" "$WORK/compose"
obs ":rev placé dans une composition :[...]" "dépôt vide (josh ne sait pas filtrer la branche)" \
  "$(if [ -z "$(git -C "$WORK/compose" rev-parse -q --verify HEAD 2>/dev/null)" ]; then echo "dépôt vide (josh ne sait pas filtrer la branche)"; else echo "fonctionne : $(git -C "$WORK/compose" ls-tree -r --name-only HEAD | tr '\n' ' ')"; fi)"
say "preuve (journal josh) : $("${COMPOSE[@]}" logs josh 2>/dev/null | grep -m1 "Can't filter reference" | sed 's/.*msg=/msg=/' | cut -c1-70)"

FP=":~(history=\"no-splice\")[:[::company-brain/,:pin[::rh/]]]"
run git clone -q "$(view_url s06 "$FP")" "$WORK/pin"
obs ":[::company-brain/,:pin[::rh/]] appliqué à tout l'historique" \
  "dépôt complet NON filtré (tête de la vue = tête de l'amont)" \
  "$(if [ "$RC" != 0 ]; then echo "erreur"; else h="$(git -C "$WORK/pin" rev-parse HEAD)"; \
     if [ "$h" = "$(up_git git s06 rev-parse main)" ]; then echo "dépôt complet NON filtré (tête de la vue = tête de l'amont)"; \
     else echo "vue filtrée : $(git -C "$WORK/pin" ls-tree -r --name-only HEAD | tr '\n' ' ')"; fi; fi)"
say "preuve : fichiers de la vue :pin = $(git -C "$WORK/pin" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ')"

# --- Historique non linéaire : branche commencée avant G, fusionnée après G.
setup_standard_upstream s06b
git -C "$SEED_DIR" checkout -q -b brouillon
reset_tick 50
write "$SEED_DIR/rh/politique-rh.md" "BROUILLON-1-AVANT-OCTROI"
det_commit "$SEED_DIR" "rh: brouillon MSG-BRANCHE-AVANT-OCTROI" "Carole Petit" >/dev/null
write "$SEED_DIR/rh/politique-rh.md" "Politique RH v2 finale"
det_commit "$SEED_DIR" "rh: version finale" "Carole Petit" >/dev/null
git -C "$SEED_DIR" checkout -q main
reset_tick 60
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
Gb="$(det_commit "$SEED_DIR" "partage: rh/ pour carole" "Etienne Durand")"
GIT_AUTHOR_DATE="@1767229800 +0000" GIT_COMMITTER_DATE="@1767229800 +0000" \
  git -C "$SEED_DIR" merge -q --no-ff -m "fusion du brouillon après octroi" brouillon
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06b.git" main
Fb=":~(history=\"no-splice\")[:rev(<$Gb:[::company-brain/],_:[::company-brain/,::rh/])]"
run git clone -q "$(view_url s06b "$Fb")" "$WORK/nl"
obs "branche démarrée avant G et fusionnée après G : son brouillon antérieur est-il visible ?" \
  "visible : BROUILLON-1-AVANT-OCTROI MSG-BRANCHE-AVANT-OCTROI" \
  "$(n=$(list_markers "$WORK/nl" 'BROUILLON-1-AVANT-OCTROI|MSG-BRANCHE-AVANT-OCTROI'); [ -n "$n" ] && echo "visible : ${n% }" || echo "invisible")"
finish
