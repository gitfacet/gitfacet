#!/usr/bin/env bash
set -u -o pipefail
source "$(dirname "$0")/../lib/proxy_harness.sh"

failures=0
check() {
  "$@" || failures=1
}

attempt() {
  local name=$1
  local path=$2
  local content=$3
  local ref=$4
  local directory="$E2E_WORK/denied-$name"
  rm -rf "$directory"
  client_clone bob "$directory"
  check assert_client_ok
  git -C "$directory" config user.email bob@users.noreply.gitfacet.com
  git -C "$directory" config user.name bob
  mkdir -p "$(dirname "$directory/$path")"
  printf '%s\n' "$content" >"$directory/$path"
  git -C "$directory" add -A
  git -C "$directory" commit -qm "denied $name"
  client_push bob "$directory" "$ref"
  check assert_client_fails
  check assert_client_output_not_contains enquete-interne
  check assert_client_output_not_contains strategie-2027
  check assert_client_output_not_contains grille-salaires
}

attempt read-only rh/politique-rh.md denied-read HEAD:main
attempt outside-view users/alice/notes.md denied-alice HEAD:main
attempt collision rh/confidentiel denied-collision HEAD:main
attempt branch rh/politique-rh.md denied-branch HEAD:refs/heads/hack
check assert_upstream_head_equals "$BASE_SHA"
check assert_upstream_only_main
report_verdict "four pushes denied without leak" "HEAD unchanged, only main branch"
(( failures == 0 ))
