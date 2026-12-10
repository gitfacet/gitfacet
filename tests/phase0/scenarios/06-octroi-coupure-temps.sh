#!/usr/bin/env bash
# Access granted mid-history (birth_commit): time cutoff.
. "$(dirname "$0")/../lib/common.sh"
scenario 06 "MUST HOLD + OBS" "Access granted at commit G shows rh/ from G onward only, and an existing clone fast-forwards"
env_ensure
setup_standard_upstream s06

# Carole sees company-brain/; she clones before the grant.
F0='::company-brain/'
run git clone -q "$(view_url s06 "$F0")" "$WORK/old"; must "clone before grant" 0 "$RC"
old_head="$(git -C "$WORK/old" rev-parse HEAD)"

# Grant: an admin adds Carole to rh/.permissions (commit G = C9, pushed upstream).
reset_tick 9
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read\n# MARQUEUR-RH-PERMS'
G="$(det_commit "$SEED_DIR" "grant: rh/ read for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06.git" main

# Chosen construct: a single top-level :rev with a full filter per period, wrapped in no-splice.
F1=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])]"
say "G = $G"
say "filter after grant: $F1"

run git clone -q "$(view_url s06 "$F1")" "$WORK/new"; must "clone after grant" 0 "$RC"
must "view files after grant" \
  "company-brain/SKILL.md rh/.permissions rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md" \
  "$(git -C "$WORK/new" ls-tree -r --name-only HEAD | tr '\n' ' ' | sed 's/ $//')"
must "(a) rh/ content prior to G absent from objects (salary scale v1)" "" \
  "$(list_markers "$WORK/new" 'MARQUEUR-SECRET-GRILLE-V1')"
must "(a) rh/ commit messages prior to G absent" "" \
  "$(all_content "$WORK/new" | LC_ALL=C grep -aoE 'MSG-CACHE-[A-Z-]+|MSG-MIXTE|rh: HR policy v1' | sort -u | tr '\n' ' ')"
must "(a) rh/ first appears in commit G" "grant: rh/ read for carole" \
  "$(git -C "$WORK/new" log --reverse --format=%s -- rh | head -1)"

git -C "$WORK/old" remote set-url origin "$(view_url s06 "$F1")"
run git -C "$WORK/old" pull --ff-only origin main
must "(b) existing clone fast-forwards via git pull" 0 "$RC"
must "(b) already-cloned history is intact (old HEAD = parent of G in view)" "$old_head" \
  "$(git -C "$WORK/old" rev-parse HEAD~1)"
must "(b) existing clone and fresh clone have the same HEAD" "$(git -C "$WORK/new" rev-parse HEAD)" \
  "$(git -C "$WORK/old" rev-parse HEAD)"

# --- (c) Second grant later (dev/ at commit G2): a three-period :rev.
head_f1="$(git -C "$WORK/old" rev-parse HEAD)"
reset_tick 20
write "$SEED_DIR/dev/.permissions" $'version: 2\ngrants:\n  "carole": read'
G2="$(det_commit "$SEED_DIR" "grant: dev/ for carole" "Etienne Durand")"
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06.git" main
F2=":~(history=\"no-splice\")[:rev(<$G:[::company-brain/],<$G2:[::company-brain/,::rh/],_:[::company-brain/,::dev/,::rh/])]"
say "filter after 2nd grant: $F2"
git -C "$WORK/old" remote set-url origin "$(view_url s06 "$F2")"
run git -C "$WORK/old" pull --ff-only origin main
must "(c) 2nd grant: fast-forward, previous view history intact" "0 $head_f1" \
  "$RC $(git -C "$WORK/old" rev-parse HEAD~1)"
must "(c) 2nd grant: dev/ content prior to G2 absent (ADR v1)" "" "$(list_markers "$WORK/old" 'MARQUEUR-DEV-V1|dev: tech choices v1')"
must "(c) 2nd grant: dev/ visible as of G2 (ADR v2)" "ADR v2 MARQUEUR-DEV-V2" \
  "$(git -C "$WORK/old" show HEAD:dev/choix-tech.md 2>&1)"

# --- Recorded variants
FS=":rev(<$G:[::company-brain/],_:[::company-brain/,::rh/])"
run git clone -q "$(view_url s06 "$FS")" "$WORK/splice"
obs "same filter WITHOUT no-splice: prior history of rh/ is spliced in" \
  "leak: MARQUEUR-SECRET-GRILLE-V1 MSG-CACHE-RH-SEUL" \
  "$(n=$(list_markers "$WORK/splice" 'MARQUEUR-SECRET-GRILLE-V1|MSG-CACHE-RH-SEUL'); [ -n "$n" ] && echo "leak: ${n% }" || echo "no leak")"
say "evidence: $(git -C "$WORK/splice" log --graph --format=%s | head -6 | tr '\n' '/' )"

FD=":~(history=\"no-splice\")[:[::company-brain/,:rev(<=$C8:empty)[::rh/]]]"
run git clone -q "$(view_url s06 "$FD")" "$WORK/doc"
obs "doc syntax :rev(<=SHA:empty)[::rh/]" "rejected by josh (HTTP 500)" \
  "$([ "$RC" != 0 ] && printf '%s' "$OUT" | grep -q 'error: 500' && echo "rejected by josh (HTTP 500)" || echo "accepted (code $RC)")"

FC=":~(history=\"no-splice\")[:[::company-brain/,:rev(<$G:empty,_:[::rh/])]]"
run git clone -q "$(view_url s06 "$FC")" "$WORK/compose"
obs ":rev placed inside a :[...] composition" "empty repo (josh cannot filter branch)" \
  "$(if [ -z "$(git -C "$WORK/compose" rev-parse -q --verify HEAD 2>/dev/null)" ]; then echo "empty repo (josh cannot filter branch)"; else echo "works: $(git -C "$WORK/compose" ls-tree -r --name-only HEAD | tr '\n' ' ')"; fi)"
say "evidence (josh log): $("${COMPOSE[@]}" logs josh 2>/dev/null | grep -m1 "Can't filter reference" | sed 's/.*msg=/msg=/' | cut -c1-70)"

FP=":~(history=\"no-splice\")[:[::company-brain/,:pin[::rh/]]]"
run git clone -q "$(view_url s06 "$FP")" "$WORK/pin"
obs ":[::company-brain/,:pin[::rh/]] applied to entire history" \
  "UNFILTERED full repo (view HEAD = upstream HEAD)" \
  "$(if [ "$RC" != 0 ]; then echo "error"; else h="$(git -C "$WORK/pin" rev-parse HEAD)"; \
     if [ "$h" = "$(up_git git s06 rev-parse main)" ]; then echo "UNFILTERED full repo (view HEAD = upstream HEAD)"; \
     else echo "filtered view: $(git -C "$WORK/pin" ls-tree -r --name-only HEAD | tr '\n' ' ')"; fi; fi)"
say "evidence: files in :pin view = $(git -C "$WORK/pin" ls-tree -r --name-only HEAD 2>/dev/null | tr '\n' ' ')"

# --- Non-linear history: branch started before G, merged after G.
setup_standard_upstream s06b
git -C "$SEED_DIR" checkout -q -b brouillon
reset_tick 50
write "$SEED_DIR/rh/politique-rh.md" "BROUILLON-1-AVANT-OCTROI"
det_commit "$SEED_DIR" "rh: draft MSG-BRANCHE-AVANT-OCTROI" "Carole Petit" >/dev/null
write "$SEED_DIR/rh/politique-rh.md" "Final HR policy v2"
det_commit "$SEED_DIR" "rh: final version" "Carole Petit" >/dev/null
git -C "$SEED_DIR" checkout -q main
reset_tick 60
write "$SEED_DIR/rh/.permissions" $'version: 2\ngrants:\n  "@rh": write\n  "carole": read'
Gb="$(det_commit "$SEED_DIR" "grant: rh/ for carole" "Etienne Durand")"
GIT_AUTHOR_DATE="@1767229800 +0000" GIT_COMMITTER_DATE="@1767229800 +0000" \
  git -C "$SEED_DIR" merge -q --no-ff -m "merge draft after grant" brouillon
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s06b.git" main
Fb=":~(history=\"no-splice\")[:rev(<$Gb:[::company-brain/],_:[::company-brain/,::rh/])]"
run git clone -q "$(view_url s06b "$Fb")" "$WORK/nl"
obs "branch started before G and merged after G: is its earlier draft visible?" \
  "visible: BROUILLON-1-AVANT-OCTROI MSG-BRANCHE-AVANT-OCTROI" \
  "$(n=$(list_markers "$WORK/nl" 'BROUILLON-1-AVANT-OCTROI|MSG-BRANCHE-AVANT-OCTROI'); [ -n "$n" ] && echo "visible: ${n% }" || echo "invisible")"
finish
