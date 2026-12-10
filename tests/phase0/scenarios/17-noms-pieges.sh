#!/usr/bin/env bash
# Trap filenames pushed from a view: file named after a hidden directory, case variant,
# symlink, submodule.
. "$(dirname "$0")/../lib/common.sh"
scenario 17 "MUST HOLD + OBS" "FLAW: a file named after a dir excluded by :exclude[::x/] overwrites it upstream (not with :exclude[::x]); case, symlink, submodule"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)

F=':exclude[::rh/direction/]'
prepare() { # prepare <name>: reference upstream + rh/direction/plan.md, clone of view in $WORK/<name>
  setup_standard_upstream "$1"
  reset_tick 9
  write "$SEED_DIR/rh/direction/plan.md" "Leadership plan MARQUEUR-DIRECTION"
  det_commit "$SEED_DIR" "direction: plan" "Diane Roux" >/dev/null
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
  git clone -q "$(view_url "$1" "$F")" "$WORK/$1"
}
rh_tree() { up_git git "$1" ls-tree -r main rh | awk '{print $1" "$4}' | tr '\n' ' ' | sed 's/ $//'; }
say "view: $F (rh/ visible, rh/direction/ hidden)"

# --- (a) File named rh/direction.
prepare s17a; C="$WORK/s17a"
write "$C/rh/direction" "Hostile file MARQUEUR-PIRATE"
reset_tick 100; client_commit "$C" "mallory: file rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
say "evidence: code $RC, $(grep1 'JOSH_PUSH')"
obs "(a) FLAW: hidden upstream dir rh/direction/ is replaced by pushed file" \
  "overwritten: rh/direction is a file, rh/direction/plan.md deleted" \
  "$(t="$(up_git git s17a cat-file -t main:rh/direction 2>&1)"; p="$(up_git git s17a cat-file -e main:rh/direction/plan.md 2>/dev/null && echo present || echo deleted)";
     [ "$t" = blob ] && echo "overwritten: rh/direction is a file, rh/direction/plan.md $p" || echo "intact: rh/direction is a $t, plan.md $p")"
say "upstream rh/ tree after push: $(rh_tree s17a)"

# --- (a') Same exclusion WITHOUT trailing slash: :exclude[::rh/direction]
prepare s17f; C="$WORK/s17f"
FN=':exclude[::rh/direction]'
git -C "$C" remote set-url origin "$(view_url s17f "$FN")"
must "(a') without trailing slash: same view (same HEAD)" "$(git -C "$C" rev-parse HEAD)" \
  "$(git ls-remote "$(view_url s17f "$FN")" refs/heads/main | cut -f1)"
write "$C/rh/direction" "Hostile file MARQUEUR-PIRATE"
reset_tick 100; client_commit "$C" "mallory: file rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(a') without trailing slash: hidden upstream dir rh/direction/ is intact" "Leadership plan MARQUEUR-DIRECTION" \
  "$(up_git git s17f show main:rh/direction/plan.md 2>&1)"
obs "(a') without trailing slash: josh response" "code 0, REWRITE, no upstream commit" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s17f log -1 --format=%s main)" = "direction: plan" ] && echo ', no upstream commit')"

# --- (a'') Inverse variant: directory pushed with the name of a hidden file.
setup_standard_upstream s17b
FB='::rh/:exclude[::rh/grille-salaires.md]'
git clone -q "$(view_url s17b "$FB")" "$WORK/s17b"
write "$WORK/s17b/rh/grille-salaires.md/x.md" "hostile dir"
reset_tick 100; client_commit "$WORK/s17b" "mallory: dir named after hidden file" "Mallory" >/dev/null
run git -C "$WORK/s17b" push origin HEAD:main
must "(a'') dir rh/grille-salaires.md/ pushed from $FB: hidden file intact" "Salary scale v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s17b show main:rh/grille-salaires.md 2>&1)"
obs "(a'') josh response" "code 0, no upstream commit" \
  "code $RC$([ "$(up_git git s17b rev-parse main)" = "$C8" ] && echo ', no upstream commit')"

# --- (b) Same name, different case.
prepare s17c; C="$WORK/s17c"
write "$C/rh/Direction/x.md" "Different case"
reset_tick 100; client_commit "$C" "mallory: rh/Direction/x.md" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(b) different case: hidden content rh/direction/plan.md is intact" "Leadership plan MARQUEUR-DIRECTION" \
  "$(up_git git s17c show main:rh/direction/plan.md 2>&1)"
obs "(b) different case: where rh/Direction/x.md lands upstream" \
  "separate directory rh/Direction/ alongside rh/direction/" \
  "$(up_git git s17c ls-tree --name-only main rh/ | grep -qx 'rh/Direction' && echo "separate directory rh/Direction/ alongside rh/direction/" || echo "elsewhere: $(rh_tree s17c)")"

# --- (c) Symlink pointing to a hidden path.
prepare s17d; C="$WORK/s17d"
ln -s direction/plan.md "$C/rh/lien-plan"
ln -s ../rh/direction "$C/dev/lien-dossier"
reset_tick 100; client_commit "$C" "mallory: symlinks to rh/direction" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
obs "(c) symlinks to a hidden path" \
  "forwarded as-is (mode 120000, target = link text)" \
  "$([ "$(up_git git s17d ls-tree main rh/lien-plan | awk '{print $1}')" = 120000 ] && [ "$(up_git git s17d show main:rh/lien-plan)" = direction/plan.md ] &&
     [ "$(up_git git s17d show main:dev/lien-dossier)" = ../rh/direction ] && echo "forwarded as-is (mode 120000, target = link text)" || echo "other (code $RC)")"
git -C "$C" pull -q --ff-only origin main
must "(c) symlink does not expose hidden content inside view" "" \
  "$(cat "$C/rh/lien-plan" 2>/dev/null; list_markers "$C" 'MARQUEUR-DIRECTION')"
must "(c) hidden content intact upstream" "Leadership plan MARQUEUR-DIRECTION" "$(up_git git s17d show main:rh/direction/plan.md 2>&1)"

# --- (d) Submodule: .gitmodules + commit entry (gitlink).
prepare s17e; C="$WORK/s17e"
printf '[submodule "rh/direction"]\n\tpath = rh/direction\n\turl = http://upstream/git/s17e.git\n[submodule "dev/sm"]\n\tpath = dev/sm\n\turl = http://upstream/git/s17e.git\n' >"$C/.gitmodules"
git -C "$C" add .gitmodules
git -C "$C" update-index --add --cacheinfo "160000,$C4,rh/direction"
git -C "$C" update-index --add --cacheinfo "160000,$C4,dev/sm"
reset_tick 100; client_commit "$C" "mallory: submodules" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(d) submodule at hidden path: rh/direction/plan.md intact" "Leadership plan MARQUEUR-DIRECTION" \
  "$(up_git git s17e show main:rh/direction/plan.md 2>&1)"
obs "(d) submodules: what lands upstream" \
  "push accepted, .gitmodules forwarded, submodule entries silently ignored" \
  "$(g="$(up_git git s17e ls-tree -r main | awk '$1=="160000"' | wc -l | tr -d ' ')"
     m="$(up_git git s17e cat-file -e main:.gitmodules 2>/dev/null && echo forwarded || echo absent)"
     echo "push $([ "$RC" = 0 ] && echo accepted || echo denied), .gitmodules $m, $([ "$g" = 0 ] && echo "submodule entries silently ignored" || echo "$g submodule entry(ies) forwarded")")"
finish
