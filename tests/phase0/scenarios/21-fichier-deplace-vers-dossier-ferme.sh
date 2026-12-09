#!/usr/bin/env bash
# Fichier déplacé d'un dossier ouvert (dev/) vers un dossier fermé (rh/direction/) :
# pour qui ne lit pas la destination, ses anciennes versions doivent disparaître de
# l'ancien emplacement. Moyen vérifié : masquer l'ancien chemin seulement dans les
# commits antérieurs au déplacement C, avec une coupure dans le temps (:rev(<C:…)).
. "$(dirname "$0")/../lib/common.sh"
scenario 21 "DOIT TENIR + OBS" "Fichier déplacé vers un dossier fermé : :rev(<C:exclude[…,::ancien/chemin],_:…) efface ses anciennes versions, borné dans le temps ; bornes ordonnées, dossier fichier par fichier, vue d'agent, déplacement poussé à travers josh, déplacement interne à un dossier caché sans effet"
env_ensure
josh_restart_clean   # marge sous la limite de 32 paquets (voir scénario 19)

# Commande de détection des déplacements (renommages exacts) de design.md, section 7.
DETECT=(log --first-parent --diff-filter=R --find-renames=100% --name-status --format='commit %H')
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
must "G après C, bornes dans l'ordre de l'historique (<C puis <G) : aucune fuite" \
  "aucune fuite, tête : Nouveau fichier public / octroi après" "$(combo "$XG" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
obs "G après C, bornes inversées (<G puis <C) : le masquage du fichier déplacé ne s'applique plus" \
  "fuite : MARQUEUR-DEPLACE-V1 MARQUEUR-DEPLACE-V2 MARQUEUR-DEPLACE-V3, tête : Nouveau fichier public / octroi après" \
  "$(combo ":rev(<$GP:exclude[::rh/direction,::rh/private],<$C:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
XA=":rev(<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])"
say "G avant C, chaîne : $XA"
must "G avant C, bornes dans l'ordre de l'historique (<G puis <C) : aucune fuite" \
  "aucune fuite, tête : Nouveau fichier public / octroi après" "$(combo "$XA" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"
obs "G avant C, bornes inversées (<C puis <G) : rh/private/ antérieur à G redevient visible" \
  "fuite : MSG-CACHE-PRIVE, tête : Nouveau fichier public / octroi après" \
  "$(combo ":rev(<$C:exclude[::rh/direction,::dev/secret.md],<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"

# ============ Déplacement poussé à travers josh (git mv dans une vue filtrée) ============
# Une personne qui lit la source (dev/) et la destination (rh/direction/), mais pas
# rh/private/, déplace un fichier dans sa copie de la vue et pousse à travers josh.
FC=':exclude[::rh/private]'
MV="$WORK/mv"
run git clone -q "$(view_url s21 "$FC")" "$MV"; must "clone de la vue sans rh/private" 0 "$RC"
before="$(up_git git s21 rev-parse main)"; priv_before="$(up_git git s21 rev-parse main:rh/private)"
git -C "$MV" mv dev/autre.md rh/direction/autre.md
reset_tick 200
mv_local="$(client_commit "$MV" "déplacement: autre vers direction" "Carole Petit")"
run git -C "$MV" push origin HEAD:main
must "push du seul git mv à travers josh accepté" 0 "$RC"
must "l'amont avance d'un commit posé sur l'ancienne tête, qui ne contient qu'un renommage exact (R100)" \
  "$before|R100 dev/autre.md rh/direction/autre.md" \
  "$(up_git git s21 rev-parse main~1)|$(up_git git s21 diff --name-status --find-renames=100% main~1 main | tr '\t' ' ' | tr '\n' ';' | sed 's/;$//')"
say "amont après ce push : $(up_git git s21 diff --name-status --find-renames=100% main~1 main | tr '\t' ' ')"
must "la commande de détection, lancée sur l'amont, retrouve ce déplacement" \
  "R100 dev/autre.md rh/direction/autre.md" \
  "$(up_git git s21 "${DETECT[@]}" -1 main | grep '^R' | tr '\t' ' ')"
must "rh/private/, caché pour cette personne, est intact dans l'amont" "$priv_before" "$(up_git git s21 rev-parse main:rh/private)"
git -C "$MV" fetch -q origin
must "référence distante = commit local après push (aucune divergence)" "$mv_local" "$(git -C "$MV" rev-parse origin/main)"

# ============ Deux fichiers déplacés à deux moments, puis un dossier entier ============
setup_standard_upstream s21b
D="$SEED_DIR"
reset_tick 30
write "$D/dev/a.md" "A v1 MARQUEUR-A-V1"; write "$D/dev/b.md" "B v1 MARQUEUR-B-V1"
write "$D/dev/projet-x/x1.md" "X1 v1 MARQUEUR-X-V1"; write "$D/dev/projet-x/sous/x2.md" "X2 v1 MARQUEUR-X-V1B"
# ancien.md : dans le dossier, mais supprimé avant le déplacement du dossier (jamais déplacé).
write "$D/dev/projet-x/ancien.md" "Ancien MARQUEUR-ANCIEN-V1"
det_commit "$D" "dev: a, b, projet-x v1" "Bob Leroy" >/dev/null
write "$D/dev/a.md" "A v2 MARQUEUR-A-V2"; write "$D/dev/b.md" "B v2 MARQUEUR-B-V2"
write "$D/dev/projet-x/x1.md" "X1 v2 MARQUEUR-X-V2"; git -C "$D" rm -q dev/projet-x/ancien.md
det_commit "$D" "dev: a, b, projet-x v2, ancien supprimé" "Bob Leroy" >/dev/null
mkdir -p "$D/rh/direction"; git -C "$D" mv dev/a.md rh/direction/a.md
CA="$(det_commit "$D" "déplacement: a" "Diane Roux")"
write "$D/dev/b.md" "B v3 MARQUEUR-B-V3"
det_commit "$D" "dev: b v3" "Bob Leroy" >/dev/null
git -C "$D" mv dev/b.md rh/direction/b.md
CB="$(det_commit "$D" "déplacement: b" "Diane Roux")"
git -C "$D" mv dev/projet-x rh/direction/projet-x
CX="$(det_commit "$D" "déplacement: dossier projet-x" "Diane Roux")"
# Réorganisation à l'intérieur de rh/direction/ (dossier que bob ne lit pas) : ne masque rien.
git -C "$D" mv rh/direction/a.md rh/direction/archives-a.md
CI="$(det_commit "$D" "direction: réorganisation interne" "Diane Roux")"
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
must "deux fichiers déplacés à deux commits (<Ca puis <Cb, chaque période cumule les chemins à masquer)" \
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

# ====== Filtres écrits fichier par fichier à partir de la sortie de la commande de détection ======
# Règle (design.md, section 7) : un déplacement P→Q au commit C n'est retenu pour une identité
# que si Q n'est pas visible pour elle à C ET P lui est visible dans une période antérieure à C.
# Ici les droits ne changent pas pendant cette histoire : il suffit de tester les deux chemins.
detect_moves() { # detect_moves <dépôt> → « commit ancien nouveau », du plus ancien au plus récent
  git -C "$1" "${DETECT[@]}" main |
    awk '$1=="commit"{c=$2; next} $1~/^R100/{l[n++]=c" "$2" "$3} END{for(i=n-1;i>=0;i--) print l[i]}'
}
build_rev() { # build_rev <fichier « commit ancien »> <fonction période> <filtre final>
  local f="$1" per="$2" fin="$3" out="" j plist bornes
  bornes=( $(awk '!s[$1]++{print $1}' "$f") )
  for j in "${!bornes[@]}"; do
    # anciens chemins des déplacements dont le commit est la borne j ou une borne plus récente
    plist="$(awk -v b="$j" '$1!=p{n++; p=$1} n-1>=b{printf "%s::%s", (k++ ? "," : ""), $2}' "$f")"
    out="$out<${bornes[$j]}$("$per" "$plist"),"
  done
  echo ":rev(${out}_$fin)"
}
per_bob() { echo ":exclude[::rh/direction,$1]"; }
per_agent() { echo ":[::company-brain/,::dev/]:exclude[$1]"; }
bornes_of() { printf '%s' "$1" | grep -oE '<[0-9a-f]{40}' | tr -d '<' | tr '\n' ' ' | sed 's/ $//'; }
detect_moves "$D" >"$WORK/moves-all"
say "déplacements détectés (commit ancien nouveau) :"; while read -r l; do say "  $l"; done <"$WORK/moves-all"
must "la détection voit aussi la réorganisation interne à rh/direction/" \
  "$CI rh/direction/a.md rh/direction/archives-a.md" "$(grep "^$CI " "$WORK/moves-all")"

# --- bob : lit tout sauf rh/direction/.
awk '$3 ~ /^rh\/direction\// && $2 !~ /^rh\/direction\//{print $1, $2}' "$WORK/moves-all" >"$WORK/moves-bob"
FB="$(build_rev "$WORK/moves-bob" per_bob ':exclude[::rh/direction]')"
say "bob, filtre fichier par fichier : $FB"
must "bob : bornes retenues dans l'ordre de l'historique, sans la réorganisation interne" \
  "$CA $CB $CX" "$(bornes_of "$FB")"
must "bob : aucune version des fichiers déplacés (a, b, projet-x/x1, projet-x/sous/x2) ; ancien.md et public.md présents" \
  "aucune fuite ; attendus : MARQUEUR-ANCIEN-V1 MARQUEUR-PUBLIC" \
  "$(probe_b "$FB" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-(ANCIEN-V1|PUBLIC)')"
M="$WORK/m"
must "bob : dev/projet-x/x1.md et dev/projet-x/sous/x2.md absents de tous les arbres" "0" \
  "$(git -C "$M" rev-list --all --objects | awk '$2=="dev/projet-x/x1.md" || $2=="dev/projet-x/sous/x2.md"' | wc -l | tr -d ' ')"
must "bob : dev/projet-x/ancien.md, supprimé avant le déplacement, reste visible avec son historique" \
  "dev: a, b, projet-x v2, ancien supprimé|dev: a, b, projet-x v1 / Ancien MARQUEUR-ANCIEN-V1" \
  "$(git -C "$M" log --format=%s -- dev/projet-x/ancien.md | tr '\n' '|' | sed 's/|$//') / $(git -C "$M" show "$(git -C "$M" log --format=%H --diff-filter=A -- dev/projet-x/ancien.md)":dev/projet-x/ancien.md 2>&1)"

# --- Réorganisation interne à un dossier caché : borne et exclusion inutiles, vue inchangée.
cp "$WORK/moves-bob" "$WORK/moves-bob-ancien"; echo "$CI rh/direction/a.md" >>"$WORK/moves-bob-ancien"
FBX="$(build_rev "$WORK/moves-bob-ancien" per_bob ':exclude[::rh/direction]')"
say "bob, avec la réorganisation interne retenue à tort : $FBX"
head_of() { git ls-remote "$(view_url s21b ":~(history=\"no-splice\")[$1]")" refs/heads/main | cut -f1; }
hb="$(head_of "$FB")"; hbx="$(head_of "$FBX")"
must "une borne et une exclusion ajoutées pour un déplacement interne à rh/direction/ ne changent pas l'identifiant de tête de la vue" \
  "identique (40 caractères)" "$([ ${#hb} = 40 ] && [ "$hb" = "$hbx" ] && echo "identique (40 caractères)" || echo "avec : ${hbx:-aucun} ; sans : ${hb:-aucun}")"

# --- Vue d'un agent composée de plusieurs dossiers (company-brain/ et dev/), anciens chemins masqués.
awk '$3 !~ /^(company-brain|dev)\// && $2 ~ /^(company-brain|dev)\//{print $1, $2}' "$WORK/moves-all" >"$WORK/moves-agent"
FA="$(build_rev "$WORK/moves-agent" per_agent ':[::company-brain/,::dev/]')"
say "agent, filtre : $FA"
FA_DEBUT=":rev(<$CA:[::company-brain/,::dev/]:exclude[::dev/a.md,"; FA_FIN=",_:[::company-brain/,::dev/])"
must "agent : forme :rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md,…],…,_:[::company-brain/,::dev/])" \
  "$CA $CB $CX|$FA_DEBUT|$FA_FIN" \
  "$(bornes_of "$FA")|${FA:0:${#FA_DEBUT}}|${FA:$((${#FA} - ${#FA_FIN}))}"
must "agent : aucune version des fichiers déplacés, ancien.md, public.md et la skill présents" \
  "aucune fuite ; attendus : MARQUEUR-ANCIEN-V1 MARQUEUR-PUBLIC MARQUEUR-SKILL-V1 MARQUEUR-SKILL-V2" \
  "$(probe_b "$FA" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-(ANCIEN-V1|PUBLIC|SKILL-V[12])')"
must "agent : fichiers de la vue à la tête" "company-brain/SKILL.md dev/choix-tech.md dev/public.md" "$(files "$M")"

# ====================== Détection déterministe des déplacements ======================
# La passerelle n'a pas d'état : elle retrouve les déplacements dans le dépôt lui-même.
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

# Temps sur le dépôt gonflé (~47 Mio, 250 commits) + deux renommages à la fin.
K="$WORK/bulk"; seed_bulk "$K"
git -C "$K" mv petit rh-direction-petit; det_commit "$K" "dossier petit déplacé" >/dev/null
git -C "$K" mv gros/d2/f2.bin rh-direction-f2.bin; det_commit "$K" "fichier déplacé" >/dev/null
TIMEFORMAT='%R'
t_det="$( { time git -C "$K" "${DETECT[@]}" main >"$WORK/det.out"; } 2>&1 )"
say "dépôt gonflé : $(git -C "$K" rev-list --count main) commits, $(( $(pack_bytes "$K") / 1048576 )) Mio ; détection en ${t_det} s (ordre de grandeur, machine locale), $(grep -c '^R100' "$WORK/det.out") renommages trouvés ; $(git --version)"
obs "détection sur le dépôt gonflé" "2 commits avec renommage, 6 renommages" \
  "$(grep -c '^commit' "$WORK/det.out") commits avec renommage, $(grep -c '^R100' "$WORK/det.out") renommages"
# La limite de détection des renommages de git (diff.renameLimit) ne s'applique pas aux
# renommages exacts : même sortie avec la limite la plus basse.
obs "détection insensible à diff.renameLimit (valeur 1 contre valeur par défaut)" "même sortie" \
  "$([ "$(git -C "$K" -c diff.renameLimit=1 "${DETECT[@]}" main)" = "$(cat "$WORK/det.out")" ] && echo "même sortie" || echo "sortie différente")"
finish
