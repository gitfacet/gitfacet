#!/usr/bin/env bash
set -u -o pipefail
source "$(dirname "$0")/../lib/proxy_harness.sh"

failures=0
check() {
  "$@" || failures=1
}

rh_tree=$(upstream_tree_hash rh/confidentiel)
direction_tree=$(upstream_tree_hash direction)

for user in alice bob; do
  directory="$E2E_WORK/con-$user"
  rm -rf "$directory"
  client_clone "$user" "$directory"
  check assert_client_ok
  client_commit_file "$directory" "$user" "users/$user/notes.md" \
    "parallel $user\n" "parallel $user"
 done

alice_rc_file="$E2E_WORK/con-alice.rc"
bob_rc_file="$E2E_WORK/con-bob.rc"
(client_push alice "$E2E_WORK/con-alice" HEAD:main; echo $? >"$alice_rc_file") &
alice_pid=$!
(client_push bob "$E2E_WORK/con-bob" HEAD:main; echo $? >"$bob_rc_file") &
bob_pid=$!
wait "$alice_pid" "$bob_pid"
alice_rc=$(cat "$alice_rc_file")
bob_rc=$(cat "$bob_rc_file")
if [[ "$alice_rc" -ne 0 && "$bob_rc" -ne 0 ]]; then
  echo "les deux pushes parallèles ont échoué (alice=$alice_rc, bob=$bob_rc)" >&2
  failures=1
fi
if [[ "$alice_rc" -ne 0 ]]; then
  client_pull_rebase alice "$E2E_WORK/con-alice"
  check assert_client_ok
  client_push alice "$E2E_WORK/con-alice" HEAD:main
  check assert_client_ok
fi
if [[ "$bob_rc" -ne 0 ]]; then
  client_pull_rebase bob "$E2E_WORK/con-bob"
  check assert_client_ok
  client_push bob "$E2E_WORK/con-bob" HEAD:main
  check assert_client_ok
fi
check assert_upstream_only_main
check assert_upstream_linear_history
check assert_upstream_file_contains users/alice/notes.md 'parallel alice'
check assert_upstream_file_contains users/bob/notes.md 'parallel bob'
check assert_upstream_tree_unchanged rh/confidentiel "$rh_tree"
check assert_upstream_tree_unchanged direction "$direction_tree"
report_verdict "deux pushes concurrents réconciliés" "main linéaire, deux fichiers présents"
(( failures == 0 ))
