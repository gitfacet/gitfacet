#!/usr/bin/env bash
# Deux personnes, deux vues du même dépôt, chacune composée de plusieurs chemins.
. "$(dirname "$0")/../lib/common.sh"
scenario 02 "DOIT TENIR" "Deux vues composées (plusieurs chemins, exclusion d'un sous-chemin) montrent exactement leurs chemins"
env_ensure
setup_standard_upstream s02

# Claire (RH non directrice) : company-brain/ et rh/, sauf la grille et rh/private/.
FC=':[::company-brain/,::rh/]:exclude[::rh/grille-salaires.md,::rh/private/]'
# Bob (dev) : le fichier racine .permissions, company-brain/ et dev/.
FB=':[::.permissions,::company-brain/,::dev/]'
say "filtre Claire : $FC"
say "filtre Bob    : $FB"

run git clone -q "$(view_url s02 "$FC")" "$WORK/claire"; must "clone Claire" 0 "$RC"
run git clone -q "$(view_url s02 "$FB")" "$WORK/bob";    must "clone Bob" 0 "$RC"

must "fichiers de Claire" "company-brain/SKILL.md rh/.permissions rh/politique-rh.md" \
  "$(git -C "$WORK/claire" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"
must "fichiers de Bob" ".permissions company-brain/SKILL.md dev/choix-tech.md" \
  "$(git -C "$WORK/bob" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"

must "objets de Claire : contenu caché (grille, notes privées, dev, racine)" "" \
  "$(list_markers "$WORK/claire" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|DEV-V[12]|RACINE|ORG)')"
must "objets de Claire : noms cachés" "" \
  "$(all_tree_paths "$WORK/claire" | grep -E '^(grille-salaires.md|private|notes.md|dev|choix-tech.md|.org)$' | tr '\n' ' ')"
must "objets de Bob : contenu caché (rh, .org)" "" \
  "$(list_markers "$WORK/bob" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS|ORG)')"
must "objets de Bob : noms cachés" "" \
  "$(all_tree_paths "$WORK/bob" | grep -E '^(rh|grille-salaires.md|private|politique-rh.md|.org|admins.yaml)$' | tr '\n' ' ')"

up_blob="$(up_git git s02 rev-parse main:company-brain/SKILL.md)"
must "même identifiant de fichier (blob) partout : amont = Claire = Bob" "$up_blob $up_blob" \
  "$(git -C "$WORK/claire" rev-parse HEAD:company-brain/SKILL.md) $(git -C "$WORK/bob" rev-parse HEAD:company-brain/SKILL.md)"

say "commits : Claire $(git -C "$WORK/claire" rev-list --count HEAD), Bob $(git -C "$WORK/bob" rev-list --count HEAD), amont 8"
finish
