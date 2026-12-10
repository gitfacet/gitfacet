#!/usr/bin/env bash
# (1) Forms from scenarios 14 and 15 with hidden paths written without a trailing slash:
#     same view, similarly named sibling, file pushed with the name of a hidden directory.
# (2) Pinned URL (...git@<upstream commit><filter>.git) combined with time cutoff.
. "$(dirname "$0")/../lib/common.sh"
scenario 20 "MUST HOLD + OBS" "Hidden path without trailing slash, visible path with: same views as 14 and 15, no hidden dir overwritable; pinned URL with :rev"
env_ensure
josh_restart_clean   # headroom below 32-packfile limit (see scenario 19)

# Live repack of josh's internal repo (command verified by scenario 19).
repack() { "${COMPOSE[@]}" exec -T -u git josh env GIT_ALTERNATE_OBJECT_DIRECTORIES=/data/git/mirror/objects \
  git -C /data/git/overlay repack -d -n -l --cruft --no-write-bitmap-index -q >/dev/null 2>&1; }
files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
# Reference upstream + scenario directories, including two similarly named siblings of rh/direction.
prepare() { # prepare <name>
  setup_standard_upstream "$1"
  reset_tick 9
  write "$SEED_DIR/rh/direction/plan.md" "Leadership plan MARQUEUR-DIRECTION"
  write "$SEED_DIR/rh/direction/notes-publiques/annonce.md" "Announcement MARQUEUR-NOTES-PUBLIQUES"
  write "$SEED_DIR/rh/direction-publique/info.md" "Sibling MARQUEUR-VOISIN"
  write "$SEED_DIR/rh/directionX.md" "Sibling file MARQUEUR-VOISIN-FICHIER"
  write "$SEED_DIR/rh/public/charte.md" "Charter MARQUEUR-RH-PUBLIC"
  det_commit "$SEED_DIR" "rh: direction, siblings, public MSG-DIRECTION" "Diane Roux" >/dev/null
  git -C "$SEED_DIR" push -q "$UPSTREAM/git/$1.git" main
}
head_of() { git ls-remote "$(view_url "$1" "$2")" refs/heads/main | cut -f1; }

# ======================= (1) Exclusions without trailing slash =======================
# Rule verified here: a HIDDEN path (direct argument to :exclude) is written without a
# trailing slash; a VISIBLE path (include, including re-inclusion inside an exclude) keeps
# its trailing slash.
prepare s20a
say "A = with trailing slash (scenarios 14 and 15), B = chosen form (hidden path without trailing slash)"
REST=".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md"
# forme <label> <A> <B> <expected files> <hidden markers>: B cloned, compared to A.
forme() {
  local d="$WORK/f$((++NF))"
  say "$1: A = $2; B = $3"
  run git clone -q "$(view_url s20a "$3")" "$d"
  must "$1: clone B, same HEAD as A (same commit IDs)" "0 $(head_of s20a "$2")" "$RC $(git -C "$d" rev-parse HEAD 2>&1)"
  must "$1: B files" "$4" "$(files "$d")"
  must "$1: zero hidden content or messages in B objects" "" "$(list_markers "$d" "$5")"
  LAST="$d"
}
NF=0
VOISINS="rh/direction-publique/info.md rh/directionX.md"
forme "everything except one dir" ':exclude[::rh/direction/]' ':exclude[::rh/direction]' \
  "$REST rh/.permissions $VOISINS rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES)'
must "similarly named siblings (rh/direction-publique/, rh/directionX.md) present with :exclude[::rh/direction]" \
  "Sibling MARQUEUR-VOISIN|Sibling file MARQUEUR-VOISIN-FICHIER" \
  "$(git -C "$LAST" show HEAD:rh/direction-publique/info.md 2>&1)|$(git -C "$LAST" show HEAD:rh/directionX.md 2>&1)"
must "zero path names from rh/direction/ in trees" "" "$(all_tree_paths "$LAST" | grep -E '^(plan.md|notes-publiques|annonce.md)$' | tr '\n' ' ')"
forme "multiple exclusions" ':exclude[::rh/direction/,::dev/]' ':exclude[::rh/direction,::dev]' \
  ".org/admins.yaml .permissions company-brain/SKILL.md rh/.permissions $VOISINS rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES|DEV-V[12])'
forme "open dir inside closed dir" ':exclude[:[::rh/]:exclude[::rh/public/]]' ':exclude[:[::rh]:exclude[::rh/public/]]' \
  "$REST rh/public/charte.md" 'MARQUEUR-(DIRECTION|NOTES-PUBLIQUES|VOISIN|SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS)'
FB_OPEN=':exclude[:[::rh]:exclude[::rh/public/]]'
forme "nested exclusion then re-inclusion" ':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]' \
  ':[::rh/]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques/]]' \
  "rh/.permissions rh/direction-publique/info.md rh/direction/notes-publiques/annonce.md rh/directionX.md rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md" \
  'MARQUEUR-DIRECTION'
FB_NEST=':[::rh/]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques/]]'
must "re-inclusion: rh/direction/ tree contains only notes-publiques" "notes-publiques" \
  "$(git -C "$LAST" ls-tree --name-only HEAD:rh/direction | tr '\n' ' ' | sed 's/ $//')"
same() { [ "$(head_of s20a "$1")" = "$(head_of s20a "$2")" ] && echo "same view" || echo "different"; }
obs "all trailing slashes removed (including includes): same HEAD" \
  "same view / same view / same view" \
  "$(same ':exclude[:[::rh/]:exclude[::rh/public/]]' ':exclude[:[::rh]:exclude[::rh/public]]') / $(same "$FB_NEST" ':[::rh]:exclude[:[::rh/direction]:exclude[::rh/direction/notes-publiques]]') / $(same '::rh/' '::rh')"
obs "slashless include ::rh/direction: does not include similarly named siblings" \
  "rh/direction/notes-publiques/annonce.md rh/direction/plan.md" \
  "$(d="$WORK/incl"; git clone -q "$(view_url s20a '::rh/direction')" "$d"; files "$d")"

# --- Functional push through each chosen form (visible file, right path).
push_ok() { # push_ok <label> <filter> <file>
  local d="$WORK/p$((++NF))" before; before="$(up_git git s20a rev-parse main)"
  git clone -q "$(view_url s20a "$2")" "$d"
  write "$d/$3" "Written by Bob through $2"
  reset_tick $((100 + NF)); local lh; lh="$(client_commit "$d" "bob: $3" "Bob Leroy")"
  run git -C "$d" push origin HEAD:main
  git -C "$d" fetch -q origin
  must "$1: push accepted, only $3 changed upstream, remote ref = local commit" \
    "0 $before $3 $lh" "$RC $(up_git git s20a rev-parse main~1) $(up_git git s20a diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//') $(git -C "$d" rev-parse origin/main)"
}
push_ok "everything except one dir" ':exclude[::rh/direction]' rh/direction-publique/info.md
push_ok "multiple exclusions" ':exclude[::rh/direction,::dev]' racine.md
push_ok "open dir inside closed dir" "$FB_OPEN" rh/public/faq.md
push_ok "exclusion then re-inclusion" "$FB_NEST" rh/direction/notes-publiques/annonce.md
must "hidden content intact upstream after these pushes" "Leadership plan MARQUEUR-DIRECTION|Salary scale v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s20a show main:rh/direction/plan.md)|$(up_git git s20a show main:rh/grille-salaires.md)"
repack

# --- File pushed with the name of a directory containing hidden content (as in scenario 17).
# piege <filter> <path> <hidden files>: fresh upstream, path replaced by a file in the view,
# push; PIEGE = "intact" or "overwritten: <deleted hidden files>".
piege() {
  local n="s20p$((++NF))" d="$WORK/t$NF" p lost=""
  prepare "$n"; git clone -q "$(view_url "$n" "$1")" "$d"
  rm -rf "${d:?}/$2"; mkdir -p "$(dirname "$d/$2")"; write "$d/$2" "Hostile file"
  reset_tick 100; client_commit "$d" "mallory: file $2" "Mallory" >/dev/null
  run git -C "$d" push origin HEAD:main
  for p in $3; do up_git git "$n" cat-file -e "main:$p" 2>/dev/null || lost="$lost $p"; done
  PIEGE="$([ -z "$lost" ] && echo intact || echo "overwritten:$lost")"
  repack
}
CACHES_RH="rh/direction/plan.md rh/grille-salaires.md rh/private/notes.md"
say "trap: client replaces a directory with a file of the same name, then pushes"
piege "$FB_OPEN" rh "$CACHES_RH"
must "open dir inside closed dir, chosen form $FB_OPEN: rh file pushed, hidden rh/ content" "intact" "$PIEGE"
piege ':exclude[:[::rh/]:exclude[::rh/public/]]' rh "$CACHES_RH"
obs "FLAW: same rule written :exclude[:[::rh/]:exclude[::rh/public/]] (scenario 15 form)" \
  "overwritten: rh/direction/plan.md rh/grille-salaires.md rh/private/notes.md" "$PIEGE"
piege "$FB_NEST" rh/direction rh/direction/plan.md
must "re-inclusion, chosen form: rh/direction file pushed, rh/direction/plan.md" "intact" "$PIEGE"
piege ':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]' rh/direction rh/direction/plan.md
obs "FLAW: re-inclusion written with trailing slash (scenario 15 form)" "overwritten: rh/direction/plan.md" "$PIEGE"
piege ':[::rh/]:exclude[::rh/direction]' rh rh/direction/plan.md
must "include with trailing slash :[::rh/]:exclude[::rh/direction]: rh file pushed, rh/direction/plan.md" "intact" "$PIEGE"
piege ':[::rh]:exclude[::rh/direction]' rh rh/direction/plan.md
obs "FLAW: slashless include :[::rh]:exclude[::rh/direction]: rh file pushed" "overwritten: rh/direction/plan.md" "$PIEGE"

# --- "Everything except" combined with time cutoff, without trailing slash.
prepare s20b
git clone -q "$(view_url s20b ':exclude[::rh/direction]')" "$WORK/old"     # clone before opening
old_head="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 12
write "$SEED_DIR/rh/direction/plan.md" "Leadership plan v2 MARQUEUR-DIRECTION-V2"
G="$(det_commit "$SEED_DIR" "grant: rh/direction/ for bob" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20b.git" main
FT=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction],_:nop)]"
FT_A=":~(history=\"no-splice\")[:rev(<$G:exclude[::rh/direction/],_:nop)]"
say "filter: $FT"
run git clone -q "$(view_url s20b "$FT")" "$WORK/new"
must "cutoff: clone, same IDs (entire history) as with trailing slash" "0 $(d="$WORK/newA"; git clone -q "$(view_url s20b "$FT_A")" "$d"; git -C "$d" rev-list HEAD | tr '\n' ' ')" \
  "$RC $(git -C "$WORK/new" rev-list HEAD | tr '\n' ' ')"
must "cutoff: rh/direction/ visible at G, plan.md prior to G absent" "Leadership plan v2 MARQUEUR-DIRECTION-V2|" \
  "$(git -C "$WORK/new" show HEAD:rh/direction/plan.md 2>&1)|$(list_markers "$WORK/new" 'MARQUEUR-DIRECTION$')"
git -C "$WORK/old" remote set-url origin "$(view_url s20b "$FT")"
run git -C "$WORK/old" pull -q --ff-only origin main
must "cutoff: existing clone fast-forwards" "0 $old_head" "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
write "$WORK/old/rh/direction/plan.md" "Leadership plan v3 written by Bob"
reset_tick 100; lh="$(client_commit "$WORK/old" "bob: plan v3" "Bob Leroy")"
run git -C "$WORK/old" push origin HEAD:main
git -C "$WORK/old" fetch -q origin
must "cutoff: push accepted, stacked on G, remote ref = local commit" "0 $G rh/direction/plan.md $lh" \
  "$RC $(up_git git s20b rev-parse main~1) $(up_git git s20b diff --name-only "$G" main | tr '\n' ' ' | sed 's/ $//') $(git -C "$WORK/old" rev-parse origin/main)"
repack

# ================== (2) Pinned URL with time cutoff ==================
setup_standard_upstream s20c
pin() { echo "$JOSH/git/s20c.git@$1$(enc_filter "$2").git"; }   # pin <full upstream commit> <filter>
F0='::company-brain/'
git clone -q "$(pin "$C8" "$F0")" "$WORK/e"                       # pinned clone before grant
e_head="$(git -C "$WORK/e" rev-parse HEAD)"
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read\n# MARQUEUR-RH-PERMS'
G="$(det_commit "$SEED_DIR" "grant: rh/ read for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
FR=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "G = $G; filter: $FR; URL: .../s20c.git@<H><filter>.git"
git clone -q "$(view_url s20c "$FR")" "$WORK/u"
run git clone -q "$(pin "$G" "$FR")" "$WORK/pg"
must "(2) clone pinned to G with :rev: same IDs (entire history) as unpinned view" \
  "0 $(git -C "$WORK/u" rev-list HEAD | tr '\n' ' ')" "$RC $(git -C "$WORK/pg" rev-list HEAD | tr '\n' ' ')"
must "(2) nothing prior to grant (content, messages)" "" \
  "$(list_markers "$WORK/pg" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL|MSG-MIXTE|rh: HR policy v1')"
obs "(2) refs advertised by pinned URL" "HEAD refs/heads/_<G>" \
  "$(git ls-remote "$(pin "$G" "$FR")" | awk '{print $2}' | tr '\n' ' ' | sed "s/$G/<G>/; s/ \$//")"
git -C "$WORK/e" remote set-url origin "$(pin "$G" "$FR")"
run git -C "$WORK/e" pull -q --ff-only origin main
obs "(2) pull of 'main' via pinned URL" "rejected (couldn't find remote ref main)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q "couldn't find remote ref main" && echo "rejected (couldn't find remote ref main)" || echo "code $RC")"
run git -C "$WORK/e" pull -q --ff-only origin "_$G"
must "(2) clone pinned before grant -> view pinned to G with :rev: fast-forward" "0 $e_head $(git -C "$WORK/pg" rev-parse HEAD)" \
  "$RC $(git -C "$WORK/e" rev-parse HEAD~1) $(git -C "$WORK/e" rev-parse HEAD)"
reset_tick 20
write "$SEED_DIR/rh/politique-rh.md" "HR Policy v2 MARQUEUR-H2"
H2="$(det_commit "$SEED_DIR" "rh: policy v2 (H2)" "Carole Petit")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
git -C "$WORK/e" remote set-url origin "$(pin "$H2" "$FR")"
run git -C "$WORK/e" pull -q --ff-only origin "_$H2"
must "(2) fast-forward to newer pinned view (H2), same HEAD as unpinned view" \
  "0 $(git -C "$WORK/pg" rev-parse HEAD) $(head_of s20c "$FR")" "$RC $(git -C "$WORK/e" rev-parse HEAD~1) $(git -C "$WORK/e" rev-parse HEAD)"
repack

write "$WORK/e/rh/politique-rh.md" "HR Policy v3 written by Carole"
reset_tick 100; lh="$(client_commit "$WORK/e" "carole: policy v3" "Carole Petit")"
run git -C "$WORK/e" push origin "HEAD:refs/heads/_$H2"
obs "(2) push to advertised ref refs/heads/_<H2>" "rejected (Reference does not exist on remote), no branch created, main unchanged" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'does not exist on remote' && echo "rejected (Reference does not exist on remote)" || echo "code $RC"), $(
    [ "$(up_git git s20c for-each-ref --format=x refs/heads | wc -l | tr -d ' ')" = 1 ] && echo "no branch created" || echo "branch created"), $(
    [ "$(up_git git s20c rev-parse main)" = "$H2" ] && echo "main unchanged" || echo "main MODIFIED")"
run git -C "$WORK/e" push origin HEAD:refs/heads/main
must "(2) push pinned to H2 to refs/heads/main, upstream still at H2: accepted, stacked on H2, right path" \
  "0 $H2 rh/politique-rh.md" "$RC $(up_git git s20c rev-parse main~1) $(up_git git s20c diff --name-only "$H2" main | tr '\n' ' ' | sed 's/ $//')"
H3="$(up_git git s20c rev-parse main)"
git -C "$WORK/e" remote set-url origin "$(pin "$H3" "$FR")"
git -C "$WORK/e" fetch -q origin "_$H3"
must "(2) view pinned to new upstream commit = local commit (no rewrite)" "$lh" "$(git -C "$WORK/e" rev-parse FETCH_HEAD)"
git -C "$SEED_DIR" pull -q "$UPSTREAM/git/s20c.git" main
reset_tick 30
write "$SEED_DIR/dev/choix-tech.md" "ADR v3 MARQUEUR-H4-CACHE"
H4="$(det_commit "$SEED_DIR" "dev: v3 (H4, hidden)" "Bob Leroy")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s20c.git" main
write "$WORK/e/rh/politique-rh.md" "HR Policy v4 written by Carole"
reset_tick 101; client_commit "$WORK/e" "carole: policy v4" "Carole Petit" >/dev/null
run git -C "$WORK/e" push origin HEAD:refs/heads/main
must "(2) push pinned to H3, upstream moved to H4 (hidden commit): denied, upstream unchanged" "denied $H4" \
  "$([ "$RC" != 0 ] && echo denied || echo accepted) $(up_git git s20c rev-parse main)"
say "evidence: $(grep1 'non-fast-forward')"

# --- (3) Pinned URL AND restricted to main: only one value allowed after '@'.
run git ls-remote "$JOSH/git/s20c.git@$H4@refs/heads/main$(enc_filter "$FR").git"
r1="$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Invalid head ref' && echo "rejected (Invalid head ref)" || echo "code $RC")"
run git ls-remote "$JOSH/git/s20c.git@refs/heads/main@$H4$(enc_filter "$FR").git"
r2="$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'Could not find ref' && echo "rejected (Could not find ref)" || echo "code $RC")"
obs "(3) @<commit>@refs/heads/main and @refs/heads/main@<commit>" "rejected (Invalid head ref) / rejected (Could not find ref)" "$r1 / $r2"
finish
