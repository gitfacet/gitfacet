#!/usr/bin/env bash
# Simple filtered view: a user who only reads rh/ clones the repository.
. "$(dirname "$0")/../lib/common.sh"
scenario 01 "MUST HOLD" "A view limited to rh/ contains zero objects (content, path name, message) from any other directory"
env_ensure
setup_standard_upstream s01

F='::rh/'
say "filter: $F"
C="$WORK/clone"
run git clone -q "$(view_url s01 "$F")" "$C"
must "cloning the view succeeds" 0 "$RC"

must "checked-out files: only under rh/" \
  ".permissions grille-salaires.md politique-rh.md private/notes.md" \
  "$(git -C "$C" ls-tree -r --name-only HEAD | sed 's|^rh/||' | tr '\n' ' ' | sed 's/ $//')"

must "paths of all reachable objects (rev-list --all --objects) outside rh/" 0 \
  "$(git -C "$C" rev-list --all --objects | awk 'NF>1 {print $2}' | grep -vc '^rh\(/\|$\)')"

must "names present in all locally stored trees" \
  ".permissions grille-salaires.md notes.md politique-rh.md private rh" \
  "$(all_tree_paths "$C" | tr '\n' ' ' | sed 's/ $//')"

must "content of hidden files present in any local object (root, .org, skill, dev markers)" "" \
  "$(list_markers "$C" 'MARQUEUR-(RACINE|ORG|SKILL-V[12]|DEV-V[12])')"

must "messages of commits touching only hidden paths" "" \
  "$(all_messages "$C" | grep -E '^(init:|skill:|dev:)' | tr '\n' ';')"

must "refs advertised by server" "HEAD refs/heads/main" \
  "$(git ls-remote "$(view_url s01 "$F")" | awk '{print $2}' | tr '\n' ' ' | sed 's/ $//')"

say "downloaded: $(obj_count "$C") objects, $(pack_bytes "$C") pack bytes ($(git -C "$C" rev-list --count HEAD) commits)"
finish
