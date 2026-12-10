#!/usr/bin/env bash
# Push through a time-cut view (:rev + no-splice).
. "$(dirname "$0")/../lib/common.sh"
scenario 07 "MUST HOLD" "A push through the :rev + no-splice view lands cleanly upstream with no divergence"
env_ensure
setup_standard_upstream s07

# Clone before grant, grant at commit G, then fast-forward (same as scenario 06).
F0='::company-brain/'
git clone -q "$(view_url s07 "$F0")" "$WORK/c"
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": write'
G="$(det_commit "$SEED_DIR" "grant: rh/ write for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s07.git" main
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
V="$(view_url s07 "$F1")"
say "filter: $F1"
git -C "$WORK/c" remote set-url origin "$V"
run git -C "$WORK/c" pull -q --ff-only origin main; must "fast-forward after grant" 0 "$RC"

# Carole edits a file that appeared at the grant and a file always visible.
write "$WORK/c/rh/politique-rh.md" "HR Policy v2 written by Carole"
write "$WORK/c/company-brain/SKILL.md" "Skill v3 written by Carole"
reset_tick 100
local_head="$(client_commit "$WORK/c" "carole: policy v2 and skill v3" "Carole Petit")"
run git -C "$WORK/c" push origin HEAD:main
must "push accepted" 0 "$RC"
say "$(grep1 'JOSH_PUSH|REWRITE|error')"
must "upstream advances by one commit on top of G" "$G" "$(up_git git s07 rev-parse main~1)"
must "modified files upstream" "company-brain/SKILL.md rh/politique-rh.md" \
  "$(up_git git s07 diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
must "pushed content present upstream" "HR Policy v2 written by Carole" "$(up_git git s07 show main:rh/politique-rh.md)"
must "dev/, .org/, rh/grille-salaires.md unchanged" \
  "$(up_git git s07 rev-parse "$G:dev" "$G:.org" "$G:rh/grille-salaires.md" | tr '\n' ' ')" \
  "$(up_git git s07 rev-parse main:dev main:.org main:rh/grille-salaires.md | tr '\n' ' ')"
git -C "$WORK/c" fetch -q origin
must "remote ref = local commit after push (no rewrite)" "$local_head" "$(git -C "$WORK/c" rev-parse origin/main)"
run git clone -q "$V" "$WORK/fresh"
must "fresh clone: same HEAD as local clone" "$local_head" "$(git -C "$WORK/fresh" rev-parse HEAD)"
must "fresh clone: still zero rh/ content prior to G" "" "$(list_markers "$WORK/fresh" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL')"
finish
