#!/usr/bin/env bash
# Push hors périmètre : écrire depuis une vue dans un chemin qu'elle ne montre pas.
. "$(dirname "$0")/../lib/common.sh"
scenario 05 "DOIT TENIR + OBS" "Un push vers un chemin caché ne modifie jamais l'amont ; on consigne la réaction de josh"
env_ensure

# --- (a) Vue composée : création de fichiers dans rh/ et .org/, absents de la vue.
setup_standard_upstream s05a
F=':[::company-brain/,::dev/]'
say "(a) filtre : $F — création de rh/grille-salaires.md, rh/nouveau.md, .org/admins.yaml"
C="$WORK/a"; git clone -q "$(view_url s05a "$F")" "$C"
write "$C/rh/grille-salaires.md" "PIRATE"
write "$C/rh/nouveau.md" "PIRATE"
write "$C/.org/admins.yaml" "admins: [mallory]"
reset_tick 100; la="$(client_commit "$C" "mallory: hors vue" "Mallory")"
run git -C "$C" push origin HEAD:main
must "(a) amont inchangé (main = C8)" "$C8" "$(up_git git s05a rev-parse main)"
obs "(a) réponse de josh au push" "code 0, REWRITE, aucun commit amont" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s05a rev-parse main)" = "$C8" ] && echo ', aucun commit amont')"
say "preuve : $(grep1 'REWRITE')"
git -C "$C" fetch -q origin
obs "(a) état du clone après fetch" "divergent (le commit local n'existe pas côté serveur)" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$la" ] && echo "aligné" || echo "divergent (le commit local n'existe pas côté serveur)")"

# --- (b) Vue avec exclusion : recréer le fichier exclu, dont le dossier est visible.
setup_standard_upstream s05b
F='::rh/:exclude[::rh/grille-salaires.md]'
say "(b) filtre : $F — écriture de rh/grille-salaires.md (fichier caché, dossier visible)"
C="$WORK/b"; git clone -q "$(view_url s05b "$F")" "$C"
write "$C/rh/grille-salaires.md" "PIRATE"
reset_tick 110; client_commit "$C" "mallory: écrase la grille" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(b) grille de l'amont intacte" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" "$(up_git git s05b show main:rh/grille-salaires.md)"
obs "(b) réponse de josh au push" "code 0, REWRITE, aucun commit amont" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s05b rev-parse main)" = "$C8" ] && echo ', aucun commit amont')"

# --- (c) Commit mixte : une modification légitime + une écriture hors vue.
setup_standard_upstream s05c
F=':[::company-brain/,::dev/]'
say "(c) filtre : $F — un même commit modifie dev/ (visible) et crée rh/pirate.md (caché)"
C="$WORK/c"; git clone -q "$(view_url s05c "$F")" "$C"
write "$C/dev/choix-tech.md" "ADR v3 légitime"
write "$C/rh/pirate.md" "PIRATE"
reset_tick 120; client_commit "$C" "mixte: dev + rh" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(c) rien n'est écrit sous rh/ dans l'amont" "$(up_git git s05c rev-parse "$C8:rh")" "$(up_git git s05c rev-parse main:rh)"
obs "(c) sort de la partie légitime (dev/)" "publiée, partie cachée ignorée en silence" \
  "$(if [ "$(up_git git s05c show main:dev/choix-tech.md)" = "ADR v3 légitime" ]; then echo "publiée, partie cachée ignorée en silence"; else echo "non publiée (code $RC)"; fi)"

# --- (d) Supprimer un dossier visible qui contient un fichier caché.
setup_standard_upstream s05d
F='::rh/:exclude[::rh/grille-salaires.md]'
say "(d) filtre : $F — git rm -r rh/"
C="$WORK/d"; git clone -q "$(view_url s05d "$F")" "$C"
git -C "$C" rm -q -r rh
reset_tick 130; client_commit "$C" "suppression de rh/" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(d) le fichier caché rh/grille-salaires.md survit dans l'amont" "Grille v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s05d show main:rh/grille-salaires.md 2>&1)"
obs "(d) fichiers restant sous rh/ dans l'amont" "rh/grille-salaires.md" \
  "$(up_git git s05d ls-tree -r --name-only main rh | tr '\n' ' ' | sed 's/ $//')"
finish
