#!/usr/bin/env bash
# File moved from an open directory (dev/) to a closed directory (rh/direction/):
# for anyone who cannot read the destination, its prior versions must vanish from the old
# path. Mechanism verified: mask the old path only in commits prior to move C, using a
# time cutoff (:rev(<C:...)).
. "$(dirname "$0")/../lib/common.sh"
scenario 21 "MUST HOLD + OBS" "File moved to closed dir: :rev(<C:exclude[...,::old/path],_:...) erases prior versions, time-bounded; ordered bounds, file-by-file dir, agent view, move pushed through josh, internal hidden move has no effect"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)

# Move (exact rename) detection command from design.md, section 7.
DETECT=(log --first-parent --diff-filter=R --find-renames=100% --name-status --format='commit %H')
files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
subjects() { git -C "$1" log --format=%s "${2:-HEAD}" | tr '\n' '|' | sed 's/|$//'; }
leak() { local n; n="$(list_markers "$1" "$2")"; [ -n "$n" ] && echo "leak: ${n% }" || echo "no leak"; }
# Contents and messages that must never reach bob.
SECRETS='MARQUEUR-DEPLACE-V[0-9]|MSG-SECRET-SEUL|MSG-SECRET-V1|MSG-DEPLACEMENT|MSG-DIRECTION-V4'

# ============================ Dataset ============================
setup_standard_upstream s21
D="$SEED_DIR"; push21() { git -C "$D" push -q "$UPSTREAM/git/s21.git" main; }
reset_tick 9
write "$D/dev/secret.md" "Secret v1 MARQUEUR-DEPLACE-V1"
det_commit "$D" "dev: secret v1 MSG-SECRET-V1" "Bob Leroy" >/dev/null
write "$D/dev/secret.md" "Secret v2 MARQUEUR-DEPLACE-V2"
det_commit "$D" "dev: secret v2 MSG-SECRET-SEUL" "Bob Leroy" >/dev/null
# Grant of another directory (rh/private/) to bob BEFORE the move ("G before C" variant).
write "$D/rh/private/.permissions" "grant before MARQUEUR-OCTROI-AVANT"
GA="$(det_commit "$D" "grant: rh/private for bob (before)" "Etienne Durand")"
write "$D/dev/secret.md" "Secret v3 MARQUEUR-DEPLACE-V3"
write "$D/dev/autre.md" "Other v1 MARQUEUR-AUTRE-V1"
det_commit "$D" "mixed: secret v3 and other MSG-SECRET-MIXTE" "Bob Leroy" >/dev/null
push21
# bob (everything except rh/direction) clones BEFORE the move.
F0=':exclude[::rh/direction]'
git clone -q "$(view_url s21 "$F0")" "$WORK/old"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
# C: move alone, without edits (exact rename, identical blob).
mkdir -p "$D/rh/direction"; git -C "$D" mv dev/secret.md rh/direction/secret.md
C="$(det_commit "$D" "move: secret to direction MSG-DEPLACEMENT" "Diane Roux")"
write "$D/rh/direction/secret.md" "Secret v4 MARQUEUR-DEPLACE-V4"
det_commit "$D" "direction: secret v4 MSG-DIRECTION-V4" "Diane Roux" >/dev/null
# Grant of rh/private/ AFTER the move ("G after C" variant).
write "$D/rh/private/.permissions" "grant after MARQUEUR-OCTROI-APRES"
GP="$(det_commit "$D" "grant: rh/private for bob (after)" "Etienne Durand")"
write "$D/dev/autre.md" "Other v2 MARQUEUR-AUTRE-V2"
det_commit "$D" "dev: other v2" "Bob Leroy" >/dev/null
# A different file recreated later at the old path.
write "$D/dev/secret.md" "New public file MARQUEUR-NOUVEAU-SECRET"
R="$(det_commit "$D" "dev: new file with same name" "Bob Leroy")"
push21
say "C (move) = $C"

# ===================== Bob's view with time-bounded masking =====================
F=":~(history=\"no-splice\")[:rev(<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])]"
say "filter: $F"
B="$WORK/bob"
run git clone -q "$(view_url s21 "$F")" "$B"; must "fresh clone for bob" 0 "$RC"
must "zero versions v1, v2, v3 (or v4) of moved file in downloaded objects" "" \
  "$(list_markers "$B" 'MARQUEUR-DEPLACE-V[0-9]')"
must "zero messages from commits touching only that file (v1, v2), the move, or destination" "" \
  "$(list_markers "$B" "$SECRETS")"
must "only one blob carries the name dev/secret.md across all history: the recreated file" \
  "$(git -C "$B" rev-parse HEAD:dev/secret.md)" \
  "$(git -C "$B" rev-list --all --objects | awk '$2=="dev/secret.md"{print $1}' | sort -u | tr '\n' ' ' | sed 's/ $//')"
must "dev/secret.md absent from all trees prior to the recreated file" "" \
  "$(for h in $(git -C "$B" rev-list HEAD~1); do git -C "$B" ls-tree -r --name-only "$h" | grep -x dev/secret.md; done | sort -u)"
must "file recreated later at dev/secret.md is visible (time-bounded masking)" \
  "New public file MARQUEUR-NOUVEAU-SECRET" "$(git -C "$B" show HEAD:dev/secret.md 2>&1)"
must "view files" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/autre.md dev/choix-tech.md dev/secret.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/.permissions rh/private/notes.md" \
  "$(files "$B")"
must "rest of dev/ and its history are intact (log of dev/autre.md and dev/choix-tech.md)" \
  "dev: other v2|mixed: secret v3 and other MSG-SECRET-MIXTE / mixed: ADR and salary scale MSG-MIXTE|dev: tech choices v1" \
  "$(git -C "$B" log --format=%s -- dev/autre.md | tr '\n' '|' | sed 's/|$//') / $(git -C "$B" log --format=%s -- dev/choix-tech.md | tr '\n' '|' | sed 's/|$//')"
must "upstream repo unmodified by filtering (HEAD = R, file history intact)" \
  "$R 5" "$(up_git git s21 rev-parse main) $(up_git git s21 log --follow --format=%h main -- rh/direction/secret.md | wc -l | tr -d ' ')"

obs "commits in bob's view: move C and v1/v2 commits do not appear" \
  "dev: new file with same name|dev: other v2|grant: rh/private for bob (after)|mixed: secret v3 and other MSG-SECRET-MIXTE|grant: rh/private for bob (before)|skill: company brain v2|rh: private notes MSG-CACHE-PRIVE|mixed: ADR and salary scale MSG-MIXTE|dev: tech choices v1|rh: salary scale MSG-CACHE-RH-SEUL|rh: HR policy v1|skill: company brain v1|init: root and .org" \
  "$(subjects "$B")"
MIX="$(git -C "$B" log --format=%H --grep=MSG-SECRET-MIXTE)"
obs "mixed commit v3: original message visible, its diff shows only dev/autre.md" \
  "mixed: secret v3 and other MSG-SECRET-MIXTE / dev/autre.md" \
  "$(git -C "$B" log -1 --format=%s "$MIX") / $(git -C "$B" show --name-only --format= "$MIX" | tr '\n' ' ' | sed 's/ $//')"
FNS=":rev(<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])"
obs "same filter WITHOUT no-splice: same view (no-splice has no effect here, kept for consistency)" "same view" \
  "$([ "$(git ls-remote "$(view_url s21 "$FNS")" refs/heads/main | cut -f1)" = "$(git -C "$B" rev-parse HEAD)" ] && echo "same view" || echo "different")"

# --- Bob pushes through this view.
before="$(up_git git s21 rev-parse main)"; dir_before="$(up_git git s21 rev-parse main:rh/direction)"
write "$B/dev/autre.md" "Other v3 pushed by Bob"
reset_tick 100
local_head="$(client_commit "$B" "bob: other v3" "Bob Leroy")"
run git -C "$B" push origin HEAD:main
must "bob push accepted" 0 "$RC"
must "upstream advances by one commit on top of R, only dev/autre.md changed" "$before dev/autre.md" \
  "$(up_git git s21 rev-parse main~1) $(up_git git s21 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "rh/direction/ intact upstream, pushed content present" "$dir_before|Other v3 pushed by Bob" \
  "$(up_git git s21 rev-parse main:rh/direction)|$(up_git git s21 show main:dev/autre.md)"
git -C "$B" fetch -q origin
must "remote ref = local commit after push (no divergence)" "$local_head" "$(git -C "$B" rev-parse origin/main)"

# --- A user who also reads rh/direction sees the move normally.
run git clone -q "$(view_url s21 ':/')" "$WORK/diane"; must "clone full view" 0 "$RC"
must "reader of rh/direction: git log --follow shows full file history" \
  "direction: secret v4 MSG-DIRECTION-V4|move: secret to direction MSG-DEPLACEMENT|mixed: secret v3 and other MSG-SECRET-MIXTE|dev: secret v2 MSG-SECRET-SEUL|dev: secret v1 MSG-SECRET-V1" \
  "$(git -C "$WORK/diane" log --follow --format=%s -- rh/direction/secret.md | tr '\n' '|' | sed 's/|$//')"

# =============== Bob's clone made BEFORE the move (filter F0) ===============
O="$WORK/old"
git -C "$O" remote set-url origin "$(view_url s21 "$F")"
o0="$(obj_count "$O")"; b0="$(pack_bytes "$O")"
run git -C "$O" fetch origin
obs "clone predating move, git fetch of new view" "forced update" \
  "$(printf '%s' "$OUT" | grep -q 'forced update' && echo "forced update" || echo "fast-forward")"
say "downloaded by this fetch: $(( $(obj_count "$O") - o0 )) objects, $(( $(pack_bytes "$O") - b0 )) bytes"
obs "history rewritten starting at first commit touching the old path (last common commit)" \
  "skill: company brain v2" "$(git -C "$O" log -1 --format=%s "$(git -C "$O" merge-base "$old_head" origin/main)")"
say "commits disappearing from old clone: $(git -C "$O" rev-list --count "$old_head" --not origin/main); new IDs: $(git -C "$O" rev-list --count origin/main --not "$old_head")"
obs "old versions still on disk in old clone before cleanup" \
  "present: MARQUEUR-DEPLACE-V1 MARQUEUR-DEPLACE-V2 MARQUEUR-DEPLACE-V3" \
  "$(n=$(list_markers "$O" 'MARQUEUR-DEPLACE-V[0-9]'); [ -n "$n" ] && echo "present: ${n% }" || echo absent)"
git -C "$O" reset -q --hard origin/main
git -C "$O" reflog expire --expire=now --all
git -C "$O" gc -q --prune=now
obs "after reset --hard origin/main + reflog expire --expire=now --all + gc --prune=now" "absent" \
  "$([ -n "$(list_markers "$O" 'MARQUEUR-DEPLACE-V[0-9]')" ] && echo present || echo absent)"

# ===================== Combination with another grant G =====================
# bob cannot read rh/private/ before G. Each period carries the union of active
# restrictions; bounds are written oldest to newest (the first matching rule wins,
# and ancestors of the older bound are also ancestors of the newer one).
PRIV='MSG-CACHE-PRIVE|MARQUEUR-OCTROI-AVANT'
combo() { # combo <filter> <forbidden markers> -> "no leak" or "leak: ..."
  local d="$WORK/k"; rm -rf "$d"; run git clone -q "$(view_url s21 ":~(history=\"no-splice\")[$1]")" "$d"
  [ "$RC" = 0 ] || { echo "clone failed ($RC) $(grep1 "error|fatal|remote" | cut -c1-120)"; return; }
  echo "$(leak "$d" "$2"), HEAD: $(git -C "$d" show HEAD:dev/secret.md 2>&1 | sed 's/ MARQUEUR.*//') / $(git -C "$d" show HEAD:rh/private/.permissions 2>&1 | sed 's/ MARQUEUR.*//')"
}
XG=":rev(<$C:exclude[::rh/direction,::rh/private,::dev/secret.md],<$GP:exclude[::rh/direction,::rh/private],_:exclude[::rh/direction])"
say "G after C, chain: $XG"
must "G after C, bounds in history order (<C then <G): no leak" \
  "no leak, HEAD: New public file / grant after" "$(combo "$XG" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
obs "G after C, reversed bounds (<G then <C): masking of moved file no longer applies" \
  "leak: MARQUEUR-DEPLACE-V1 MARQUEUR-DEPLACE-V2 MARQUEUR-DEPLACE-V3, HEAD: New public file / grant after" \
  "$(combo ":rev(<$GP:exclude[::rh/direction,::rh/private],<$C:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|$PRIV")"
XA=":rev(<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],<$C:exclude[::rh/direction,::dev/secret.md],_:exclude[::rh/direction])"
say "G before C, chain: $XA"
must "G before C, bounds in history order (<G then <C): no leak" \
  "no leak, HEAD: New public file / grant after" "$(combo "$XA" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"
obs "G before C, reversed bounds (<C then <G): rh/private/ prior to G becomes visible again" \
  "leak: MSG-CACHE-PRIVE, HEAD: New public file / grant after" \
  "$(combo ":rev(<$C:exclude[::rh/direction,::dev/secret.md],<$GA:exclude[::rh/direction,::rh/private,::dev/secret.md],_:exclude[::rh/direction])" "MARQUEUR-DEPLACE-V[0-9]|MSG-CACHE-PRIVE")"

# ============ Move pushed through josh (git mv inside a filtered view) ============
# A user who reads source (dev/) and destination (rh/direction/), but not rh/private/,
# moves a file in their clone of the view and pushes through josh.
FC=':exclude[::rh/private]'
MV="$WORK/mv"
run git clone -q "$(view_url s21 "$FC")" "$MV"; must "clone of view without rh/private" 0 "$RC"
before="$(up_git git s21 rev-parse main)"; priv_before="$(up_git git s21 rev-parse main:rh/private)"
git -C "$MV" mv dev/autre.md rh/direction/autre.md
reset_tick 200
mv_local="$(client_commit "$MV" "move: other to direction" "Carole Petit")"
run git -C "$MV" push origin HEAD:main
must "push of plain git mv through josh accepted" 0 "$RC"
must "upstream advances by one commit on top of previous HEAD containing only an exact rename (R100)" \
  "$before|R100 dev/autre.md rh/direction/autre.md" \
  "$(up_git git s21 rev-parse main~1)|$(up_git git s21 diff --name-status --find-renames=100% main~1 main | tr '\t' ' ' | tr '\n' ';' | sed 's/;$//')"
say "upstream after this push: $(up_git git s21 diff --name-status --find-renames=100% main~1 main | tr '\t' ' ')"
must "detection command run on upstream finds this move" \
  "R100 dev/autre.md rh/direction/autre.md" \
  "$(up_git git s21 "${DETECT[@]}" -1 main | grep '^R' | tr '\t' ' ')"
must "rh/private/, hidden from this user, is intact upstream" "$priv_before" "$(up_git git s21 rev-parse main:rh/private)"
git -C "$MV" fetch -q origin
must "remote ref = local commit after push (no divergence)" "$mv_local" "$(git -C "$MV" rev-parse origin/main)"

# ============ Two files moved at two times, then an entire directory ============
setup_standard_upstream s21b
D="$SEED_DIR"
reset_tick 30
write "$D/dev/a.md" "A v1 MARQUEUR-A-V1"; write "$D/dev/b.md" "B v1 MARQUEUR-B-V1"
write "$D/dev/projet-x/x1.md" "X1 v1 MARQUEUR-X-V1"; write "$D/dev/projet-x/sous/x2.md" "X2 v1 MARQUEUR-X-V1B"
# ancien.md: inside the directory, but deleted before the directory move (never moved).
write "$D/dev/projet-x/ancien.md" "Old MARQUEUR-ANCIEN-V1"
det_commit "$D" "dev: a, b, projet-x v1" "Bob Leroy" >/dev/null
write "$D/dev/a.md" "A v2 MARQUEUR-A-V2"; write "$D/dev/b.md" "B v2 MARQUEUR-B-V2"
write "$D/dev/projet-x/x1.md" "X1 v2 MARQUEUR-X-V2"; git -C "$D" rm -q dev/projet-x/ancien.md
det_commit "$D" "dev: a, b, projet-x v2, old deleted" "Bob Leroy" >/dev/null
mkdir -p "$D/rh/direction"; git -C "$D" mv dev/a.md rh/direction/a.md
CA="$(det_commit "$D" "move: a" "Diane Roux")"
write "$D/dev/b.md" "B v3 MARQUEUR-B-V3"
det_commit "$D" "dev: b v3" "Bob Leroy" >/dev/null
git -C "$D" mv dev/b.md rh/direction/b.md
CB="$(det_commit "$D" "move: b" "Diane Roux")"
git -C "$D" mv dev/projet-x rh/direction/projet-x
CX="$(det_commit "$D" "move: dir projet-x" "Diane Roux")"
# Reorganization inside rh/direction/ (a dir bob cannot read): masks nothing.
git -C "$D" mv rh/direction/a.md rh/direction/archives-a.md
CI="$(det_commit "$D" "direction: internal reorg" "Diane Roux")"
write "$D/dev/public.md" "Public MARQUEUR-PUBLIC"
det_commit "$D" "dev: public" "Bob Leroy" >/dev/null
git -C "$D" push -q "$UPSTREAM/git/s21b.git" main
probe_b() { # probe_b <:rev filter> <forbidden markers> <expected markers>
  local d="$WORK/m"; rm -rf "$d"; run git clone -q "$(view_url s21b ":~(history=\"no-splice\")[$1]")" "$d"
  [ "$RC" = 0 ] || { echo "clone failed ($RC) $(grep1 "error|fatal|remote" | cut -c1-120)"; return; }
  echo "$(leak "$d" "$2"); expected: $(list_markers "$d" "$3" | sed 's/ $//')"
}
X2=":rev(<$CA:exclude[::rh/direction,::dev/a.md,::dev/b.md],<$CB:exclude[::rh/direction,::dev/b.md],_:exclude[::rh/direction])"
say "two files, chain: $X2"
must "two files moved in two commits (<Ca then <Cb, each period accumulates paths to mask)" \
  "no leak; expected: MARQUEUR-PUBLIC MARQUEUR-X-V1 MARQUEUR-X-V2" \
  "$(probe_b "$X2" 'MARQUEUR-[AB]-V[0-9]' 'MARQUEUR-(X-V[12]|PUBLIC)')"
XX=":rev(<$CX:exclude[::rh/direction,::dev/projet-x],_:exclude[::rh/direction])"
say "entire directory, chain: $XX"
obs "entire directory moved (git mv dev/projet-x rh/direction/projet-x): same mechanism with dir path" \
  "no leak; expected: MARQUEUR-A-V1 MARQUEUR-A-V2 MARQUEUR-B-V1 MARQUEUR-B-V2 MARQUEUR-B-V3 MARQUEUR-PUBLIC" \
  "$(probe_b "$XX" 'MARQUEUR-X-V[0-9B]+' 'MARQUEUR-([AB]-V[0-9]|PUBLIC)')"
X3=":rev(<$CA:exclude[::rh/direction,::dev/a.md,::dev/b.md,::dev/projet-x],<$CB:exclude[::rh/direction,::dev/b.md,::dev/projet-x],<$CX:exclude[::rh/direction,::dev/projet-x],_:exclude[::rh/direction])"
obs "all three moves in a single chain (<Ca, <Cb, <Cx)" "no leak; expected: MARQUEUR-PUBLIC" \
  "$(probe_b "$X3" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-PUBLIC')"

# ====== Filters built file by file from the detection command output ======
# Rule (design.md, section 7): a move P->Q at commit C is retained for an identity only
# if Q is not visible to them at C AND P is visible to them in a period prior to C.
# Here permissions do not change across this history: testing both paths suffices.
detect_moves() { # detect_moves <repo> -> "commit old new", oldest to newest
  git -C "$1" "${DETECT[@]}" main |
    awk '$1=="commit"{c=$2; next} $1~/^R100/{l[n++]=c" "$2" "$3} END{for(i=n-1;i>=0;i--) print l[i]}'
}
build_rev() { # build_rev <"commit old" file> <period fn> <final filter>
  local f="$1" per="$2" fin="$3" out="" j plist bornes
  bornes=( $(awk '!s[$1]++{print $1}' "$f") )
  for j in "${!bornes[@]}"; do
    # old paths of moves whose commit is bound j or a newer bound
    plist="$(awk -v b="$j" '$1!=p{n++; p=$1} n-1>=b{printf "%s::%s", (k++ ? "," : ""), $2}' "$f")"
    out="$out<${bornes[$j]}$("$per" "$plist"),"
  done
  echo ":rev(${out}_$fin)"
}
per_bob() { echo ":exclude[::rh/direction,$1]"; }
per_agent() { echo ":[::company-brain/,::dev/]:exclude[$1]"; }
bornes_of() { printf '%s' "$1" | grep -oE '<[0-9a-f]{40}' | tr -d '<' | tr '\n' ' ' | sed 's/ $//'; }
detect_moves "$D" >"$WORK/moves-all"
say "detected moves (commit old new):"; while read -r l; do say "  $l"; done <"$WORK/moves-all"
must "detection also sees the internal reorganization inside rh/direction/" \
  "$CI rh/direction/a.md rh/direction/archives-a.md" "$(grep "^$CI " "$WORK/moves-all")"

# --- bob: reads everything except rh/direction/.
awk '$3 ~ /^rh\/direction\// && $2 !~ /^rh\/direction\//{print $1, $2}' "$WORK/moves-all" >"$WORK/moves-bob"
FB="$(build_rev "$WORK/moves-bob" per_bob ':exclude[::rh/direction]')"
say "bob, file-by-file filter: $FB"
must "bob: bounds retained in history order, excluding internal reorg" \
  "$CA $CB $CX" "$(bornes_of "$FB")"
must "bob: zero versions of moved files (a, b, projet-x/x1, projet-x/sous/x2); ancien.md and public.md present" \
  "no leak; expected: MARQUEUR-ANCIEN-V1 MARQUEUR-PUBLIC" \
  "$(probe_b "$FB" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-(ANCIEN-V1|PUBLIC)')"
M="$WORK/m"
must "bob: dev/projet-x/x1.md and dev/projet-x/sous/x2.md absent from all trees" "0" \
  "$(git -C "$M" rev-list --all --objects | awk '$2=="dev/projet-x/x1.md" || $2=="dev/projet-x/sous/x2.md"' | wc -l | tr -d ' ')"
must "bob: dev/projet-x/ancien.md, deleted before move, remains visible with its history" \
  "dev: a, b, projet-x v2, old deleted|dev: a, b, projet-x v1 / Old MARQUEUR-ANCIEN-V1" \
  "$(git -C "$M" log --format=%s -- dev/projet-x/ancien.md | tr '\n' '|' | sed 's/|$//') / $(git -C "$M" show "$(git -C "$M" log --format=%H --diff-filter=A -- dev/projet-x/ancien.md)":dev/projet-x/ancien.md 2>&1)"

# --- Reorganization inside a hidden directory: extraneous bound and exclusion leave view unchanged.
cp "$WORK/moves-bob" "$WORK/moves-bob-old"; echo "$CI rh/direction/a.md" >>"$WORK/moves-bob-old"
FBX="$(build_rev "$WORK/moves-bob-old" per_bob ':exclude[::rh/direction]')"
say "bob, with internal reorg erroneously included: $FBX"
head_of() { git ls-remote "$(view_url s21b ":~(history=\"no-splice\")[$1]")" refs/heads/main | cut -f1; }
hb="$(head_of "$FB")"; hbx="$(head_of "$FBX")"
must "an extra bound and exclusion for an internal move inside rh/direction/ do not change view HEAD" \
  "identical (40 chars)" "$([ ${#hb} = 40 ] && [ "$hb" = "$hbx" ] && echo "identical (40 chars)" || echo "with: ${hbx:-none}; without: ${hb:-none}")"

# --- Composite agent view of multiple directories (company-brain/ and dev/), old paths masked.
awk '$3 !~ /^(company-brain|dev)\// && $2 ~ /^(company-brain|dev)\//{print $1, $2}' "$WORK/moves-all" >"$WORK/moves-agent"
FA="$(build_rev "$WORK/moves-agent" per_agent ':[::company-brain/,::dev/]')"
say "agent, filter: $FA"
FA_DEBUT=":rev(<$CA:[::company-brain/,::dev/]:exclude[::dev/a.md,"; FA_FIN=",_:[::company-brain/,::dev/])"
must "agent: shape :rev(<C:[::company-brain/,::dev/]:exclude[::dev/a.md,...],...,_:[::company-brain/,::dev/])" \
  "$CA $CB $CX|$FA_DEBUT|$FA_FIN" \
  "$(bornes_of "$FA")|${FA:0:${#FA_DEBUT}}|${FA:$((${#FA} - ${#FA_FIN}))}"
must "agent: zero versions of moved files; ancien.md, public.md, and skill present" \
  "no leak; expected: MARQUEUR-ANCIEN-V1 MARQUEUR-PUBLIC MARQUEUR-SKILL-V1 MARQUEUR-SKILL-V2" \
  "$(probe_b "$FA" 'MARQUEUR-([AB]-V[0-9]|X-V[0-9B]+)' 'MARQUEUR-(ANCIEN-V1|PUBLIC|SKILL-V[12])')"
must "agent: view files at HEAD" "company-brain/SKILL.md dev/choix-tech.md dev/public.md" "$(files "$M")"

# ====================== Deterministic move detection ======================
# The gateway is stateless: it rediscovers moves from the repository itself.
say "detection: git ${DETECT[*]} main"
T="$WORK/det"; git init -q "$T"; reset_tick 300
mkdir -p "$T/dev/projet-x/sous" "$T/rh/direction"
for f in seul renmod deladd copie branche; do write "$T/dev/$f.md" "content $f"; done
write "$T/dev/jumeau-1.md" "identical content"; write "$T/dev/jumeau-2.md" "identical content"
write "$T/dev/projet-x/x1.md" "x1"; write "$T/dev/projet-x/sous/x2.md" "x2"; write "$T/garde.md" "g"
det_commit "$T" "init" >/dev/null
git -C "$T" mv dev/seul.md rh/direction/seul.md;           det_commit "$T" "rename only" >/dev/null
git -C "$T" mv dev/renmod.md rh/direction/renmod.md
write "$T/rh/direction/renmod.md" "edited renmod content";  det_commit "$T" "rename + edit" >/dev/null
git -C "$T" rm -q dev/deladd.md;                            det_commit "$T" "delete" >/dev/null
write "$T/rh/direction/deladd.md" "content deladd";          det_commit "$T" "add same content" >/dev/null
cp "$T/dev/copie.md" "$T/rh/direction/copie.md";            det_commit "$T" "copy" >/dev/null
git -C "$T" rm -q dev/copie.md;                             det_commit "$T" "delete original" >/dev/null
git -C "$T" rm -q dev/jumeau-1.md dev/jumeau-2.md
write "$T/rh/direction/autre-nom.md" "identical content"; write "$T/rh/direction/jumeau-2.md" "identical content"
det_commit "$T" "twins" >/dev/null
git -C "$T" mv dev/projet-x rh/direction/projet-x;          det_commit "$T" "dir" >/dev/null
git -C "$T" checkout -q -b cote; git -C "$T" mv dev/branche.md rh/direction/branche.md
det_commit "$T" "rename on branch" >/dev/null
git -C "$T" checkout -q main; write "$T/garde.md" "g2"; det_commit "$T" "main advances" >/dev/null
git -C "$T" merge -q --no-ff -m "branch merge" cote
detect() { git -C "$1" "${DETECT[@]}" main | while read -r a b c; do
  case "$a" in commit) printf '[%s] ' "$(git -C "$1" log -1 --format=%s "$b")" ;; R100) printf '%s>%s ' "$b" "$c" ;; esac; done | sed 's/ $//'; }
obs "exact renames detected (first-parent commit, old>new)" \
  "[branch merge] dev/branche.md>rh/direction/branche.md [dir] dev/projet-x/sous/x2.md>rh/direction/projet-x/sous/x2.md dev/projet-x/x1.md>rh/direction/projet-x/x1.md [twins] dev/jumeau-1.md>rh/direction/autre-nom.md dev/jumeau-2.md>rh/direction/jumeau-2.md [rename only] dev/seul.md>rh/direction/seul.md" \
  "$(detect "$T")"
say "not detected: rename + edit in same commit, delete then add (2 commits), copy then delete (2 commits)"
say "identical-content twins: paired by identical basename first (jumeau-2>jumeau-2), rest in name order"
say "directory: one rename per file, directory itself does not appear"

# Timing on bulk repo (~47 MiB, 250 commits) + two renames at the end.
K="$WORK/bulk"; seed_bulk "$K"
git -C "$K" mv petit rh-direction-petit; det_commit "$K" "moved petit dir" >/dev/null
git -C "$K" mv gros/d2/f2.bin rh-direction-f2.bin; det_commit "$K" "moved file" >/dev/null
TIMEFORMAT='%R'
t_det="$( { time git -C "$K" "${DETECT[@]}" main >"$WORK/det.out"; } 2>&1 )"
say "bulk repo: $(git -C "$K" rev-list --count main) commits, $(( $(pack_bytes "$K") / 1048576 )) MiB; detection in ${t_det}s (order of magnitude, local machine), $(grep -c '^R100' "$WORK/det.out") renames found; $(git --version)"
obs "detection on bulk repo" "2 commits with renames, 6 renames" \
  "$(grep -c '^commit' "$WORK/det.out") commits with renames, $(grep -c '^R100' "$WORK/det.out") renames"
# Git's rename detection cap (diff.renameLimit) does not apply to exact renames:
# same output even at the lowest limit.
obs "detection insensitive to diff.renameLimit (value 1 vs default)" "same output" \
  "$([ "$(git -C "$K" -c diff.renameLimit=1 "${DETECT[@]}" main)" = "$(cat "$WORK/det.out")" ] && echo "same output" || echo "different output")"
finish
