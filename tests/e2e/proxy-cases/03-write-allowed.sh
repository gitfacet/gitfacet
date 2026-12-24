#!/usr/bin/env bash
set -u -o pipefail
source "$(dirname "$0")/../lib/proxy_harness.sh"

failures=0
check() {
  "$@" || failures=1
}

directory="$E2E_WORK/bob-write"
rm -rf "$directory"
client_clone bob "$directory"
check assert_client_ok
alice_tree=$(upstream_tree_hash users/alice)
rh_tree=$(upstream_tree_hash rh/confidentiel)
direction_tree=$(upstream_tree_hash direction)
git -C "$directory" config user.email bob@users.noreply.gitfacet.com
git -C "$directory" config user.name bob
printf 'bob write\n' >>"$directory/users/bob/notes.md"
git -C "$directory" add users/bob/notes.md
git -C "$directory" commit -qm 'bob allowed write (users/bob)'
printf 'updated stack\n' >>"$directory/dev/stack.md"
git -C "$directory" add dev/stack.md
git -C "$directory" commit -qm 'bob allowed write (dev/stack)'
client_push bob "$directory" HEAD:main
check assert_client_ok
check assert_upstream_head_changed "$BASE_SHA"
check assert_upstream_only_main
check assert_upstream_linear_history
check assert_upstream_file_contains users/bob/notes.md 'bob write'
check assert_upstream_file_contains dev/stack.md 'updated stack'
check assert_upstream_tree_unchanged users/alice "$alice_tree"
check assert_upstream_tree_unchanged rh/confidentiel "$rh_tree"
check assert_upstream_tree_unchanged direction "$direction_tree"
report_verdict "bob push accepted" "linear main, two files modified"
(( failures == 0 ))
