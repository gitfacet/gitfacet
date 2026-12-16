#!/usr/bin/env bash
set -u -o pipefail
source "$(dirname "$0")/../lib/proxy_harness.sh"

failures=0
check() {
  "$@" || failures=1
}

clone_user() {
  local user=$1
  local directory="$E2E_WORK/$user"
  rm -rf "$directory"
  client_clone "$user" "$directory"
  check assert_client_ok
}

check_visible() {
  local user=$1
  shift
  local path
  for path in "$@"; do
    check assert_client_file_exists "$E2E_WORK/$user/$path"
  done
}

check_hidden() {
  local user=$1
  shift
  local path
  for path in "$@"; do
    check assert_client_file_absent "$E2E_WORK/$user/$path"
    check assert_client_history_not_contains "$E2E_WORK/$user" "$path"
  done
}

for user in bob claire carole etienne; do
  clone_user "$user"
done
check_visible bob dev/stack.md users/bob/notes.md rh/politique-rh.md
check_hidden bob users/alice/notes.md rh/confidentiel/enquete-interne.md rh/grille-salaires.md \
  direction/strategie-2027.md direction/annonce-reorg.md
check_visible claire rh/politique-rh.md
check_hidden claire rh/confidentiel/enquete-interne.md rh/grille-salaires.md users/alice/notes.md \
  users/bob/notes.md direction/strategie-2027.md
check_visible carole rh/politique-rh.md rh/grille-salaires.md rh/confidentiel/enquete-interne.md
check_hidden carole users/alice/notes.md users/bob/notes.md direction/strategie-2027.md
# etienne, the repository admin (admin in the root .permissions), sees direction/, which grants
# him, but no closed folder or file that doesn't (ADR-019).
check_visible etienne direction/strategie-2027.md
check_hidden etienne rh/confidentiel/enquete-interne.md rh/grille-salaires.md \
  users/alice/notes.md users/bob/notes.md
run_git anon ls-remote "$PROXY_URL"
check assert_client_fails
run_git ../bad ls-remote "$PROXY_URL"
check assert_client_fails
check assert_upstream_head_equals "$BASE_SHA"
report_verdict "clones, roles, and 401 rejections" "HEAD unchanged ($BASE_SHA)"
(( failures == 0 ))
