#!/usr/bin/env bash
# Open directory inside a closed directory, and nested exclusion then re-inclusion.
. "$(dirname "$0")/../lib/common.sh"
scenario 15 "MUST HOLD + OBS" "rh/public/ opened inside closed rh/, and rh/direction/notes-publiques/ reopened inside closed rh/direction/"
env_ensure
setup_standard_upstream s15

files() { git -C "$1" ls-tree -r --name-only HEAD 2>&1 | tr '\n' ' ' | sed 's/ $//'; }
reset_tick 9
write "$SEED_DIR/rh/public/charte.md" "HR Charter v1 MARQUEUR-RH-PUBLIC"
write "$SEED_DIR/rh/direction/plan.md" "Leadership plan MARQUEUR-DIRECTION"
write "$SEED_DIR/rh/direction/notes-publiques/annonce.md" "Announcement MARQUEUR-NOTES-PUBLIQUES"
det_commit "$SEED_DIR" "rh: public, direction, public notes" "Carole Petit" >/dev/null
git -C "$SEED_DIR" push -q "$UPSTREAM/git/s15.git" main
RH_HIDDEN='MARQUEUR-(SECRET-GRILLE-V[12]|SECRET-PRIVE|POLITIQUE-V1|RH-PERMS|DIRECTION)'

# --- (a) Bob reads company-brain/ and rh/public/, not the rest of rh/.
FA=':[::company-brain/,::rh/public/]'
say "filter (a): $FA"
run git clone -q "$(view_url s15 "$FA")" "$WORK/a"; must "(a) clone" 0 "$RC"
must "(a) files: rh/public/ at its real path, nothing else from rh/" "company-brain/SKILL.md rh/public/charte.md" "$(files "$WORK/a")"
must "(a) zero content from rest of rh/ in objects" "" "$(list_markers "$WORK/a" "$RH_HIDDEN")"
must "(a) zero sibling filenames in trees" "" \
  "$(all_tree_paths "$WORK/a" | grep -E '^(\.permissions|grille-salaires.md|politique-rh.md|private|notes.md|direction|plan.md|notes-publiques|annonce.md)$' | tr '\n' ' ')"
must "(a) rh/ tree contains only public" "public" "$(git -C "$WORK/a" ls-tree --name-only HEAD:rh | tr '\n' ' ' | sed 's/ $//')"
write "$WORK/a/rh/public/charte.md" "HR Charter v2 written by Bob"
write "$WORK/a/rh/public/faq.md" "FAQ written by Bob"
before="$(up_git git s15 rev-parse main)"
reset_tick 100
local_head="$(client_commit "$WORK/a" "bob: charter v2 and FAQ" "Bob Leroy")"
run git -C "$WORK/a" push origin HEAD:main
must "(a) push into rh/public/ accepted" 0 "$RC"
must "(a) modified files upstream, at the right path" "rh/public/charte.md rh/public/faq.md" \
  "$(up_git git s15 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "(a) upstream advances by one commit, rest of rh/ intact" "$before $(up_git git s15 rev-parse "$before:rh/direction" "$before:rh/grille-salaires.md" | tr '\n' ' ')" \
  "$(up_git git s15 rev-parse main~1) $(up_git git s15 rev-parse main:rh/direction main:rh/grille-salaires.md | tr '\n' ' ')"
git -C "$WORK/a" fetch -q origin
must "(a) remote ref = local commit after push" "$local_head" "$(git -C "$WORK/a" rev-parse origin/main)"

# Same rule written starting from "everything except rh/" (scenario 14): rh/public/ reopened.
FA2=':exclude[:[::rh/]:exclude[::rh/public/]]'
say "filter (a'): $FA2"
run git clone -q "$(view_url s15 "$FA2")" "$WORK/a2"; must "(a') clone 'everything except rh/, but rh/public/'" 0 "$RC"
must "(a') files: full root, only rh/public/ from rh/" \
  ".org/admins.yaml .permissions company-brain/SKILL.md dev/choix-tech.md rh/public/charte.md rh/public/faq.md" "$(files "$WORK/a2")"
must "(a') zero content or names from rest of rh/" "" \
  "$(list_markers "$WORK/a2" "$RH_HIDDEN")$(all_tree_paths "$WORK/a2" | grep -E '^(grille-salaires.md|politique-rh.md|private|direction|notes-publiques)$' | tr '\n' ' ')"
probe() { local d="$WORK/p"; rm -rf "$d"; run git clone -q "$(view_url s15 "$1")" "$d"
  [ "$RC" = 0 ] && [ "$(git -C "$d" rev-parse HEAD 2>/dev/null)" = "$2" ] && echo "same view" || echo "different: $(files "$d" | sed 's/.*company-brain\/SKILL.md dev\/choix-tech.md//')"; }
# probe_path <filter> <expected HEAD> <path>: "same view", or presence of expected path.
probe_path() {
  local r; r="$(probe "$1" "$2")"
  if [ "$r" = "same view" ]; then echo "$r"
  elif git -C "$WORK/p" cat-file -e "HEAD:$3" 2>/dev/null; then echo "different: $3/ present"
  else echo "different: $3/ absent"; fi
}
head_a2="$(git -C "$WORK/a2" rev-parse HEAD)"
obs "(a') composition spellings :[:exclude[::rh/],::rh/public/] and :[::rh/public/,:exclude[::rh/]]" "same view / same view" \
  "$(probe ':[:exclude[::rh/],::rh/public/]' "$head_a2") / $(probe ':[::rh/public/,:exclude[::rh/]]' "$head_a2")"
obs "(a') chained spelling :exclude[::rh/]:[:/,::rh/public/] (exclusion applied first)" \
  "different: rh/public/ absent" \
  "$(probe_path ':exclude[::rh/]:[:/,::rh/public/]' "$head_a2" rh/public)"

# --- (b) Claire reads rh/, except rh/direction/, but rh/direction/notes-publiques/ is reopened.
FB=':[::rh/]:exclude[:[::rh/direction/]:exclude[::rh/direction/notes-publiques/]]'
say "filter (b): $FB"
run git clone -q "$(view_url s15 "$FB")" "$WORK/b"; must "(b) clone" 0 "$RC"
must "(b) files: rh/ without rh/direction/, except notes-publiques/" \
  "rh/.permissions rh/direction/notes-publiques/annonce.md rh/grille-salaires.md rh/politique-rh.md rh/private/notes.md rh/public/charte.md rh/public/faq.md" \
  "$(files "$WORK/b")"
must "(b) zero content or names from rh/direction/ outside notes-publiques/" "" \
  "$(list_markers "$WORK/b" 'MARQUEUR-DIRECTION')$(all_tree_paths "$WORK/b" | grep -E '^plan.md$')"
must "(b) rh/direction/ tree contains only notes-publiques" "notes-publiques" \
  "$(git -C "$WORK/b" ls-tree --name-only HEAD:rh/direction | tr '\n' ' ' | sed 's/ $//')"
write "$WORK/b/rh/direction/notes-publiques/annonce.md" "Announcement v2 written by Claire"
before="$(up_git git s15 rev-parse main)"
reset_tick 110
local_head="$(client_commit "$WORK/b" "claire: announcement v2" "Claire Moreau")"
run git -C "$WORK/b" push origin HEAD:main
must "(b) push into rh/direction/notes-publiques/ accepted, at right path" "0 rh/direction/notes-publiques/annonce.md" \
  "$RC $(up_git git s15 diff --name-only "$before" main | tr '\n' ' ' | sed 's/ $//')"
must "(b) rh/direction/plan.md intact upstream" "Leadership plan MARQUEUR-DIRECTION" "$(up_git git s15 show main:rh/direction/plan.md)"
git -C "$WORK/b" fetch -q origin
must "(b) remote ref = local commit after push" "$local_head" "$(git -C "$WORK/b" rev-parse origin/main)"
head_b="$(git -C "$WORK/b" rev-parse HEAD)"
obs "(b) composition spelling :[:[::rh/]:exclude[::rh/direction/],::rh/direction/notes-publiques/]" "same view" \
  "$(probe ':[:[::rh/]:exclude[::rh/direction/],::rh/direction/notes-publiques/]' "$head_b")"
obs "(b) chained spelling :[::rh/]:exclude[::rh/direction/]:[:/,::rh/direction/notes-publiques/]" \
  "different: rh/direction/notes-publiques/ absent" \
  "$(probe_path ':[::rh/]:exclude[::rh/direction/]:[:/,::rh/direction/notes-publiques/]' "$head_b" rh/direction/notes-publiques)"
finish
