#!/usr/bin/env bash
# Période sans aucun accès : premier droit accordé au commit G, vue vide avant G.
. "$(dirname "$0")/../lib/common.sh"
scenario 13 "DOIT TENIR + OBS" "Premier droit accordé au commit G : la période « rien » s'écrit :empty dans :rev, rien d'antérieur à G n'est visible"
env_ensure
setup_standard_upstream s13

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }

# Un agent sans aucun droit reçoit son premier droit (rh/ en écriture) au commit G = C9.
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "agent": write'
G="$(det_commit "$SEED_DIR" "partage: rh/ pour l'agent" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13.git" main

# Construction retenue : la période « rien » s'écrit `empty` (sans deux-points, comme
# les autres périodes de :rev), toujours au premier niveau et sous no-splice.
F=":~(history=\"no-splice\")[:rev(<$G:empty,_:[::rh/])]"
V="$(view_url s13 "$F")"
say "G = $G"
say "filtre : $F"

run git clone -q "$V" "$WORK/a"; must "clone de la vue" 0 "$RC"
must "fichiers de la vue : rh/ dans son état à G" \
  "rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" "$(files "$WORK/a")"
must "l'historique commence au commit G (un seul commit, sans parent)" "1 partage: rh/ pour l'agent" \
  "$(git -C "$WORK/a" rev-list --count --all) $(git -C "$WORK/a" log --format=%s --max-parents=0 HEAD)"
must "aucun contenu antérieur à G dans les objets (grille v1, anciens .permissions, dev, racine, skill)" "" \
  "$(list_markers "$WORK/a" 'MARQUEUR-(SECRET-GRILLE-V1|RH-PERMS|DEV-V[12]|RACINE|ORG|SKILL-V[12])')"
must "aucun message antérieur à G dans les objets" "" \
  "$(all_content "$WORK/a" | LC_ALL=C grep -aoE 'MSG-[A-Z-]+|rh: politique RH v1|init: racine' | sort -u | tr '\n' ' ')"
must "aucun nom de chemin hors rh/ dans les arbres" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(dev|company-brain|\.org|choix-tech.md|SKILL.md|admins.yaml)$' | tr '\n' ' ')"

# Push à travers la vue.
write "$WORK/a/rh/politique-rh.md" "Politique RH v2 écrite par l'agent"
reset_tick 100
local_head="$(client_commit "$WORK/a" "agent: politique v2" "Agent Robot")"
run git -C "$WORK/a" push origin HEAD:main
must "push accepté" 0 "$RC"
must "l'amont avance d'un commit posé sur G" "$G" "$(up_git git s13 rev-parse main~1)"
must "seul rh/politique-rh.md change dans l'amont" "rh/politique-rh.md" \
  "$(up_git git s13 diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
must "contenu poussé présent dans l'amont" "Politique RH v2 écrite par l'agent" "$(up_git git s13 show main:rh/politique-rh.md)"
git -C "$WORK/a" fetch -q origin
must "référence distante = commit local après push (aucune réécriture)" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# --- Écritures de la période « rien » : toutes équivalentes, sauf avec un double « :: ».
probe_empty() { # probe_empty <écriture> : « vue correcte » ou symptôme
  local d="$WORK/p" f=":~(history=\"no-splice\")[:rev(<$G:$1,_:[::rh/])]"
  rm -rf "$d"; run git clone -q "$(view_url s13 "$f")" "$d"
  if [ "$RC" != 0 ]; then echo "refusée ($(grep1 'Invalid|error' | cut -c1-40))"
  elif [ "$(git -C "$d" rev-list --count --all)" = 2 ] && [ -z "$(list_markers "$d" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE')" ]; then echo "vue correcte"
  else echo "vue incorrecte"; fi
}
obs "autres écritures de la période « rien » : [] / exclude[:/] / :empty" \
  "vue correcte / vue correcte / vue correcte" \
  "$(probe_empty '[]') / $(probe_empty 'exclude[:/]') / $(probe_empty ':empty')"
obs "écriture « ::[] » (deux-points doublés devant une composition)" "refusée (remote: Invalid workspace:)" "$(probe_empty ':[]')"

F_SPLICE=":rev(<$G:empty,_:[::rh/])"
run git clone -q "$(view_url s13 "$F_SPLICE")" "$WORK/splice"
obs "même filtre SANS no-splice : l'historique antérieur de rh/ est greffé" \
  "fuite : MARQUEUR-SECRET-GRILLE-V1 MSG-CACHE-RH-SEUL" \
  "$(n=$(list_markers "$WORK/splice" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL'); [ -n "$n" ] && echo "fuite : ${n% }" || echo "pas de fuite")"

# --- Vue entièrement vide (personne sans aucun droit).
run git clone "$(view_url s13 ':empty')" "$WORK/vide"
obs "clone d'une vue :empty" "réussi (code 0), dépôt vide sans commit, avertissement « cloned an empty repository »" \
  "$([ "$RC" = 0 ] && echo "réussi (code 0)" || echo "échec (code $RC)"), $(git -C "$WORK/vide" rev-parse -q --verify HEAD >/dev/null 2>&1 && echo "dépôt NON vide" || echo "dépôt vide sans commit"), $(printf '%s' "$OUT" | grep -q 'cloned an empty repository' && echo "avertissement « cloned an empty repository »" || echo "sans avertissement")"
run git clone -q "$(view_url s13 '::inexistant/')" "$WORK/vide2"
obs "clone d'une vue sur un dossier qui n'existe pas (::inexistant/)" "réussi, dépôt vide" \
  "$([ "$RC" = 0 ] && echo "réussi" || echo "échec"), $(git -C "$WORK/vide2" rev-parse -q --verify HEAD >/dev/null 2>&1 && echo "dépôt NON vide" || echo "dépôt vide")"
git init -q "$WORK/e"; write "$WORK/e/x.md" "tentative"; client_commit "$WORK/e" "tentative" "Agent Robot" >/dev/null
avant="$(up_git git s13 rev-parse main)"
run git -C "$WORK/e" push "$(view_url s13 ':empty')" HEAD:main
obs "push vers une vue :empty" "refusé (hook declined), amont inchangé" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'hook declined' && echo "refusé (hook declined)" || echo "code $RC"), $([ "$(up_git git s13 rev-parse main)" = "$avant" ] && echo "amont inchangé" || echo "amont MODIFIÉ")"

# --- Droit retiré puis redonné : octroi G1, révocation R, nouvel octroi G2 sur rh/.
setup_standard_upstream s13b
reset_tick 9
write "$SEED_DIR/rh/.permissions" "octroi 1 MARQUEUR-OCTROI-1"
G1="$(det_commit "$SEED_DIR" "octroi 1" "Etienne Durand")"
write "$SEED_DIR/rh/periode1.md" "Travail période 1 MARQUEUR-PERIODE-1"
det_commit "$SEED_DIR" "rh: travail période 1 MSG-PERIODE-1" "Carole Petit" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13b.git" main
FP1=":~(history=\"no-splice\")[:rev(<$G1:empty,_:[::rh/])]"
git clone -q "$(view_url s13b "$FP1")" "$WORK/p1"            # clone pendant la période 1
p1_head="$(git -C "$WORK/p1" rev-parse HEAD)"
write "$SEED_DIR/rh/.permissions" "révoqué"
R="$(det_commit "$SEED_DIR" "révocation" "Etienne Durand")"
write "$SEED_DIR/rh/trou.md" "Écrit pendant la révocation MARQUEUR-TROU"
det_commit "$SEED_DIR" "rh: pendant la révocation MSG-TROU" "Carole Petit" >/dev/null
git -C "$SEED_DIR" rm -q rh/periode1.md
det_commit "$SEED_DIR" "rh: retrait période 1 MSG-RETRAIT" "Carole Petit" >/dev/null
write "$SEED_DIR/rh/.permissions" "octroi 2"
G2="$(det_commit "$SEED_DIR" "octroi 2" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13b.git" main
M='MARQUEUR-PERIODE-1|MSG-PERIODE-1|MSG-TROU|MSG-RETRAIT|MARQUEUR-OCTROI-1'

FALL=":~(history=\"no-splice\")[:rev(<$G1:empty,<$R:[::rh/],<$G2:empty,_:[::rh/])]"
say "filtre toutes périodes : $FALL"
run git clone -q "$(view_url s13b "$FALL")" "$WORK/all"
obs "toutes les périodes écrites dans :rev : la 1re période reste visible" \
  "commits : octroi 1 / rh: travail période 1 MSG-PERIODE-1 / révocation / octroi 2 ; fuite : MARQUEUR-OCTROI-1 MARQUEUR-PERIODE-1 MSG-PERIODE-1" \
  "commits : $(git -C "$WORK/all" log --reverse --format=%s | sed 's/$/ \//' | tr '\n' ' ' | sed 's/ \/ $//') ; fuite : $(list_markers "$WORK/all" "$M" | sed 's/ $//')"
obs "toutes périodes : le commit de révocation a un arbre vide dans la vue" "arbre vide" \
  "$([ -z "$(git -C "$WORK/all" ls-tree "$(git -C "$WORK/all" log --format=%H --grep='^révocation$' -1)")" ] && echo "arbre vide" || echo "arbre non vide")"
git -C "$WORK/p1" remote set-url origin "$(view_url s13b "$FALL")"
run git -C "$WORK/p1" pull -q --ff-only origin main
obs "toutes périodes : le clone fait pendant la période 1 avance en rapide" "avance rapide" \
  "$([ "$RC" = 0 ] && git -C "$WORK/p1" merge-base --is-ancestor "$p1_head" HEAD && echo "avance rapide" || echo "refusée (code $RC)")"

FLAST=":~(history=\"no-splice\")[:rev(<$G2:empty,_:[::rh/])]"
say "filtre dernière période seulement : $FLAST"
run git clone -q "$(view_url s13b "$FLAST")" "$WORK/last"
must "dernière période seulement : clone réussi" 0 "$RC"
must "dernière période seulement : aucun commit, contenu ni message des périodes antérieures" \
  "1 octroi 2 ; fuite : " \
  "$(git -C "$WORK/last" rev-list --count --all) $(git -C "$WORK/last" log --format=%s -1) ; fuite : $(list_markers "$WORK/last" "$M")"
obs "dernière période : un fichier écrit pendant la révocation et toujours présent à G2 est visible (état à G2)" \
  "visible, message caché" \
  "$(git -C "$WORK/last" cat-file -e HEAD:rh/trou.md 2>/dev/null && echo visible || echo invisible), $(list_markers "$WORK/last" 'MSG-TROU' | grep -q . && echo "message visible" || echo "message caché")"
git -C "$WORK/p1" remote set-url origin "$(view_url s13b "$FLAST")"
run git -C "$WORK/p1" pull -q --ff-only origin main
obs "dernière période : un clone fait pendant la période 1 ne peut pas avancer (histoires sans lien)" \
  "refusée (Diverging branches)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Diverging branches' && echo "refusée (Diverging branches)" || echo "code $RC")"
finish
