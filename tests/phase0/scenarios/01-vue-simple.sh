#!/usr/bin/env bash
# Vue filtrée simple : une personne qui ne lit que rh/ clone le dépôt.
. "$(dirname "$0")/../lib/common.sh"
scenario 01 "DOIT TENIR" "Une vue limitée à rh/ ne contient aucun objet (contenu, nom de chemin, message) d'un autre dossier"
env_ensure
setup_standard_upstream s01

F='::rh/'
say "filtre : $F"
C="$WORK/clone"
run git clone -q "$(view_url s01 "$F")" "$C"
must "le clone de la vue réussit" 0 "$RC"

must "fichiers extraits : uniquement sous rh/" \
  ".permissions grille-salaires.md politique-rh.md private/notes.md" \
  "$(git -C "$C" ls-tree -r --name-only HEAD | sed 's|^rh/||' | tr '\n' ' ' | sed 's/ $//')"

must "chemins de tous les objets atteignables (rev-list --all --objects) hors de rh/" 0 \
  "$(git -C "$C" rev-list --all --objects | awk 'NF>1 {print $2}' | grep -vc '^rh\(/\|$\)')"

must "noms présents dans tous les arbres stockés localement" \
  ".permissions grille-salaires.md notes.md politique-rh.md private rh" \
  "$(all_tree_paths "$C" | tr '\n' ' ' | sed 's/ $//')"

must "contenu des fichiers cachés présent dans un objet local (marqueurs racine, .org, skill, dev)" "" \
  "$(list_markers "$C" 'MARQUEUR-(RACINE|ORG|SKILL-V[12]|DEV-V[12])')"

must "messages des commits qui ne touchent que des chemins cachés" "" \
  "$(all_messages "$C" | grep -E '^(init:|skill:|dev:)' | tr '\n' ';')"

must "références annoncées par le serveur" "HEAD refs/heads/main" \
  "$(git ls-remote "$(view_url s01 "$F")" | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//')"

say "téléchargé : $(obj_count "$C") objets, $(pack_bytes "$C") octets de pack ($(git -C "$C" rev-list --count HEAD) commits)"
finish
