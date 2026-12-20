#!/usr/bin/env bash
# Real repository etdej/git-acl-demo (a98ef33) served by the Rust gateway in front of hardened facet-engine:
# views of all six users, auth rejections, and denied pushes without mutating upstream.
. "$(dirname "$0")/../lib/e2e.sh"
scenario 13 "MUST HOLD" "Real repository etdej/git-acl-demo: views for 6 roles, auth rejections, and denied pushes without upstream mutation"
env_ensure
reset_demo

head0="$(up_git rev-parse main)"
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

# history_state <dir> <path>: present or absent in the objects and log of every ref; "unreadable" when
# git fails, so a broken clone never passes as absent.
history_state() {
  local objects log
  objects="$(git -C "$1" rev-list --all --objects)" && log="$(git -C "$1" log --all --stat --format='%B')" \
    || { echo unreadable; return; }
  if grep -Fq -- "$2" <<<"$objects" || grep -Fq -- "$2" <<<"$log"; then echo present; else echo absent; fi
}

check_demo_user() {
  local who="$1" want="$2" hidden="$3" p
  local dir="$WORK/demo-$who"
  run git clone -q "$(gw_url "$who")" "$dir"
  must "$who: clone" 0 "$RC"
  for p in $want; do
    must "$who: sees $p" "present" "$([ -e "$dir/$p" ] && echo present || echo absent)"
  done
  for p in $hidden; do
    must "$who: does not see $p" "absent" "$([ -e "$dir/$p" ] && echo present || echo absent)"
    must "$who: $p absent from history" "absent" "$(history_state "$dir" "$p")"
  done
}

# etienne is the repository admin (admin in the root .permissions): he sees direction/, which grants
# him, but not the closed folders and files that don't (ADR-019), so his view is filtered too.
check_demo_user etienne \
  "README.md direction/strategie-2027.md" \
  "rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md users/bob/notes.md"
must "etienne: filtered view, HEAD differs from upstream ($head0)" "differs" \
  "$([ "$head0" != "$(git -C "$WORK/demo-etienne" rev-parse HEAD)" ] && echo differs || echo same)"

check_demo_user alice \
  "README.md company-brain/SKILL.md dev/choix-tech.md dev/stack.md users/alice/notes.md rh/politique-rh.md direction/annonce-reorg.md" \
  "users/bob/notes.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md direction/strategie-2027.md"

check_demo_user bob \
  "dev/stack.md users/bob/notes.md rh/politique-rh.md" \
  "users/alice/notes.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md direction/strategie-2027.md direction/annonce-reorg.md"

check_demo_user claire \
  "rh/politique-rh.md" \
  "rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md users/bob/notes.md direction/strategie-2027.md"

check_demo_user carole \
  "rh/politique-rh.md rh/grille-salaires.md rh/confidentiel/enquete-interne.md" \
  "users/alice/notes.md users/bob/notes.md direction/strategie-2027.md"

check_demo_user julien \
  "direction/annonce-reorg.md dev/stack.md" \
  "direction/strategie-2027.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md users/bob/notes.md"

must "no auth -> 401" 401 "$(code "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "invalid login ../bad -> 401" 401 "$(code -u "$(basic_as ../bad)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"
must "unknown user mallory -> 403" 403 "$(code -u "$(basic_as mallory)" "$GATEWAY/private/depot.git/info/refs?service=git-upload-pack")"

deny_push() {
  local label="$1" relpath="$2" refspec="$3"
  local dir="$WORK/deny-$label"
  rm -rf "$dir"
  git clone -q "$(gw_url bob)" "$dir"
  mkdir -p "$(dirname "$dir/$relpath")"
  printf 'attempt %s\n' "$label" >"$dir/$relpath"
  git -C "$dir" -c user.name=bob -c user.email=bob@example.test add -A
  git -C "$dir" -c user.name=bob -c user.email=bob@example.test commit -qm "denied $label"
  run git -C "$dir" push origin "$refspec"
  must "bob push ($label): refused" "refused" "$([ "$RC" != 0 ] && echo refused || echo accepted)"
  must "bob push ($label): no hidden path leaked" "" \
    "$(printf '%s\n' "$OUT" | grep -Eo 'enquete-interne|strategie-2027|grille-salaires' || true)"
}

deny_push read-only rh/politique-rh.md HEAD:main
deny_push outside-view users/alice/notes.md HEAD:main
deny_push collision rh/confidentiel HEAD:main
deny_push other-branch rh/politique-rh.md HEAD:refs/heads/hack

must "upstream unchanged after all attempts" "$head0" "$(up_git rev-parse main)"
must "upstream: only main branch" "main" "$(up_git for-each-ref --format='%(refname:short)' refs/heads | tr -d '\r')"
finish
