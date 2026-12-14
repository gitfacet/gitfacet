#!/usr/bin/env bash
# Push round-trip: a commit made inside a view lands upstream at the right path.
. "$(dirname "$0")/../lib/common.sh"
scenario 04 "MUST HOLD + OBS" "A push from a view lands upstream at the right path, without touching anything else, with no divergence"
env_ensure
setup_standard_upstream s04

F=':[::company-brain/,::dev/]'
V="$(view_url s04 "$F")"
say "filter: $F"
C="$WORK/bob"
run git clone -q "$V" "$C"; must "clone" 0 "$RC"

write "$C/dev/nouveau.md" "New note by Bob"
write "$C/company-brain/SKILL.md" "Skill Company Brain v3 by Bob"
reset_tick 100
local_head="$(client_commit "$C" "bob: note and skill v3" "Bob Leroy")"
run git -C "$C" push origin HEAD:main
must "push is accepted" 0 "$RC"
say "$(grep1 'JOSH_PUSH')"

up_head="$(up_git git s04 rev-parse main)"
must "upstream advances by one commit on top of C8 (fast-forward)" "$C8" "$(up_git git s04 rev-parse main~1)"
must "modified files upstream" "company-brain/SKILL.md dev/nouveau.md" \
  "$(up_git git s04 diff --name-only "$C8" main | tr '\n' ' ' | sed 's/ $//')"
must "upstream rh/ tree unchanged" "$(up_git git s04 rev-parse "$C8:rh")" "$(up_git git s04 rev-parse main:rh)"
must "upstream .org/ tree and root .permissions unchanged" \
  "$(up_git git s04 rev-parse "$C8:.org") $(up_git git s04 rev-parse "$C8:.permissions")" \
  "$(up_git git s04 rev-parse main:.org) $(up_git git s04 rev-parse main:.permissions)"
must "client message, author, and date preserved upstream" \
  "bob: note and skill v3 / Bob Leroy / $(git -C "$C" log -1 --format=%aI | sed 's/Z$/+00:00/')" \
  "$(up_git git s04 log -1 --format='%s / %an / %aI' main | sed 's/Z$/+00:00/')"

git -C "$C" fetch -q origin
must "after push then fetch: remote ref = local commit (no rewrite)" "$local_head" \
  "$(git -C "$C" rev-parse origin/main)"
run git clone -q "$V" "$WORK/fresh"
must "fresh clone of view has the same commit ID" "$local_head" "$(git -C "$WORK/fresh" rev-parse HEAD)"

# Push while upstream advanced on a path invisible to Bob.
reset_tick 200
git -C "$SEED_DIR" pull -q --ff-only "$UPSTREAM/git/s04.git" main
write "$SEED_DIR/rh/politique-rh.md" "HR Policy v2 MARQUEUR-POLITIQUE-V2"
hidden_c="$(det_commit "$SEED_DIR" "rh: policy v2 (invisible to Bob)" "Carole Petit")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s04.git" main
git -C "$C" fetch -q origin
obs "upstream commit on a hidden path does not change Bob's view" "unchanged" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$local_head" ] && echo unchanged || echo changed)"
write "$C/dev/nouveau.md" "Second version"
reset_tick 300
local2="$(client_commit "$C" "bob: second push" "Bob Leroy")"
run git -C "$C" push origin HEAD:main
obs "Bob push on top of an invisible upstream commit" "accepted" "$([ "$RC" = 0 ] && echo accepted || echo "denied: $(grep1 'rejected|error')")"
must "invisible upstream commit is preserved (parent of Bob's commit)" "$hidden_c" "$(up_git git s04 rev-parse main~1)"
git -C "$C" fetch -q origin
obs "after this push: remote ref = local commit" "identical" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$local2" ] && echo identical || echo "different (REWRITE)")"
finish
