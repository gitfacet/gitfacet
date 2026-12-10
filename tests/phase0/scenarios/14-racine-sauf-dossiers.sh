#!/usr/bin/env bash
# Readable root except certain subdirectories: "everything" minus folders, without enumerating.
. "$(dirname "$0")/../lib/common.sh"
scenario 14 "MUST HOLD + OBS" "'Everything except rh/direction/' is :exclude[::rh/direction/]: new directories appear without changing the filter"
env_ensure
setup_standard_upstream s14

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
FULL_C8=".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md"

# A restricted directory rh/direction/, created by a commit touching only it.
reset_tick 9
write "$SEED_DIR/rh/direction/plan.md" "Leadership plan v1 MARQUEUR-DIRECTION-V1"
det_commit "$SEED_DIR" "direction: plan v1 MSG-DIRECTION-V1" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14.git" main

# Chosen construct: standalone top-level exclusion (no include).
F=':exclude[::rh/direction/]'
V="$(view_url s14 "$F")"
say "filter: $F"
run git clone -q "$V" "$WORK/a"; must "clone view" 0 "$RC"
must "view files: everything except rh/direction/" "$FULL_C8" "$(files "$WORK/a")"
must "zero content or message from rh/direction/ in objects" "" \
  "$(list_markers "$WORK/a" 'MARQUEUR-DIRECTION-V[0-9]|MSG-DIRECTION-V[0-9]')"
must "zero path names from rh/direction/ in trees" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(direction|plan.md)$' | tr '\n' ' ')"
must "commit touching only rh/direction/ disappears from view" "8" "$(git -C "$WORK/a" rev-list --count HEAD)"

# New top-level directory (marketing/) and new file in the excluded directory.
reset_tick 12
write "$SEED_DIR/marketing/plan-com.md" "Comms plan MARQUEUR-MARKETING"
write "$SEED_DIR/rh/direction/budget.md" "Budget MARQUEUR-DIRECTION-V2"
det_commit "$SEED_DIR" "marketing and leadership budget MSG-DIRECTION-V2" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14.git" main
head_a="$(git -C "$WORK/a" rev-parse HEAD)"
run git -C "$WORK/a" pull -q --ff-only origin main
must "clone fast-forwards, filter unchanged" "0 $head_a" "$RC $(git -C "$WORK/a" rev-parse HEAD~1)"
must "new marketing/ directory appears without changing filter" "Comms plan MARQUEUR-MARKETING" \
  "$(git -C "$WORK/a" show HEAD:marketing/plan-com.md 2>&1)"
must "file added later under rh/direction/ does not appear (content, name)" " " \
  "$(list_markers "$WORK/a" 'MARQUEUR-DIRECTION-V[0-9]') $(all_tree_paths "$WORK/a" | grep -E '^(direction|budget.md|plan.md)$' | tr '\n' ' ')"
obs "message of a mixed commit (marketing/ + rh/direction/): visible, as in scenario 03" \
  "visible: MSG-DIRECTION-V2" \
  "$(n=$(list_markers "$WORK/a" 'MSG-DIRECTION-V2'); [ -n "$n" ] && echo "visible: ${n% }" || echo "hidden")"

# Push a file at root and a file in dev/.
before="$(up_git git s14 rev-parse main)"
write "$WORK/a/LISEZMOI.md" "Readme pushed by Bob"
write "$WORK/a/dev/choix-tech.md" "ADR v3 pushed by Bob"
reset_tick 100
local_head="$(client_commit "$WORK/a" "bob: readme and ADR v3" "Bob Leroy")"
run git -C "$WORK/a" push origin HEAD:main
must "push accepted" 0 "$RC"
must "upstream advances by one commit on top of previous HEAD" "$before" "$(up_git git s14 rev-parse main~1)"
must "modified files upstream" "LISEZMOI.md dev/choix-tech.md" \
  "$(up_git git s14 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "pushed contents present upstream" "Readme pushed by Bob|ADR v3 pushed by Bob" \
  "$(up_git git s14 show main:LISEZMOI.md)|$(up_git git s14 show main:dev/choix-tech.md)"
must "rh/direction/ intact upstream" "$(up_git git s14 rev-parse "$before:rh/direction")" "$(up_git git s14 rev-parse main:rh/direction)"
git -C "$WORK/a" fetch -q origin
must "remote ref = local commit after push (no rewrite)" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# Equivalent spellings, and one that does not work.
probe() { local d="$WORK/p"; rm -rf "$d"; run git clone -q "$(view_url s14 "$1")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD)" = "$(git -C "$WORK/a" rev-parse origin/main)" ] && echo "same view" || echo "different (code $RC)"; }
obs "spellings :/:exclude[...] and :nop:exclude[...]" "same view / same view" \
  "$(probe ':/:exclude[::rh/direction/]') / $(probe ':nop:exclude[::rh/direction/]')"

# --- Combined with time cutoff: rh/direction/ excluded before G, visible after.
setup_standard_upstream s14b
reset_tick 9
write "$SEED_DIR/rh/direction/plan.md" "Leadership plan v1 MARQUEUR-DIRECTION-V1"
det_commit "$SEED_DIR" "direction: plan v1 MSG-DIRECTION-V1" "Diane Roux" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14b.git" main
git clone -q "$(view_url s14b "$F")" "$WORK/old"                 # clone before opening
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 12
write "$SEED_DIR/rh/direction/plan.md" "Leadership plan v2 MARQUEUR-DIRECTION-V2"
write "$SEED_DIR/rh/direction/.permissions" $'version: 2\ngrants:\n  "bob": write'
G="$(det_commit "$SEED_DIR" "grant: rh/direction/ for bob" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s14b.git" main
# "All" period = nop (identity filter); :/ and [:/] yield the same view.
FT=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:nop)]"
say "G = $G"
say "filter with cutoff: $FT"
run git clone -q "$(view_url s14b "$FT")" "$WORK/new"; must "clone after opening" 0 "$RC"
must "rh/direction/ visible as of G" "Leadership plan v2 MARQUEUR-DIRECTION-V2" "$(git -C "$WORK/new" show HEAD:rh/direction/plan.md 2>&1)"
must "content and message of rh/direction/ prior to G absent" "" \
  "$(list_markers "$WORK/new" 'MARQUEUR-DIRECTION-V1|MSG-DIRECTION-V1')"
git -C "$WORK/old" remote set-url origin "$(view_url s14b "$FT")"
run git -C "$WORK/old" pull -q --ff-only origin main
must "existing clone fast-forwards, history intact" "0 $old_head" "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
must "existing clone and fresh clone have the same HEAD" "$(git -C "$WORK/new" rev-parse HEAD)" "$(git -C "$WORK/old" rev-parse HEAD)"
write "$WORK/old/rh/direction/plan.md" "Leadership plan v3 written by Bob"
write "$WORK/old/racine.md" "Root written by Bob"
reset_tick 100
local_head="$(client_commit "$WORK/old" "bob: plan v3 and root" "Bob Leroy")"
run git -C "$WORK/old" push origin HEAD:main
must "push through time-cut view: accepted" 0 "$RC"
must "upstream advances by one commit on top of G" "$G" "$(up_git git s14b rev-parse main~1)"
must "modified files upstream" "racine.md rh/direction/plan.md" \
  "$(up_git git s14b diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
git -C "$WORK/old" fetch -q origin
must "remote ref = local commit after push" "$local_head" "$(git -C "$WORK/old" rev-parse origin/main)"
probe_t() { local d="$WORK/pt"; rm -rf "$d"; run git clone -q "$(view_url s14b ":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:$1)]")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD)" = "$local_head" ] && echo "same view" || echo "different (code $RC)"; }
obs "'all' period spelled _:/ or _:[:/] instead of _:nop" "same view / same view" "$(probe_t '/') / $(probe_t '[:/]')"
finish
