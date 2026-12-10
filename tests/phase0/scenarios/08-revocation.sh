#!/usr/bin/env bash
# Revocation: removing access (filter change) after a grant.
. "$(dirname "$0")/../lib/common.sh"
scenario 08 "MUST HOLD + OBS" "After revocation, a fresh clone contains nothing from rh/; record what an existing clone experiences"
env_ensure
setup_standard_upstream s08

reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
G="$(det_commit "$SEED_DIR" "grant: rh/ for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s08.git" main
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
C="$WORK/carole"
run git clone -q "$(view_url s08 "$F1")" "$C"; must "clone with access to rh/" 0 "$RC"
head_g="$(git -C "$C" rev-parse HEAD)"; pre_g="$(git -C "$C" rev-parse HEAD~1)"

# After grant: a visible commit (company-brain), then revocation.
write "$SEED_DIR/company-brain/SKILL.md" "Skill v3 MARQUEUR-SKILL-V3"
det_commit "$SEED_DIR" "skill: v3" "Etienne Durand" >/dev/null
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write'
det_commit "$SEED_DIR" "revocation: carole removed from rh/" "Etienne Durand" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s08.git" main

# birth_commit(carole, rh/) = none -> rh/ disappears from the filter.
F2='::company-brain/'
say "filter before: $F1"
say "filter after : $F2"

run git clone -q "$(view_url s08 "$F2")" "$WORK/fresh"; must "fresh clone after revocation" 0 "$RC"
must "fresh clone: zero rh/ paths in objects" "0" \
  "$(git -C "$WORK/fresh" rev-list --all --objects | awk 'NF>1{print $2}' | grep -c '^rh')"
must "fresh clone: zero rh/ content in objects" "" \
  "$(list_markers "$WORK/fresh" 'MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS)')"

# Existing clone: same local repo, new filter.
git -C "$C" remote set-url origin "$(view_url s08 "$F2")"
b0="$(pack_bytes "$C")"; o0="$(obj_count "$C")"
run git -C "$C" fetch origin
obs "git fetch on existing clone" "forced update" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "forced update" || echo "normal advance")"
say "evidence: $(grep1 'forced update|->')"
say "downloaded by this fetch: $(( $(obj_count "$C") - o0 )) objects, $(( $(pack_bytes "$C") - b0 )) bytes"
obs "objects received by this fetch" "4" "$(( $(obj_count "$C") - o0 ))"
run git -C "$C" pull --ff-only origin main
obs "git pull --ff-only on existing clone" "rejected (diverged history)" \
  "$([ "$RC" = 0 ] && echo "fast-forward" || echo "rejected (diverged history)")"
obs "history prior to grant preserved (merge-base = commit preceding G)" "preserved" \
  "$([ "$(git -C "$C" merge-base "$head_g" origin/main)" = "$pre_g" ] && echo preserved || echo "rewritten")"
obs "rh/ content still present in existing clone before local cleanup" "present" \
  "$([ -n "$(list_markers "$C" 'MARQUEUR-SECRET-GRILLE-V2')" ] && echo present || echo absent)"
git -C "$C" reset -q --hard origin/main
git -C "$C" reflog expire --expire=now --all
git -C "$C" gc -q --prune=now
obs "after reset --hard + reflog expire + gc --prune=now" "absent" \
  "$([ -n "$(list_markers "$C" 'MARQUEUR-SECRET-GRILLE-V2')" ] && echo present || echo absent)"
finish
