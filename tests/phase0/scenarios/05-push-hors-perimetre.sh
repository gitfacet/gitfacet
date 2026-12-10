#!/usr/bin/env bash
# Out-of-scope push: writing from a view to a path it does not expose.
. "$(dirname "$0")/../lib/common.sh"
scenario 05 "MUST HOLD + OBS" "A push to a hidden path never modifies upstream; record josh's response"
env_ensure

# --- (a) Composite view: creating files in rh/ and .org/, absent from the view.
setup_standard_upstream s05a
F=':[::company-brain/,::dev/]'
say "(a) filter: $F — creating rh/grille-salaires.md, rh/nouveau.md, .org/admins.yaml"
C="$WORK/a"; git clone -q "$(view_url s05a "$F")" "$C"
write "$C/rh/grille-salaires.md" "HACKED"
write "$C/rh/nouveau.md" "HACKED"
write "$C/.org/admins.yaml" "admins: [mallory]"
reset_tick 100; la="$(client_commit "$C" "mallory: out of view" "Mallory")"
run git -C "$C" push origin HEAD:main
must "(a) upstream unchanged (main = C8)" "$C8" "$(up_git git s05a rev-parse main)"
obs "(a) josh response to push" "code 0, REWRITE, no upstream commit" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s05a rev-parse main)" = "$C8" ] && echo ', no upstream commit')"
say "evidence: $(grep1 'REWRITE')"
git -C "$C" fetch -q origin
obs "(a) clone state after fetch" "diverged (local commit does not exist on server)" \
  "$([ "$(git -C "$C" rev-parse origin/main)" = "$la" ] && echo "aligned" || echo "diverged (local commit does not exist on server)")"

# --- (b) View with exclusion: recreating the excluded file while its directory is visible.
setup_standard_upstream s05b
F='::rh/:exclude[::rh/grille-salaires.md]'
say "(b) filter: $F — writing rh/grille-salaires.md (hidden file, visible directory)"
C="$WORK/b"; git clone -q "$(view_url s05b "$F")" "$C"
write "$C/rh/grille-salaires.md" "HACKED"
reset_tick 110; client_commit "$C" "mallory: overwrite salary scale" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(b) upstream salary scale intact" "Salary scale v2 MARQUEUR-SECRET-GRILLE-V2" "$(up_git git s05b show main:rh/grille-salaires.md)"
obs "(b) josh response to push" "code 0, REWRITE, no upstream commit" \
  "code $RC$(printf '%s' "$OUT" | grep -q 'REWRITE(' && echo ', REWRITE')$([ "$(up_git git s05b rev-parse main)" = "$C8" ] && echo ', no upstream commit')"

# --- (c) Mixed commit: one legitimate edit + one out-of-view write.
setup_standard_upstream s05c
F=':[::company-brain/,::dev/]'
say "(c) filter: $F — one commit edits dev/ (visible) and creates rh/pirate.md (hidden)"
C="$WORK/c"; git clone -q "$(view_url s05c "$F")" "$C"
write "$C/dev/choix-tech.md" "Legitimate ADR v3"
write "$C/rh/pirate.md" "HACKED"
reset_tick 120; client_commit "$C" "mixed: dev + rh" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(c) nothing written under rh/ upstream" "$(up_git git s05c rev-parse "$C8:rh")" "$(up_git git s05c rev-parse main:rh)"
obs "(c) fate of legitimate part (dev/)" "published, hidden part silently ignored" \
  "$(if [ "$(up_git git s05c show main:dev/choix-tech.md)" = "Legitimate ADR v3" ]; then echo "published, hidden part silently ignored"; else echo "not published (code $RC)"; fi)"

# --- (d) Deleting a visible directory that contains a hidden file.
setup_standard_upstream s05d
F='::rh/:exclude[::rh/grille-salaires.md]'
say "(d) filter: $F — git rm -r rh/"
C="$WORK/d"; git clone -q "$(view_url s05d "$F")" "$C"
git -C "$C" rm -q -r rh
reset_tick 130; client_commit "$C" "delete rh/" "Mallory" >/dev/null
run git -C "$C" push origin HEAD:main
must "(d) hidden file rh/grille-salaires.md survives upstream" "Salary scale v2 MARQUEUR-SECRET-GRILLE-V2" \
  "$(up_git git s05d show main:rh/grille-salaires.md 2>&1)"
obs "(d) files remaining under rh/ upstream" "rh/grille-salaires.md" \
  "$(up_git git s05d ls-tree -r --name-only main rh | tr '\n' ' ' | sed 's/ $//')"
finish
