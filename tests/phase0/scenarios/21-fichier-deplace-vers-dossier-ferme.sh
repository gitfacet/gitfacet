#!/usr/bin/env bash
# Fichier déplacé d'un dossier ouvert (dev/) vers un dossier fermé (rh/direction/) :
# pour qui ne lit pas la destination, ses anciennes versions doivent disparaître de
# l'ancien emplacement. Moyen vérifié : masquer l'ancien chemin seulement dans les
# commits antérieurs au déplacement C, avec une coupure dans le temps (:rev(<C:…)).
. "$(dirname "$0")/../lib/common.sh"
scenario 21 "DOIT TENIR + OBS" "Fichier déplacé vers un dossier fermé : :rev(<C:exclude[…,::ancien/chemin],_:…) efface ses anciennes versions, borné dans le temps"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
subjects() { git -C "$1" log --format=%s "${2:-HEAD}" | tr '\n' '|' | sed 's/|$//'; }
leak() { local n; n="$(list_markers "$1" "$2")"; [ -n "$n" ] && echo "fuite : ${n% }" || echo "aucune fuite"; }
# Contenus et messages qui ne doivent pas atteindre bob.
SECRETS='MARQUEUR-DEPLACE-V[0-9]|MSG-SECRET-SEUL|MSG-SECRET-V1|MSG-DEPLACEMENT|MSG-DIRECTION-V4'

# ============================ Jeu de données ============================
setup_standard_upstream s21
D="$SEED_DIR"; push21() { git -C "$D" push -q "$UPSTREAM/git/s21.git" main; }
reset_tick 9
write "$D/dev/secret.md" "Secret v1 MARQUEUR-DEPLACE-V1"
det_commit "$D" "dev: secret v1 MSG-SECRET-V1" "Bob Leroy" >/dev/null
write "$D/dev/secret.md" "Secret v2 MARQUEUR-DEPLACE-V2"
det_commit "$D" "dev: secret v2 MSG-SECRET-SEUL" "Bob Leroy" >/dev/null
# Octroi d'un autre dossier (rh/private/) à bob AVANT le déplacement (variante « G avant C »).
write "$D/rh/private/.permissions" "octroi avant MARQUEUR-OCTROI-AVANT"
GA="$(det_commit "$D" "partage: rh/private pour bob (avant)" "Etienne Durand")"
write "$D/dev/secret.md" "Secret v3 MARQUEUR-DEPLACE-V3"
write "$D/dev/autre.md" "Autre v1 MARQUEUR-AUTRE-V1"
det_commit "$D" "mixte: secret v3 et autre MSG-SECRET-MIXTE" "Bob Leroy" >/dev/null
push21
# bob (tout sauf rh/direction) clone AVANT le déplacement.
F0=':exclude[::rh/direction]'
git clone -q "$(view_url s21 "$F0")" "$WORK/old"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
# C : déplacement seul, sans modification (renommage exact, même blob).
mkdir -p "$D/rh/direction"; git -C "$D" mv dev/secret.md rh/direction/secret.md
C="$(det_commit "$D" "déplacement: secret vers direction MSG-DEPLACEMENT" "Diane Roux")"
write "$D/rh/direction/secret.md" "Secret v4 MARQUEUR-DEPLACE-V4"
det_commit "$D" "direction: secret v4 MSG-DIRECTION-V4" "Diane Roux" >/dev/null
# Octroi de rh/private/ APRÈS le déplacement (variante « G après C »).
write "$D/rh/private/.permissions" "octroi après MARQUEUR-OCTROI-APRES"
GP="$(det_commit "$D" "partage: rh/private pour bob (après)" "Etienne Durand")"
write "$D/dev/autre.md" "Autre v2 MARQUEUR-AUTRE-V2"
det_commit "$D" "dev: autre v2" "Bob Leroy" >/dev/null
# Un fichier différent recréé plus tard à l'ancien chemin.
write "$D/dev/secret.md" "Nouveau fichier public MARQUEUR-NOUVEAU-SECRET"
R="$(det_commit "$D" "dev: nouveau fichier au même nom" "Bob Leroy")"
push21
say "C (déplacement) = $C"

# ===================== Vue de bob avec masquage borné =====================
F=":~(history=\"no-splice\")[:rev(<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]"
say "filtre : $F"
B="$WORK/bob"
run git clone -q "$(view_url s21 "$F")" "$B"; must "clone neuf de bob" 0 "$RC"
must "aucune version v1, v2, v3 (ni v4) du fichier déplacé dans les objets téléchargés" "" \
  "$(list_markers "$B" 'MARQUEUR-DEPLACE-V[0-9]')"
must "aucun message des commits qui ne touchaient que ce fichier (v1, v2), du déplacement ni de la destination" "" \
  "$(list_markers "$B" "$SECRETS")"
must "un seul contenu porte le nom dev/secret.md dans tout l'historique : le fichier recréé" \
  "$(git -C "$B" rev-parse HEAD:dev/secret.md)" \
  "$(git -C "$B" rev-list --all --objects | awk '$2=="dev/secret.md"{print $1}' | sort -u | tr '\n' ' ' | sed 's/ $//')"
must "dev/secret.md absent de tous les arbres antérieurs au fichier recréé" "" \
  "$(for h in $(git -C "$B" rev-list HEAD~1); do git -C "$B" ls-tree -r --name-only "$h" | grep -x dev/secret.md; done | sort -u)"
must "le fichier recréé plus tard à dev/secret.md est visible (masquage borné dans le temps)" \
  "Nouveau fichier public MARQUEUR-NOUVEAU-SECRET" "$(git -C "$B" show HEAD:dev/secret.md 2>&1)"
must "fichiers de la vue" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/autre.md dev/choix-tech.md dev/secret.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/.permissions rh/private/notes.md" \
  "$(files "$B")"
must "le reste de dev/ et son historique sont intacts (journal de dev/autre.md et dev/choix-tech.md)" \
  "dev: autre v2|mixte: secret v3 et autre MSG-SECRET-MIXTE / mixte: ADR et grille MSG-MIXTE|dev: choix tech v1" \
  "$(git -C "$B" log --format=%s -- dev/autre.md | tr '\n' '|' | sed 's/|$//') / $(git -C "$B" log --format=%s -- dev/choix-tech.md | tr '\n' '|' | sed 's/|$//')"
must "le dépôt amont n'est pas modifié par le filtrage (tête = R, historique du fichier intact)" \
  "$R 5" "$(up_git git s21 rev-parse main) $(up_git git s21 log --follow --format=%h main -- rh/direction/secret.md | wc -l | tr -d ' ')"

obs "commits de la vue de bob : le déplacement C et le commit v1/v2 n'apparaissent pas" \
  "dev: nouveau fichier au même nom|dev: autre v2|partage: rh/private pour bob (après)|mixte: secret v3 et autre MSG-SECRET-MIXTE|partage: rh/private pour bob (avant)|skill: company brain v2|rh: notes privées MSG-CACHE-PRIVE|mixte: ADR et grille MSG-MIXTE|dev: choix tech v1|rh: grille MSG-CACHE-RH-SEUL|rh: politique RH v1|skill: company brain v1|init: racine et .org" \
  "$(subjects "$B")"
MIX="$(git -C "$B" log --format=%H --grep=MSG-SECRET-MIXTE)"
obs "commit mixte v3 : message d'origine visible, son diff ne montre que dev/autre.md" \
  "mixte: secret v3 et autre MSG-SECRET-MIXTE / dev/autre.md" \
  "$(git -C "$B" log -1 --format=%s "$MIX") / $(git -C "$B" show --name-only --format= "$MIX" | tr '\n' ' ' | sed 's/ $//')"
FNS=":rev(<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])"
obs "même filtre SANS no-splice : même vue (no-splice sans effet ici, gardé par cohérence)" "même vue" \
  "$([ "$(git ls-remote "$(view_url s21 "$FNS")" refs/heads/main | cut -f1)" = "$(git -C "$B" rev-parse HEAD)" ] && echo "même vue" || echo "différente")"

# --- Push de bob à travers cette vue.
before="$(up_git git s21 rev-parse main)"; dir_before="$(up_git git s21 rev-parse main:rh/direction)"
write "$B/dev/autre.md" "Autre v3 poussé par Bob"
reset_tick 100
local_head="$(client_commit "$B" "bob: autre v3" "Bob Leroy")"
run git -C "$B" push origin HEAD:main
must "push de bob accepté" 0 "$RC"
must "l'amont avance d'un commit posé sur R, seul dev/autre.md change" "$before dev/autre.md" \
  "$(up_git git s21 rev-parse main~1) $(up_git git s21 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "rh/direction/ intact dans l'amont, contenu poussé présent" "$dir_before|Autre v3 poussé par Bob" \
  "$(up_git git s21 rev-parse main:rh/direction)|$(up_git git s21 show main:dev/autre.md)"
git -C "$B" fetch -q origin
must "référence distante = commit local après push (aucune divergence)" "$local_head" "$(git -C "$B" rev-parse origin/main)"

# --- Une personne qui lit aussi rh/direction voit le déplacement normalement.
run git clone -q "$(view_url s21 ':/')" "$WORK/diane"; must "clone de la vue complète" 0 "$RC"
must "lectrice de rh/direction : git log --follow montre tout l'historique du fichier" \
  "direction: secret v4 MSG-DIRECTION-V4|déplacement: secret vers direction MSG-DEPLACEMENT|mixte: secret v3 et autre MSG-SECRET-MIXTE|dev: secret v2 MSG-SECRET-SEUL|dev: secret v1 MSG-SECRET-V1" \
  "$(git -C "$WORK/diane" log --follow --format=%s -- rh/direction/secret.md | tr '\n' '|' | sed 's/|$//')"

# =============== Clone de bob fait AVANT le déplacement (filtre F0) ===============
O="$WORK/old"
git -C "$O" remote set-url origin "$(view_url s21 "$F")"
o0="$(obj_count "$O")"; b0="$(pack_bytes "$O")"
run git -C "$O" fetch origin
obs "clone antérieur au déplacement, git fetch de la nouvelle vue" "mise à jour forcée (forced update)" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "mise à jour forcée (forced update)" || echo "avance rapide")"
say "téléchargé par ce fetch : $(( $(obj_count "$O") - o0 )) objets, $(( $(pack_bytes "$O") - b0 )) octets"
obs "historique réécrit à partir du premier commit qui touchait l'ancien chemin (dernier commit commun)" \
  "skill: company brain v2" "$(git -C "$O" log -1 --format=%s "$(git -C "$O" merge-base "$old_head" origin/main)")"
say "commits de l'ancien clone qui disparaissent : $(git -C "$O" rev-list --count "$old_head" --not origin/main) ; nouveaux identifiants : $(git -C "$O" rev-list --count origin/main --not "$old_head")"
obs "anciennes versions encore sur le disque de l'ancien clone avant nettoyage" \
  "présentes : MARQUEUR-DEPLACE-V1 MARQUEUR-DEPLACE-V2 MARQUEUR-DEPLACE-V3" \
  "$(n=$(list_markers "$O" 'MARQUEUR-DEPLACE-V[0-9]'); [ -n "$n" ] && echo "présentes : ${n% }" || echo absentes)"
git -C "$O" reset -q --hard origin/main
git -C "$O" reflog expire --expire=now --all
git -C "$O" gc -q --prune=now
obs "après reset --hard origin/main + reflog expire --expire=now --all + gc --prune=now" "absentes" \
  "$([ -n "$(list_markers "$O" 'MARQUEUR-DEPLACE-V[0-9]')" ] && echo présentes || echo absentes)"

# ===================== Combinaison avec un autre octroi G =====================
# bob ne lit pas rh/private/ avant G. Chaque période porte la réunion des restrictions en
# vigueur ; les bornes s'écrivent de la plus ancienne à la plus récente (la première règle
# qui correspond l'emporte, et les ancêtres de la borne ancienne sont aussi ancêtres de la
# récente).
PRIV='MSG-CACHE-PRIVE|MARQUEUR-OCTROI-AVANT'
combo() { # combo <filtre> <marqueurs interdits> → « aucune fuite » ou « fuite : … »
  local d="$WORK/k"; rm -rf "$d"; run git clone -q "$(view_url s21 ":~(history=\"no-splice\")[$1]")" "$d"
  [ "$RC" = 0 ] || { echo "clone en échec ($RC) $(grep1 "error|fatal|remote" | cut -c1-120)"; return; }
  echo "$(leak "$d" "$2"), tête : $(git -C "$d" show HEAD:dev/secret.md 2>&1 | sed 's/ MARQUEUR.*//') / $(git -C "$d" show HEAD:rh/private/.permissions 2>&1 | sed 's/ MARQUEUR.*//')"
}
XG=":rev(<$C:exclude[::rh/direction,::rh/private,::dev/secret.md],<$GP:exclude[::rh/direction,::rh/private],_:exclude[::rh/direction])"
say "G après C, chaîne : $XG"
obs "G après C, bornes dans l'ordre de l'historique (<C puis <G)" \
  "aucune fuite, tête : Nouveau fichier public / octroi après" "$(combo "$XG" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
obs "G après C, bornes inversées (<G puis <C) : le masquage du fichier déplacé ne s'applique plus" \
  "fuite : MARQUEUR-DEPLACE-V1 MARQUEUR-DEPLACE-V2 MARQUEUR-DEPLACE-V3, tête : Nouveau fichier public / octroi après" \
  "$(combo ":rev(<$GP:exclude[::rh/direction,::rh/private],<$C:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
XA=":rev(<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])"
say "G avant C, chaîne : $XA"
obs "G avant C, bornes dans l'ordre de l'historique (<G puis <C)" \
  "aucune fuite, tête : Nouveau fichier public / octroi après" "$(combo "$XA" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"
obs "G avant C, bornes inversées (<C puis <G) : rh/private/ antérieur à G redevient visible" \
  "fuite : MSG-CACHE-PRIVE, tête : Nouveau fichier public / octroi après" \
  "$(combo ":rev(<$C:exclude[::rh/direction,::dev/secret.md],<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"

# ============ Deux fichiers déplacés à deux moments, puis un dossier entier ============
setup_standard_upstream s21b
D="$SEED_DIR"
reset_tick 30
write "$D/dev/a.md" "A v1 MARQUEUR-A-V1"; write "$D/dev/b.md" "B v1 MARQUEUR-B-V1"
write "$D/dev/projet-x/x1.md" "X1 v1 MARQUEUR-X-V1"; write "$D/dev/projet-x/sous/x2.md" "X2 v1 MARQUEUR-X-V1B"
det_commit "$D" "dev: a, b, projet-x v1" "Bob Leroy" >/dev/null
write "$D/dev/a.md" "A v2 MARQUEUR-A-V2"; write "$D/dev/b.md" "B v2 MARQUEUR-B-V2"
write "$D/dev/projet-x/x1.md" "X1 v2 MARQUEUR-X-V2"
det_commit "$D" "dev: a, b, projet-x v2" "Bob Leroy" >/dev/null
mkdir -p "$D/rh/direction"; git -C "$D" mv dev/a.md rh/direction/a.md
CA="$(det_commit "$D" "déplacement: a" "Diane Roux")"
write "$D/dev/b.md" "B v3 MARQUEUR-B-V3"
det_commit "$D" "dev: b v3" "Bob Leroy" >/dev/null
git -C "$D" mv dev/b.md rh/direction/b.md
CB="$(det_commit "$D" "déplacement: b" "Diane Roux")"
git -C "$D" mv dev/projet-x rh/direction/projet-x
CX="$(det_commit "$D" "déplacement: dossier projet-x" "Diane Roux")"
write "$D/dev/public.md" "Public MARQUEUR-PUBLIC"
det_commit "$D" "dev: public" "Bob Leroy" >/dev/null
git -C "$D" push -q "$UPSTREAM/git/s21b.git" main
probe_b() { # probe_b <filtre :rev> <marqueurs interdits> <marqueurs attendus>
  local d="$WORK/m"; rm -rf "$d"; run git clone -q "$(view_url s21b ":~(history=\"no-splice\")[$1]")" "$d"
  [ "$RC" = 0 ] || { echo "clone en échec ($RC) $(grep1 "error|fatal|remote" | cut -c1-120)"; return; }
  echo "$(leak "$d" "$2") ; attendus : $(list_markers "$d" "$3" | sed 's/ $//')"
}
X2=":rev(<$CA:exclude[::rh/direction,::dev/a.md,::dev/b.md],<$CB:exclude[::rh/direction,::dev/b.md],_:exclude[::rh/direction])"
say "deux fichiers, chaîne : $X2"
obs "deux fichiers déplacés à deux commits (<Ca puis <Cb, chaque période cumule les chemins à masquer)" \
  "aucune fuite ; attendus : MARQUEUR-PUBLIC MARQUEUR-X-V1 MARQUEUR-X-V2" \
  "$(probe_b "$X2" 'MARQUEUR-[AB]-V[0-9]' 'MARQUEUR-(X-V[12]|PUBLIC)')"
XX=":rev(<$CX:exclude[::rh/direction,::dev/projet-x],_:exclude[::rh/direction])"
say "dossier entier, chaîne : $XX"
obs "dossier entier déplacé (git mv dev/projet-x rh/direction/projet-x) : même mécanisme avec le chemin du dossier" \
  "aucune fuite ; attendus : MARQUEUR-A-V1 MARQUEUR-A-V2 MARQUEUR-B-V1 MARQUEUR-B-V2 MARQUEUR-B-V3 MARQUEUR-PUBLIC" \
  "$(probe_b "$XX" 'MARQUEUR-X-V[0-9B]+' 'MARQUEUR-([AB]-V[0-9]|PUBLIC)')"
X3=":rev(<$CA:exclude[::rh/direction,::dev/a.md,::dev/b.md,::dev/projet-x],<$CB:exclude[::rh/direction,::dev/b.md,::dev/projet-x],<$CX:exclude[::rh/direction,::dev/projet-x],_:exclude[::rh/direction])"
obs "les trois déplacements dans une seule chaîne (<Ca, <Cb, <Cx)" "aucune fuite ; attendus : MARQUEUR-PUBLIC" \
  "$(probe_b "$X3" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-PUBLIC')"

# ====================== Détection déterministe des déplacements ======================
# La passerelle n'a pas d'état : elle retrouve les déplacements dans le dépôt lui-même.
DETECT=(log --first-parent --diff-filter=R --find-renames=100% --name-status --format='commit %H')
say "détection : git ${DETECT[*]} main"
T="$WORK/det"; git init -q "$T"; reset_tick 300
mkdir -p "$T/dev/projet-x/sous" "$T/rh/direction"
for f in seul renmod deladd copie branche; do write "$T/dev/$f.md" "contenu $f"; done
write "$T/dev/jumeau-1.md" "contenu identique"; write "$T/dev/jumeau-2.md" "contenu identique"
write "$T/dev/projet-x/x1.md" "x1"; write "$T/dev/projet-x/sous/x2.md" "x2"; write "$T/garde.md" "g"
det_commit "$T" "init" >/dev/null
git -C "$T" mv dev/seul.md rh/direction/seul.md;           det_commit "$T" "renommage seul" >/dev/null
git -C "$T" mv dev/renmod.md rh/direction/renmod.md
write "$T/rh/direction/renmod.md" "contenu renmod modifié";  det_commit "$T" "renommage + modification" >/dev/null
git -C "$T" rm -q dev/deladd.md;                            det_commit "$T" "suppression" >/dev/null
write "$T/rh/direction/deladd.md" "contenu deladd";          det_commit "$T" "ajout du même contenu" >/dev/null
cp "$T/dev/copie.md" "$T/rh/direction/copie.md";            det_commit "$T" "copie" >/dev/null
git -C "$T" rm -q dev/copie.md;                             det_commit "$T" "suppression de l'original" >/dev/null
git -C "$T" rm -q dev/jumeau-1.md dev/jumeau-2.md
write "$T/rh/direction/autre-nom.md" "contenu identique"; write "$T/rh/direction/jumeau-2.md" "contenu identique"
det_commit "$T" "jumeaux" >/dev/null
git -C "$T" mv dev/projet-x rh/direction/projet-x;          det_commit "$T" "dossier" >/dev/null
git -C "$T" checkout -q -b cote; git -C "$T" mv dev/branche.md rh/direction/branche.md
det_commit "$T" "renommage sur une branche" >/dev/null
git -C "$T" checkout -q main; write "$T/garde.md" "g2"; det_commit "$T" "main avance" >/dev/null
git -C "$T" merge -q --no-ff -m "fusion de la branche" cote
detect() { git -C "$1" "${DETECT[@]}" main | while read -r a b c; do
  case "$a" in commit) printf '[%s] ' "$(git -C "$1" log -1 --format=%s "$b")" ;; R100) printf '%s>%s ' "$b" "$c" ;; esac; done | sed 's/ $//'; }
obs "renommages exacts détectés (commit de la ligne principale, ancien>nouveau)" \
  "[fusion de la branche] dev/branche.md>rh/direction/branche.md [dossier] dev/projet-x/sous/x2.md>rh/direction/projet-x/sous/x2.md dev/projet-x/x1.md>rh/direction/projet-x/x1.md [jumeaux] dev/jumeau-1.md>rh/direction/autre-nom.md dev/jumeau-2.md>rh/direction/jumeau-2.md [renommage seul] dev/seul.md>rh/direction/seul.md" \
  "$(detect "$T")"
say "non détectés : renommage + modification dans le même commit, suppression puis ajout (2 commits), copie puis suppression (2 commits)"
say "jumeaux de même contenu : appariement par nom de fichier identique d'abord (jumeau-2>jumeau-2), le reste dans l'ordre des noms"
say "dossier : un renommage par fichier, le dossier n'apparaît pas en tant que tel"

# Temps sur le dépôt gonflé (~47 Mo, 250 commits) + deux renommages à la fin.
K="$WORK/bulk"; seed_bulk "$K"
git -C "$K" mv petit rh-direction-petit; det_commit "$K" "dossier petit déplacé" >/dev/null
git -C "$K" mv gros/d2/f2.bin rh-direction-f2.bin; det_commit "$K" "fichier déplacé" >/dev/null
TIMEFORMAT='%R'
t_det="$( { time git -C "$K" "${DETECT[@]}" main >"$WORK/det.out"; } 2>&1 )"
say "dépôt gonflé : $(git -C "$K" rev-list --count main) commits, $(( $(pack_bytes "$K") / 1048576 )) Mo ; détection en ${t_det} s, $(grep -c '^R100' "$WORK/det.out") renommages trouvés"
obs "détection sur le dépôt gonflé" "2 commits avec renommage, 6 renommages" \
  "$(grep -c '^commit' "$WORK/det.out") commits avec renommage, $(grep -c '^R100' "$WORK/det.out") renommages"
finish
