#!/usr/bin/env bash
# Fuite par les messages de commit.
. "$(dirname "$0")/../lib/common.sh"
scenario 03 "DOIT TENIR + OBS" "Un commit 100 % caché n'apparaît pas ; un commit mixte expose-t-il son message ?"
env_ensure
setup_standard_upstream s03

F=':[::company-brain/,::dev/]'
say "filtre : $F (C4 ne touche que rh/, C6 touche dev/ et rh/)"
run git clone -q "$(view_url s03 "$F")" "$WORK/c"; must "clone" 0 "$RC"

must "messages des commits qui ne touchent que des chemins cachés (C1, C3, C4, C7), dans tous les objets" "" \
  "$(all_content "$WORK/c" | LC_ALL=C grep -aoE 'MSG-CACHE-[A-Z-]+|init: racine|rh: politique' | sort -u | tr '\n' ' ')"

obs "liste des commits de la vue" \
  "skill: company brain v2|mixte: ADR et grille MSG-MIXTE|dev: choix tech v1|skill: company brain v1" \
  "$(git -C "$WORK/c" log --format=%s | tr '\n' '|' | sed 's/|$//')"

obs "commit mixte C6 : message, auteur et date d'origine visibles dans la vue" \
  "mixte: ADR et grille MSG-MIXTE / Carole Petit / 2026-01-01T00:06:00+00:00" \
  "$(git -C "$WORK/c" log --grep=MSG-MIXTE --format='%s / %an / %aI' | head -1 | sed 's/Z$/+00:00/')"

obs "commit mixte C6 : seule la partie visible du changement apparaît" "dev/choix-tech.md" \
  "$(git -C "$WORK/c" show --name-only --format= "$(git -C "$WORK/c" log --grep=MSG-MIXTE --format=%H)" | tr '\n' ' ' | sed 's/ $//')"
finish
