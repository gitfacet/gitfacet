#!/usr/bin/env bash
# Two users, two views of the same repository, each composed of multiple paths.
. "$(dirname "$0")/../lib/common.sh"
scenario 02 "MUST HOLD" "Two composite views (multiple paths, subpath exclusion) show their exact paths"
env_ensure
setup_standard_upstream s02

# Claire (non-director HR): company-brain/ and rh/, excluding salary scale and rh/private/.
FC=':[::company-brain/,::rh/]:exclude[::rh/grille-salaires.md,::rh/private/]'
# Bob (dev): root .permissions, company-brain/, and dev/.
FB=':[::.permissions,::company-brain/,::dev/]'
say "Claire filter: $FC"
say "Bob filter   : $FB"

run git clone -q "$(view_url s02 "$FC")" "$WORK/claire"; must "clone Claire" 0 "$RC"
run git clone -q "$(view_url s02 "$FB")" "$WORK/bob";    must "clone Bob" 0 "$RC"

must "Claire files" "company-brain/SKILL.md rh/.permissions rh/politique-rh.md" \
  "$(git -C "$WORK/claire" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"
must "Bob files" ".permissions company-brain/SKILL.md dev/choix-tech.md" \
  "$(git -C "$WORK/bob" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"

must "Claire objects: hidden content (salary scale, private notes, dev, root)" "" \
  "$(list_markers "$WORK/claire" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|DEV-V[12]|RACINE|ORG)')"
must "Claire objects: hidden names" "" \
  "$(all_tree_paths "$WORK/claire" | grep -E '^(grille-salaires.md|private|notes.md|dev|choix-tech.md|.org)$' | tr '\n' ' ')"
must "Bob objects: hidden content (rh, .org)" "" \
  "$(list_markers "$WORK/bob" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS|ORG)')"
must "Bob objects: hidden names" "" \
  "$(all_tree_paths "$WORK/bob" | grep -E '^(rh|grille-salaires.md|private|politique-rh.md|.org|admins.yaml)$' | tr '\n' ' ')"

up_blob="$(up_git git s02 rev-parse main:company-brain/SKILL.md)"
must "same file (blob) ID everywhere: upstream = Claire = Bob" "$up_blob $up_blob" \
  "$(git -C "$WORK/claire" rev-parse HEAD:company-brain/SKILL.md) $(git -C "$WORK/bob" rev-parse HEAD:company-brain/SKILL.md)"

say "commits: Claire $(git -C "$WORK/claire" rev-list --count HEAD), Bob $(git -C "$WORK/bob" rev-list --count HEAD), upstream 8"
finish
