#!/usr/bin/env bash
# Grant then restriction via upstream commits: propagation latency, time cutoff
# (nothing prior to grant), and behavior of an existing clone.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 04 "MUST HOLD" "Grant then restriction: enforced on the very next request; nothing before grant; existing clone fast-forwards after grant"
env_ensure
reset_depot
U="$GATEWAY/private/depot.git/info/refs?service=git-upload-pack"

run git clone -q "$(gw_url claire)" "$WORK/old"; must "claire clones before grant" 0 "$RC"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
must "before grant: rh/direction/ absent" "" "$(list_markers "$WORK/old" 'MARQUEUR-SECRET-GRILLE')"

# --- Grant: claire added to rh/direction/.permissions (commit G).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n  "claire": read\n# MARQUEUR-DIRECTION-PERMS'
G="$(advance 20 "direction: read for claire" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/new"
must "claire clone immediately after grant (rules read at served commit): rh/direction/ visible" "Salary grid v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(cat "$WORK/new/rh/direction/grille.md" 2>&1)"
say "claire filter after grant: $(last_filter claire)"
v1="$(list_markers "$WORK/new" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-GRILLE-V2')"
must "nothing prior to grant (design.md §7): salary grid v1 and v2 commit message absent" "" "$v1"

run git -C "$WORK/old" fetch origin
must "existing clone: git fetch without forced update" "no" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo yes || echo no)"
run git -C "$WORK/old" merge --ff-only origin/main
must "existing clone after grant: fast-forward (git pull --ff-only)" 0 "$RC"
must "existing clone: old HEAD remains ancestor of new HEAD" "yes" \
  "$(git -C "$WORK/old" merge-base --is-ancestor "$old_head" origin/main && echo yes || echo no)"

# --- Restriction: claire removed (commit R).
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ninherit: false\ngrants:\n  "@rh-directors": admin\n# MARQUEUR-DIRECTION-PERMS'
R="$(advance 30 "direction: claire removed" "Carole Petit")"
run git clone -q "$(gw_url claire)" "$WORK/after"
must "immediately after restriction: fresh clone has no rh/direction/ (present or past)" "" \
  "$(list_markers "$WORK/after" 'MARQUEUR-SECRET-GRILLE|MSG-CACHE-GRILLE-V2|read for claire')"
run git -C "$WORK/new" fetch origin
must "clone created during grant: git fetch after restriction" "forced update" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "forced update" || echo "other ($RC)")"
must "that clone keeps revoked content on disk (no remote wipe)" "present" \
  "$(git -C "$WORK/new" cat-file -e "$(up_git rev-parse "$G:rh/direction/grille.md")" 2>/dev/null && echo present || echo absent)"
finish
