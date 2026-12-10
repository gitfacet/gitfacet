#!/usr/bin/env bash
set -u -o pipefail
source "$(dirname "$0")/../lib/proxy_harness.sh"

failures=0
check() {
  "$@" || failures=1
}

directory="$E2E_WORK/alice"
rm -rf "$directory"
client_clone alice "$directory"
check assert_client_ok
for path in README.md company-brain/SKILL.md dev/choix-tech.md dev/stack.md \
  users/alice/notes.md rh/politique-rh.md direction/annonce-reorg.md; do
  check assert_client_file_exists "$directory/$path"
done
for path in users/bob/notes.md rh/confidentiel/enquete-interne.md \
  rh/grille-salaires.md direction/strategie-2027.md; do
  check assert_client_file_absent "$directory/$path"
  check assert_client_history_not_contains "$directory" "$path"
done
check assert_upstream_head_equals "$BASE_SHA"
report_verdict "alice clone and visibility" "HEAD unchanged ($BASE_SHA)"
(( failures == 0 ))
