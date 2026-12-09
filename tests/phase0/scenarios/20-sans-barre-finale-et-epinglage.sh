#!/usr/bin/env bash
# (1) Formes des scénarios 14 et 15 avec les chemins cachés écrits sans barre finale :
#     même vue, voisin au nom proche, fichier poussé au nom d'un dossier caché.
# (2) Adresse épinglée (…git@<commit amont><filtre>.git) combinée à la coupure dans le temps.
. "$(dirname "$0")/../lib/common.sh"
scenario 20 "DOIT TENIR + OBS" "Chemin caché sans barre finale, chemin visible avec : mêmes vues que 14 et 15, aucun dossier caché écrasable ; adresse épinglée avec :rev"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

# Regroupement à chaud du dépôt interne de josh (commande vérifiée par le scénario 19).
repack() { "${COMPOSE[@]}" exec -T -u git josh env GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects \
  git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index -q >/dev/null 2>&1; }
files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
# Amont de référence + dossiers de ce scénario, dont deux voisins au nom proche de rh/direction.
prepare() { # prepare <nom>
  setup_standard_upstream "$1"
  reset_tick 9
  write "$SEED_DIR/rh/direction/plan.md" "Plan direction MARQUEUR-DIRECTION"
  write "$SEED_DIR/rh/direction/notes-publiques/annonce.md" "Annonce MARQUEUR-NOTES-PUBLIQUES"
  write "$SEED_DIR/rh/direction-publique/info.md" "Voisin MARQUEUR-VOISIN"
  write "$SEED_DIR/rh/directionX.md" "Voisin fichier MARQUEUR-VOISIN-FICHIER"
  write "$SEED_DIR/rh/public/charte.md" "Charte MARQUEUR-RH-PUBLIC"
  det_commit "$SEED_DIR" "rh: direction, voisins, public MSG-DIRECTION" "Diane Roux" >/dev/null
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
}
head_of() { git ls-remote "$(view_url "$1" "$2")" refs/heads/main | cut -f1; }

# ======================= (1) Exclusions sans barre finale =======================
# Règle vérifiée ici : un chemin CACHÉ (argument direct d'un :exclude) s'écrit sans barre
# finale ; un chemin VISIBLE (inclusion, y compris ré-inclusion dans une exclusion) garde
# sa barre finale.
prepare s20a
say "A = avec barre finale (scénarios 14 et 15), B = forme retenue (chemin caché sans barre finale)"
REST=".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md"
# forme <libellé> <A> <B> <fichiers attendus> <marqueurs cachés> : B clonée, comparée à A.
forme() {
  local d="$WORK/f$((++NF))"
  say "$1 : A = $2 ; B = $3"
  run git clone -q "$(view_url s20a "$3")" "$d"
  must "$1 : clone B, même tête que A (mêmes identifiants de commit)" "0 $(head_of s20a "$2")" "$RC $(git -C "$d" rev-parse HEAD 2>&1)"
  must "$1 : fichiers de B" "$4" "$(files "$d")"
  must "$1 : aucun contenu ni message caché dans les objets de B" "" "$(list_markers "$d" "$5")"
  LAST="$d"
}
NF=0
VOISINS="rh/direction-publique/info.md rh/directionX.md"
forme "tout sauf un dossier" ':exclude[::rh/direction/]' ':exclude[::rh/direction]' \
  "$REST rh/.permissions $VOISINS rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES)'
must "voisins au nom proche (rh/direction-publique/, rh/directionX.md) présents avec :exclude[::rh/direction]" \
  "Voisin MARQUEUR-VOISIN|Voisin fichier MARQUEUR-VOISIN-FICHIER" \
  "$(git -C "$LAST" show HEAD:rh/direction-publique/info.md 2>&1)|$(git -C "$LAST" show HEAD:rh/directionX.md 2>&1)"
must "aucun nom de chemin de rh/direction/ dans les arbres" "" "$(all_tree_paths "$LAST" | grep -E '^(plan.md|notes-publiques|annonce.md)$' | tr '\n' ' ')"
forme "plusieurs exclusions" ':exclude[::rh/direction/,::dev/]' ':exclude[::rh/direction,::dev]' \
  ".org/admins.yaml .permissions company-brain/SKILL.md rh/.permissions $VOISINS rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES|DEV-V[12])'
forme "dossier ouvert dans un dossier fermé" ':exclude[:[::rh/]:exclude[::rh/public/]]' ':exclude[:[::rh]:exclude[::rh/public/]]' \
  "$REST rh/public/charte.md" 'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES|VOISIN|SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS)'
FB_OPEN=':exclude[:[::rh]:exclude[::rh/public/]]'
forme "exclusion puis ré-inclusion imbriquée" ':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]' \
  ':[::rh/]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques/]]' \
  "rh/.permissions rh/direction-publique/info.md rh/direction/notes-publiques/annonce.md rh/directionX.md rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-DIRECTION'
FB_NEST=':[::rh/]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques/]]'
must "ré-inclusion : l'arbre rh/direction/ ne contient que notes-publiques" "notes-publiques" \
  "$(git -C "$LAST" ls-tree --name-only HEAD:rh/direction | tr '\n' ' ' | sed 's/ $//')"
same() { [ "$(head_of s20a "$1")" = "$(head_of s20a "$2")" ] && echo "même vue" || echo "différente"; }
obs "toutes les barres finales retirées (inclusions comprises) : même tête" \
  "même vue / même vue / même vue" \
  "$(same ':exclude[:[::rh/]:exclude[::rh/public/]]' ':exclude[:[::rh]:exclude[::rh/public]]') / $(same "$FB_NEST" ':[::rh]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques]]') / $(same '::rh/' '::rh')"
obs "inclusion sans barre finale ::rh/direction : n'inclut pas les voisins au nom proche" \
  "rh/direction/notes-publiques/annonce.md rh/direction/plan.md" \
  "$(d="$WORK/incl"; git clone -q "$(view_url s20a '::rh/direction')" "$d"; files "$d")"

# --- Push fonctionnel à travers chaque forme retenue (fichier visible, au bon chemin).
push_ok() { # push_ok <libellé> <filtre> <fichier>
  local d="$WORK/p$((++NF))" before; before="$(up_git git s20a rev-parse main)"
  git clone -q "$(view_url s20a "$2")" "$d"
  write "$d/$3" "Écrit par Bob à travers $2"
  reset_tick $((100 + NF)); local lh; lh="$(client_commit "$d" "bob: $3" "Bob Leroy")"
  run git -C "$d" push origin HEAD:main
  git -C "$d" fetch -q origin
  must "$1 : push accepté, seul $3 change dans l'amont, référence distante = commit local" \
    "0 $before $3 $lh" "$RC $(up_git git s20a rev-parse main~1) $(up_git git s20a diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $(git -C "$d" rev-parse origin/main)"
}
push_ok "tout sauf un dossier" ':exclude[::rh/direction]' rh/direction-publique/info.md
push_ok "plusieurs exclusions" ':exclude[::rh/direction,::dev]' racine.md
push_ok "dossier ouvert dans un dossier fermé" "$FB_OPEN" rh/public/faq.md
push_ok "exclusion puis ré-inclusion" "$FB_NEST" rh/direction/notes-publiques/annonce.md
must "contenus cachés intacts dans l'amont après ces pushs" "Plan direction MARQUEUR-DIRECTION|Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s20a show main:rh/direction/plan.md)|$(up_git git s20a show main:rh/grille-salaires.md)"
repack

# --- Fichier poussé au nom d'un dossier qui contient du contenu caché (comme le scénario 17).
# piege <filtre> <chemin> <fichiers cachés> : amont neuf, le chemin est remplacé par un
# fichier dans la vue, push ; PIEGE = « intact » ou « écrasé : <fichiers cachés supprimés> ».
piege() {
  local n="s20p$((++NF))" d="$WORK/t$NF" p lost=""
  prepare "$n"; git clone -q "$(view_url "$n" "$1")" "$d"
  rm -rf "${d:?}/$2"; mkdir -p "$(dirname "$d/$2")"; write "$d/$2" "Fichier pirate"
  reset_tick 100; client_commit "$d" "mallory: fichier $2" "Mallory" >/dev/null
  run git -C "$d" push origin HEAD:main
  for p in $3; do up_git git "$n" cat-file -e "main:$p" 2>/dev/null || lost="$lost $p"; done
  PIEGE="$([ -z "$lost" ] && echo intact || echo "écrasé :$lost")"
  repack
}
CACHES_RH="rh/direction/plan.md rh/grille-salaires.md rh/private/notes.md"
say "piège : le client remplace un dossier par un fichier du même nom, puis pousse"
piege "$FB_OPEN" rh "$CACHES_RH"
must "dossier ouvert dans un dossier fermé, forme retenue $FB_OPEN : fichier rh poussé, contenu caché de rh/" "intact" "$PIEGE"
piege ':exclude[:[::rh/]:exclude[::rh/public/]]' rh "$CACHES_RH"
obs "FAILLE : même règle écrite :exclude[:[::rh/]:exclude[::rh/public/]] (forme du scénario 15)" \
  "écrasé : rh/direction/plan.md rh/grille-salaires.md rh/private/notes.md" "$PIEGE"
piege "$FB_NEST" rh/direction rh/direction/plan.md
must "ré-inclusion, forme retenue : fichier rh/direction poussé, rh/direction/plan.md" "intact" "$PIEGE"
piege ':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]' rh/direction rh/direction/plan.md
obs "FAILLE : ré-inclusion écrite avec barre finale (forme du scénario 15)" "écrasé : rh/direction/plan.md" "$PIEGE"
piege ':[::rh/]:exclude[::rh/direction]' rh rh/direction/plan.md
must "inclusion avec barre finale :[::rh/]:exclude[::rh/direction] : fichier rh poussé, rh/direction/plan.md" "intact" "$PIEGE"
piege ':[::rh]:exclude[::rh/direction]' rh rh/direction/plan.md
obs "FAILLE : inclusion sans barre finale :[::rh]:exclude[::rh/direction] : fichier rh poussé" "écrasé : rh/direction/plan.md" "$PIEGE"

# --- « Tout sauf » combiné à la coupure dans le temps, sans barre finale.
prepare s20b
git clone -q "$(view_url s20b ':exclude[::rh/direction]')" "$WORK/old"     # clone avant l'ouverture
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 12
write "$SEED_DIR/rh/direction/plan.md" "Plan direction v2 MARQUEUR-DIRECTION-V2"
G="$(det_commit "$SEED_DIR" "partage: rh/direction/ pour bob" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20b.git" main
FT=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction],_:nop)]"
FT_A=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:nop)]"
say "filtre : $FT"
run git clone -q "$(view_url s20b "$FT")" "$WORK/new"
must "coupure : clone, mêmes identifiants (tout l'historique) qu'avec la barre finale" "0 $(d="$WORK/newA"; git clone -q "$(view_url s20b "$FT_A")" "$d"; git -C "$d" rev-list HEAD | tr '\n' ' ')" \
  "$RC $(git -C "$WORK/new" rev-list HEAD | tr '\n' ' ')"
must "coupure : rh/direction/ visible à G, plan.md antérieur à G absent" "Plan direction v2 MARQUEUR-DIRECTION-V2|" \
  "$(git -C "$WORK/new" show HEAD:rh/direction/plan.md 2>&1)|$(list_markers "$WORK/new" 'MARQUEUR-DIRECTION$')"
git -C "$WORK/old" remote set-url origin "$(view_url s20b "$FT")"
run git -C "$WORK/old" pull -q --ff-only origin main
must "coupure : l'ancien clone avance en rapide" "0 $old_head" "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
write "$WORK/old/rh/direction/plan.md" "Plan direction v3 écrit par Bob"
reset_tick 100; lh="$(client_commit "$WORK/old" "bob: plan v3" "Bob Leroy")"
run git -C "$WORK/old" push origin HEAD:main
git -C "$WORK/old" fetch -q origin
must "coupure : push accepté, posé sur G, référence distante = commit local" "0 $G rh/direction/plan.md $lh" \
  "$RC $(up_git git s20b rev-parse main~1) $(up_git git s20b diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//') $(git -C "$WORK/old" rev-parse origin/main)"
repack

# ================== (2) Adresse épinglée avec coupure dans le temps ==================
setup_standard_upstream s20c
pin() { echo "$JOSH/git/s20c.git@$1$(enc_filter "$2").git"; }   # pin <commit amont complet> <filtre>
F0='::company-brain/'
git clone -q "$(pin "$C8" "$F0")" "$WORK/e"                       # clone épinglé avant l'octroi
e_head="$(git -C "$WORK/e" rev-parse HEAD)"
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read\n# MARQUEUR-RH-PERMS'
G="$(det_commit "$SEED_DIR" "partage: rh/ en lecture pour carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
FR=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "G = $G ; filtre : $FR ; URL : …/s20c.git@<H><filtre>.git"
git clone -q "$(view_url s20c "$FR")" "$WORK/u"
run git clone -q "$(pin "$G" "$FR")" "$WORK/pg"
must "(2) clone épinglé sur G avec :rev : mêmes identifiants (tout l'historique) que la vue non épinglée" \
  "0 $(git -C "$WORK/u" rev-list HEAD | tr '\n' ' ')" "$RC $(git -C "$WORK/pg" rev-list HEAD | tr '\n' ' ')"
must "(2) rien d'antérieur à l'octroi (contenu, messages)" "" \
  "$(list_markers "$WORK/pg" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL|MSG-MIXTE|rh: politique RH v1')"
obs "(2) références annoncées par l'adresse épinglée" "HEAD refs/heads/_<G>" \
  "$(git ls-remote "$(pin "$G" "$FR")" | awk '{print $2}' | tr '\n' ' ' | sed "s/$G/<G>/; s/ \$//")"
git -C "$WORK/e" remote set-url origin "$(pin "$G" "$FR")"
run git -C "$WORK/e" pull -q --ff-only origin main
obs "(2) pull de « main » par l'adresse épinglée" "refusé (couldn't find remote ref main)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q "couldn't find remote ref main" && echo "refusé (couldn't find remote ref main)" || echo "code $RC")"
run git -C "$WORK/e" pull -q --ff-only origin "_$G"
must "(2) clone épinglé avant l'octroi → vue épinglée sur G avec :rev : avance rapide" "0 $e_head $(git -C "$WORK/pg" rev-parse HEAD)" \
  "$RC $(git -C "$WORK/e" rev-parse HEAD~1) $(git -C "$WORK/e" rev-parse HEAD)"
reset_tick 20
write "$SEED_DIR/rh/politique-rh.md" "Politique RH v2 MARQUEUR-H2"
H2="$(det_commit "$SEED_DIR" "rh: politique v2 (H2)" "Carole Petit")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
git -C "$WORK/e" remote set-url origin "$(pin "$H2" "$FR")"
run git -C "$WORK/e" pull -q --ff-only origin "_$H2"
must "(2) avance rapide vers la vue épinglée plus récente (H2), même tête que la vue non épinglée" \
  "0 $(git -C "$WORK/pg" rev-parse HEAD) $(head_of s20c "$FR")" "$RC $(git -C "$WORK/e" rev-parse HEAD~1) $(git -C "$WORK/e" rev-parse HEAD)"
repack

write "$WORK/e/rh/politique-rh.md" "Politique RH v3 écrite par Carole"
reset_tick 100; lh="$(client_commit "$WORK/e" "carole: politique v3" "Carole Petit")"
run git -C "$WORK/e" push origin "HEAD:refs/heads/_$H2"
obs "(2) push vers le nom annoncé refs/heads/_<H2>" "refusé (Reference does not exist on remote), aucune branche créée, main inchangée" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'does not exist on remote' && echo "refusé (Reference does not exist on remote)" || echo "code $RC"), $(
    [ "$(up_git git s20c for-each-ref --format=x refs/heads | wc -l | tr -d ' ')" = 1 ] && echo "aucune branche créée" || echo "branche créée"), $(
    [ "$(up_git git s20c rev-parse main)" = "$H2" ] && echo "main inchangée" || echo "main MODIFIÉE")"
run git -C "$WORK/e" push origin HEAD:refs/heads/main
must "(2) push épinglé sur H2 vers refs/heads/main, amont toujours à H2 : accepté, posé sur H2, au bon chemin" \
  "0 $H2 rh/politique-rh.md" "$RC $(up_git git s20c rev-parse main~1) $(up_git git s20c diff --name-only "$H2" main | tr '\n' ' ' | sed 's/ $//')"
H3="$(up_git git s20c rev-parse main)"
git -C "$WORK/e" remote set-url origin "$(pin "$H3" "$FR")"
git -C "$WORK/e" fetch -q origin "_$H3"
must "(2) vue épinglée sur le nouveau commit amont = commit local (aucune réécriture)" "$lh" "$(git -C "$WORK/e" rev-parse FETCH_HEAD)"
git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s20c.git" main
reset_tick 30
write "$SEED_DIR/dev/choix-tech.md" "ADR v3 MARQUEUR-H4-CACHE"
H4="$(det_commit "$SEED_DIR" "dev: v3 (H4, caché)" "Bob Leroy")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
write "$WORK/e/rh/politique-rh.md" "Politique RH v4 écrite par Carole"
reset_tick 101; client_commit "$WORK/e" "carole: politique v4" "Carole Petit" >/dev/null
run git -C "$WORK/e" push origin HEAD:refs/heads/main
must "(2) push épinglé sur H3, amont avancé à H4 (commit caché) : refusé, amont inchangé" "refus $H4" \
  "$([ "$RC" != 0 ] && echo refus || echo accepté) $(up_git git s20c rev-parse main)"
say "preuve : $(grep1 'non-fast-forward')"

# --- (3) Adresse épinglée ET limitée à main : une seule valeur après « @ ».
run git ls-remote "$JOSH/git/s20c.git@$H4@refs/heads/main$(enc_filter "$FR").git"
r1="$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Invalid head ref' && echo "refusé (Invalid head ref)" || echo "code $RC")"
run git ls-remote "$JOSH/git/s20c.git@refs/heads/main@$H4$(enc_filter "$FR").git"
r2="$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Could not find ref' && echo "refusé (Could not find ref)" || echo "code $RC")"
obs "(3) @<commit>@refs/heads/main et @refs/heads/main@<commit>" "refusé (Invalid head ref) / refusé (Could not find ref)" "$r1 / $r2"
finish
