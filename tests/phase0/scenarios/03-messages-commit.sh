#!/usr/bin/env bash
# Leakage through commit messages.
. "$(dirname "$0")/../lib/common.sh"
scenario 03 "MUST HOLD + OBS" "A 100% hidden commit does not appear; does a mixed commit expose its message?"
env_ensure
setup_standard_upstream s03

F=':[::company-brain/,::dev/]'
say "filter: $F (C4 touches only rh/, C6 touches dev/ and rh/)"
run git clone -q "$(view_url s03 "$F")" "$WORK/c"; must "clone" 0 "$RC"

must "messages of commits touching only hidden paths (C1, C3, C4, C7), across all objects" "" \
  "$(all_content "$WORK/c" | LC_ALL=C grep -aoE 'MSG-CACHE-[A-Z-]+|init: root|rh: HR policy' | sort -u | tr '\n' ' ')"

obs "commit list in view" \
  "skill: company brain v2|mixed: ADR and salary scale MSG-MIXTE|dev: tech choices v1|skill: company brain v1" \
  "$(git -C "$WORK/c" log --format=%s | tr '\n' '|' | sed 's/|$//')"

obs "mixed commit C6: original message, author, and date visible in view" \
  "mixed: ADR and salary scale MSG-MIXTE / Carole Petit / 2026-01-01T00:06:00+00:00" \
  "$(git -C "$WORK/c" log --grep=MSG-MIXTE --format='%s / %an / %aI' | head -1 | sed 's/Z$/+00:00/')"

obs "mixed commit C6: only the visible part of the change appears" "dev/choix-tech.md" \
  "$(git -C "$WORK/c" show --name-only --format= "$(git -C "$WORK/c" log --grep=MSG-MIXTE --format=%H)" | tr '\n' ' ' | sed 's/ $//')"
finish
