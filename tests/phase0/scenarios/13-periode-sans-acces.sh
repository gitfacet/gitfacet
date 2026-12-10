#!/usr/bin/env bash
# Zero-access period: first access granted at commit G, empty view before G.
. "$(dirname "$0")/../lib/common.sh"
scenario 13 "MUST HOLD + OBS" "First access granted at commit G: the 'nothing' period is :empty in :rev, nothing prior to G is visible"
env_ensure
setup_standard_upstream s13

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }

# An agent with no prior access receives its first grant (rh/ write) at commit G = C9.
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "agent": write'
G="$(det_commit "$SEED_DIR" "grant: rh/ for agent" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13.git" main

# Chosen construct: the "nothing" period is `empty` (no colon, like the other :rev periods),
# always top-level and under no-splice.
F=":~(history=\"no-splice\")[:rev(<$G:empty,_:[::rh/])]"
V="$(view_url s13 "$F")"
say "G = $G"
say "filter: $F"

run git clone -q "$V" "$WORK/a"; must "clone view" 0 "$RC"
must "view files: rh/ as of G" \
  "rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" "$(files "$WORK/a")"
must "history starts at commit G (single rootless commit)" "1 grant: rh/ for agent" \
  "$(git -C "$WORK/a" rev-list --count --all) $(git -C "$WORK/a" log --format=%s --max-parents=0 HEAD)"
must "zero content prior to G in objects (salary scale v1, old .permissions, dev, root, skill)" "" \
  "$(list_markers "$WORK/a" 'MARQUEUR-(SECRET-GRILLE-V1|RH-PERMS|DEV-V[12]|RACINE|ORG|SKILL-V[12])')"
must "zero messages prior to G in objects" "" \
  "$(all_content "$WORK/a" | LC_ALL=C grep -aoE 'MSG-[A-Z-]+|rh: HR policy v1|init: root' | sort -u | tr '\n' ' ')"
must "zero paths outside rh/ in trees" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(dev|company-brain|\.org|choix-tech.md|SKILL.md|admins.yaml)$' | tr '\n' ' ')"

# Push through the view.
write "$WORK/a/rh/politique-rh.md" "HR Policy v2 written by agent"
reset_tick 100
local_head="$(client_commit "$WORK/a" "agent: policy v2" "Agent Robot")"
run git -C "$WORK/a" push origin HEAD:main
must "push accepted" 0 "$RC"
must "upstream advances by one commit on top of G" "$G" "$(up_git git s13 rev-parse main~1)"
must "only rh/politique-rh.md changed upstream" "rh/politique-rh.md" \
  "$(up_git git s13 diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//')"
must "pushed content present upstream" "HR Policy v2 written by agent" "$(up_git git s13 show main:rh/politique-rh.md)"
git -C "$WORK/a" fetch -q origin
must "remote ref = local commit after push (no rewrite)" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# --- Alternate spellings of the "nothing" period: all equivalent except doubled "::".
probe_empty() { # probe_empty <spelling>: "valid view" or symptom
  local d="$WORK/p" f=":~(history=\"no-splice\")[:rev(<$G:$1,_:[::rh/])]"
  rm -rf "$d"; run git clone -q "$(view_url s13 "$f")" "$d"
  if [ "$RC" != 0 ]; then echo "rejected ($(grep1 'Invalid|error' | cut -c1-40))"
  elif [ "$(git -C "$d" rev-list --count --all)" = 2 ] && [ -z "$(list_markers "$d" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE')" ]; then echo "valid view"
  else echo "invalid view"; fi
}
obs "alternate spellings of 'nothing' period: [] / exclude[:/] / :empty" \
  "valid view / valid view / valid view" \
  "$(probe_empty '[]') / $(probe_empty 'exclude[:/]') / $(probe_empty ':empty')"
obs "spelling '::[]' (doubled colon before composition)" "rejected (remote: Invalid workspace:)" "$(probe_empty ':[]')"

F_SPLICE=":rev(<$G:empty,_:[::rh/])"
run git clone -q "$(view_url s13 "$F_SPLICE")" "$WORK/splice"
obs "same filter WITHOUT no-splice: prior rh/ history is spliced in" \
  "leak: MARQUEUR-SECRET-GRILLE-V1 MSG-CACHE-RH-SEUL" \
  "$(n=$(list_markers "$WORK/splice" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL'); [ -n "$n" ] && echo "leak: ${n% }" || echo "no leak")"

# --- Completely empty view (user with no access at all).
run git clone "$(view_url s13 ':empty')" "$WORK/empty"
obs "cloning an :empty view" "ok (code 0), empty repo with no commits, warning 'cloned an empty repository'" \
  "$([ "$RC" = 0 ] && echo "ok (code 0)" || echo "fail (code $RC)"), $(git -C "$WORK/empty" rev-parse -q --verify HEAD >/dev/null 2>&1 && echo "NON-empty repo" || echo "empty repo with no commits"), $(printf '%s' "$OUT" | grep -q 'cloned an empty repository' && echo "warning 'cloned an empty repository'" || echo "no warning")"
run git clone -q "$(view_url s13 '::nonexistent/')" "$WORK/empty2"
obs "cloning a view of a nonexistent directory (::nonexistent/)" "ok, empty repo" \
  "$([ "$RC" = 0 ] && echo "ok" || echo "fail"), $(git -C "$WORK/empty2" rev-parse -q --verify HEAD >/dev/null 2>&1 && echo "NON-empty repo" || echo "empty repo")"
git init -q "$WORK/e"; write "$WORK/e/x.md" "attempt"; client_commit "$WORK/e" "attempt" "Agent Robot" >/dev/null
before="$(up_git git s13 rev-parse main)"
run git -C "$WORK/e" push "$(view_url s13 ':empty')" HEAD:main
obs "push to an :empty view" "rejected (hook declined), upstream unchanged" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'hook declined' && echo "rejected (hook declined)" || echo "code $RC"), $([ "$(up_git git s13 rev-parse main)" = "$before" ] && echo "upstream unchanged" || echo "upstream MODIFIED")"

# --- Access revoked then re-granted: grant G1, revocation R, new grant G2 on rh/.
setup_standard_upstream s13b
reset_tick 9
write "$SEED_DIR/rh/.permissions" "grant 1 MARQUEUR-OCTROI-1"
G1="$(det_commit "$SEED_DIR" "grant 1" "Etienne Durand")"
write "$SEED_DIR/rh/periode1.md" "Period 1 work MARQUEUR-PERIODE-1"
det_commit "$SEED_DIR" "rh: period 1 work MSG-PERIODE-1" "Carole Petit" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13b.git" main
FP1=":~(history=\"no-splice\")[:rev(<$G1:empty,_:[::rh/])]"
git clone -q "$(view_url s13b "$FP1")" "$WORK/p1"            # clone during period 1
p1_head="$(git -C "$WORK/p1" rev-parse HEAD)"
write "$SEED_DIR/rh/.permissions" "revoked"
R="$(det_commit "$SEED_DIR" "revocation" "Etienne Durand")"
write "$SEED_DIR/rh/trou.md" "Written during revocation MARQUEUR-TROU"
det_commit "$SEED_DIR" "rh: during revocation MSG-TROU" "Carole Petit" >/dev/null
git -C "$SEED_DIR" rm -q rh/periode1.md
det_commit "$SEED_DIR" "rh: remove period 1 MSG-RETRAIT" "Carole Petit" >/dev/null
write "$SEED_DIR/rh/.permissions" "grant 2"
G2="$(det_commit "$SEED_DIR" "grant 2" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s13b.git" main
M='MARQUEUR-PERIODE-1|MSG-PERIODE-1|MSG-TROU|MSG-RETRAIT|MARQUEUR-OCTROI-1'

FALL=":~(history=\"no-splice\")[:rev(<$G1:empty,<$R:[::rh/],<$G2:empty,_:[::rh/])]"
say "all-periods filter: $FALL"
run git clone -q "$(view_url s13b "$FALL")" "$WORK/all"
obs "all periods listed in :rev: 1st period remains visible" \
  "commits: grant 1 / rh: period 1 work MSG-PERIODE-1 / revocation / grant 2; leak: MARQUEUR-OCTROI-1 MARQUEUR-PERIODE-1 MSG-PERIODE-1" \
  "commits: $(git -C "$WORK/all" log --reverse --format=%s | sed 's/$/ \//' | tr '\n' ' ' | sed 's/ \/ $//'); leak: $(list_markers "$WORK/all" "$M" | sed 's/ $//')"
obs "all periods: revocation commit has an empty tree in view" "empty tree" \
  "$([ -z "$(git -C "$WORK/all" ls-tree "$(git -C "$WORK/all" log --format=%H --grep='^revocation$' -1)")" ] && echo "empty tree" || echo "non-empty tree")"
git -C "$WORK/p1" remote set-url origin "$(view_url s13b "$FALL")"
run git -C "$WORK/p1" pull -q --ff-only origin main
obs "all periods: clone from period 1 fast-forwards" "fast-forward" \
  "$([ "$RC" = 0 ] && git -C "$WORK/p1" merge-base --is-ancestor "$p1_head" HEAD && echo "fast-forward" || echo "rejected (code $RC)")"

FLAST=":~(history=\"no-splice\")[:rev(<$G2:empty,_:[::rh/])]"
say "latest-period-only filter: $FLAST"
run git clone -q "$(view_url s13b "$FLAST")" "$WORK/last"
must "latest period only: clone succeeded" 0 "$RC"
must "latest period only: zero commits, content, or messages from earlier periods" \
  "1 grant 2; leak: " \
  "$(git -C "$WORK/last" rev-list --count --all) $(git -C "$WORK/last" log --format=%s -1); leak: $(list_markers "$WORK/last" "$M")"
obs "latest period: a file written during revocation and still present at G2 is visible (as of G2)" \
  "visible, message hidden" \
  "$(git -C "$WORK/last" cat-file -e HEAD:rh/trou.md 2>/dev/null && echo visible || echo invisible), $(list_markers "$WORK/last" 'MSG-TROU' | grep -q . && echo "message visible" || echo "message hidden")"
git -C "$WORK/p1" remote set-url origin "$(view_url s13b "$FLAST")"
run git -C "$WORK/p1" pull -q --ff-only origin main
obs "latest period: a clone made during period 1 cannot advance (unrelated histories)" \
  "rejected (Diverging branches)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Diverging branches' && echo "rejected (Diverging branches)" || echo "code $RC")"
finish
