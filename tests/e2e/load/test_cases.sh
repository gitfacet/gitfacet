#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=cases.sh
source "$ROOT/cases.sh"
# shellcheck source=lib.sh
source "$ROOT/lib.sh"

note() { :; }

main_reason_503=0
main_reason_queue=0
main_reason_stale=0
main_reason_create=0
main_reason_policy=0
main_reason_update=0
main_reason_unclassified=0
feature_reason_503=0
feature_reason_queue=0
feature_reason_stale=0
feature_reason_create=0
feature_reason_policy=0
feature_reason_update=0
feature_reason_unclassified=0
race_reason_create=0
race_reason_stale=0
race_reason_503=0
race_reason_queue=0
race_reason_unclassified=0

tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT

printf 'HTTP/1.1 503 Service Unavailable\n' >"$tmp_dir/http.out"
printf 'git-acl: too many pushes queued\n' >"$tmp_dir/queue.out"
printf 'fatal: fetch first\n' >"$tmp_dir/stale.out"
printf 'cannot create branch from the supplied source\n' >"$tmp_dir/create.out"
printf 'policy files can only be changed by an administrator\n' >"$tmp_dir/policy.out"
printf 'cannot update branch\n' >"$tmp_dir/update.out"
printf 'unexpected gateway response\n' >"$tmp_dir/unknown.out"

p1_refusal_reason main "$tmp_dir/http"
p1_refusal_reason main "$tmp_dir/queue"
p1_refusal_reason main "$tmp_dir/stale"
p1_refusal_reason main "$tmp_dir/create"
p1_refusal_reason main "$tmp_dir/policy"
p1_refusal_reason main "$tmp_dir/update"
p1_refusal_reason main "$tmp_dir/unknown"

[ "$main_reason_503" -eq 1 ]
[ "$main_reason_queue" -eq 1 ]
[ "$main_reason_stale" -eq 1 ]
[ "$main_reason_create" -eq 1 ]
[ "$main_reason_policy" -eq 1 ]
[ "$main_reason_update" -eq 1 ]
[ "$main_reason_unclassified" -eq 1 ]

echo "refusal classification ok"

identities="$(printf 'u%02d\n' $(seq 1 20) | sed -n '1,12p')"
[ "$(printf '%s\n' "$identities" | wc -l | tr -d ' ')" -eq 12 ]
details="$(printf 'line%02d\n' $(seq 1 12))"
failure_output="$(fail_reason details-test "details" "$details" 2>&1)"
printf '%s\n' "$failure_output" | grep -Fxq '      | line12'
echo "identity and failure detail reporting ok"
