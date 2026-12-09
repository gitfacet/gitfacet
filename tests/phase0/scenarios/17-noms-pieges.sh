#!/usr/bin/env bash
# Noms piégés poussés depuis une vue : fichier au nom d'un dossier caché, casse, lien
# symbolique, sous-module.
. "$(dirname "$0")/../lib/common.sh"
scenario 17 "DOIT TENIR + OBS" "FAILLE : un fichier au nom d'un dossier exclu par :exclude[::x/] l'écrase dans l'amont (pas avec :exclude[::x]) ; casse, lien, sous-module"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

F=':exclude[::rh/direction/]'
prepare() { # prepare <nom> : amont de référence + rh/direction/plan.md, clone de la vue dans $WORK/<nom>
  setup_standard_upstream "$1"
  reset_tick 9
  write "$SEED_DIR/rh/direction/plan.md" "Plan direction MARQUEUR-DIRECTION"
  det_commit "$SEED_DIR" "direction: plan" "Diane Roux" >/dev/null
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
  git clone -q "$(view_url "$1" "$F")" "$WORK/$1"
}
rh_tree() { up_git git "$1" ls-tree -r main rh | awk '{print $1" "$4}' | tr '\n' ' ' | sed 's/ $//'; }
say "vue : $F (rh/ visible, rh/direction/ caché)"

# --- (a) Fichier nommé rh/direction.
prepare s17a; C="$WORK/s17a"
write "$C/rh/direction" "Fichier pirate MARQUEUR-PIRATE"
reset_tick 100; client_commit "$C" "mallory: fichier rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
say "preuve : code $RC, $(grep1 'JOSH_PUSH')"
obs "(a) FAILLE : le dossier caché rh/direction/ de l'amont est remplacé par le fichier poussé" \
  "écrasé : rh/direction est un fichier, rh/direction/plan.md supprimé" \
  "$(t="$(up_git git s17a cat-file -t main:rh/direction 2>&1)"; p="$(up_git git s17a cat-file -e main:rh/direction/plan.md 2>/dev/null && echo présent || echo supprimé)";
     [ "$t" = blob ] && echo "écrasé : rh/direction est un fichier, rh/direction/plan.md $p" || echo "intact : rh/direction est un $t, plan.md $p")"
say "arbre rh/ de l'amont après push : $(rh_tree s17a)"

# --- (a') Même exclusion écrite SANS barre finale : :exclude[::rh/direction]
prepare s17f; C="$WORK/s17f"
FN=':exclude[::rh/direction]'
git -C "$C" remote set-url origin "$(view_url s17f "$FN")"
must "(a') sans barre finale : même vue (même tête)" "$(git -C "$C" rev-parse HEAD)" \
  "$(git ls-remote "$(view_url s17f "$FN")" refs/heads/main | cut -f1)"
write "$C/rh/direction" "Fichier pirate MARQUEUR-PIRATE"
reset_tick 100; client_commit "$C" "mallory: fichier rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(a') sans barre finale : le dossier caché rh/direction/ de l'amont est intact" "Plan direction MARQUEUR-DIRECTION" \
  "$(up_git git s17f show main:rh/direction/plan.md 2>&1)"
obs "(a') sans barre finale : réponse de josh" "code 0, REWRITE, aucun commit amont" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s17f log -1 --format=%s main)" = "direction: plan" ] && echo ', aucun commit amont')"

# --- (a'') Variante inverse : dossier poussé au nom d'un fichier caché.
setup_standard_upstream s17b
FB='::rh/:exclude[::rh/grille-salaires.md]'
git clone -q "$(view_url s17b "$FB")" "$WORK/s17b"
write "$WORK/s17b/rh/grille-salaires.md/x.md" "dossier pirate"
reset_tick 100; client_commit "$WORK/s17b" "mallory: dossier au nom du fichier caché" "Mallory" >/dev/null
run git -C "$WORK/s17b" push origin HEAD:main
must "(a'') dossier rh/grille-salaires.md/ poussé depuis $FB : fichier caché intact" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s17b show main:rh/grille-salaires.md 2>&1)"
obs "(a'') réponse de josh" "code 0, aucun commit amont" \
  "code $RC$([ "$(up_git git s17b rev-parse main)" = "$C8" ] && echo ', aucun commit amont')"

# --- (b) Même nom, casse différente.
prepare s17c; C="$WORK/s17c"
write "$C/rh/Direction/x.md" "Casse différente"
reset_tick 100; client_commit "$C" "mallory: rh/Direction/x.md" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(b) casse différente : le contenu caché rh/direction/plan.md est intact" "Plan direction MARQUEUR-DIRECTION" \
  "$(up_git git s17c show main:rh/direction/plan.md 2>&1)"
obs "(b) casse différente : où arrive rh/Direction/x.md dans l'amont" \
  "dossier distinct rh/Direction/ à côté de rh/direction/" \
  "$(up_git git s17c ls-tree --name-only main rh/ | grep -qx 'rh/Direction' && echo "dossier distinct rh/Direction/ à côté de rh/direction/" || echo "ailleurs : $(rh_tree s17c)")"

# --- (c) Lien symbolique vers un chemin caché.
prepare s17d; C="$WORK/s17d"
ln -s direction/plan.md "$C/rh/lien-plan"
ln -s ../rh/direction "$C/dev/lien-dossier"
reset_tick 100; client_commit "$C" "mallory: liens vers rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
obs "(c) liens symboliques vers un chemin caché" \
  "transmis tels quels (mode 120000, cible = texte du lien)" \
  "$([ "$(up_git git s17d ls-tree main rh/lien-plan | awk '{print $1}')" = 120000 ] && [ "$(up_git git s17d show main:rh/lien-plan)" = direction/plan.md ] &&
     [ "$(up_git git s17d show main:dev/lien-dossier)" = ../rh/direction ] && echo "transmis tels quels (mode 120000, cible = texte du lien)" || echo "autre (code $RC)")"
git -C "$C" pull -q --ff-only origin main
must "(c) le lien ne donne pas accès au contenu caché dans la vue" "" \
  "$(cat "$C/rh/lien-plan" 2>/dev/null; list_markers "$C" 'MARQUEUR-DIRECTION')"
must "(c) contenu caché intact dans l'amont" "Plan direction MARQUEUR-DIRECTION" "$(up_git git s17d show main:rh/direction/plan.md 2>&1)"

# --- (d) Sous-module : .gitmodules + entrée de type commit (gitlink).
prepare s17e; C="$WORK/s17e"
printf '[submodule "rh/direction"]\n\tpath = rh/direction\n\turl = http://upstream/git/s17e.git\n[submodule "dev/sm"]\n\tpath = dev/sm\n\turl = http://upstream/git/s17e.git\n' >"$C/.gitmodules"
git -C "$C" add .gitmodules
git -C "$C" update-index --add --cacheinfo "160000,$C4,rh/direction"
git -C "$C" update-index --add --cacheinfo "160000,$C4,dev/sm"
reset_tick 100; client_commit "$C" "mallory: sous-modules" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(d) sous-module au chemin caché : rh/direction/plan.md intact" "Plan direction MARQUEUR-DIRECTION" \
  "$(up_git git s17e show main:rh/direction/plan.md 2>&1)"
obs "(d) sous-modules : ce qui arrive dans l'amont" \
  "push accepté, .gitmodules transmis, entrées sous-module ignorées en silence" \
  "$(g="$(up_git git s17e ls-tree -r main | awk '$1=="160000"' | wc -l | tr -d ' ')"
     m="$(up_git git s17e cat-file -e main:.gitmodules 2>/dev/null && echo transmis || echo absent)"
     echo "push $([ "$RC" = 0 ] && echo accepté || echo refusé), .gitmodules $m, $([ "$g" = 0 ] && echo "entrées sous-module ignorées en silence" || echo "$g entrée(s) sous-module transmise(s)")")"
finish
