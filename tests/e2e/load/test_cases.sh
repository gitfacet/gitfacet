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

# Details larger than a pipe buffer: a reader that stops early would end this script (pipefail).
details="$(seq -f 'line%05g' 1 20000)"
fail_reason details-test "details" "$details" 2>"$tmp_dir/details.log"
[ "$(grep -c '^      | line' "$tmp_dir/details.log")" -eq 12 ]
grep -Fxq '      | line00012' "$tmp_dir/details.log"
echo "failure detail reporting ok"

# maintenance_checks: a store exactly at an engine threshold is not settled.
WORK="$tmp_dir"
SC=settle-test
GW_CONT=unused
read -r packs loose <<<"$(python3 "$ROOT/maintenance.py" --thresholds)"
gw_logs() { echo "gateway ready"; }
docker() { printf 'main.git\t0\t0\nfacets.git\t%s\t%s\n' "$store_packs" "$store_loose"; }
settle_reason() { # settle_reason <packs> <loose>
  store_packs="$1" store_loose="$2"
  LOAD_MAINTENANCE_SETTLE_SECS=1 maintenance_checks test \
    | sed -n 's/.*maintenance_settle_end_reason_test=//p'
}
[ "$(settle_reason "$((packs - 1))" "$((loose - 1))")" = below-threshold ]
[ "$(settle_reason "$packs" 0)" = deadline ]
[ "$(settle_reason 0 "$loose")" = deadline ]
echo "maintenance settle thresholds ok"

# fsck_store: a failure while the store changes is tried again, any other one is damage.
docker() {
  case "$*" in
    *" fsck "*)
      echo attempt >>"$tmp_dir/fsck-attempts"
      [ "$(wc -l <"$tmp_dir/fsck-attempts")" -gt "$bad_attempts" ] || { echo "failed to load pack"; return 1; }
      ;;
    *)
      echo state >>"$tmp_dir/fsck-states"
      seq "$(wc -l <"$tmp_dir/fsck-states")" | head -n "$changes" | tail -n 1
      ;;
  esac
}
fsck_attempts() { # fsck_attempts <failing attempts> <times the store changes> [deadline]
  bad_attempts="$1" changes="$(($2 + 1))"
  : >"$tmp_dir/fsck-attempts"
  : >"$tmp_dir/fsck-states"
  FSCK_RETRY_SECS=0 FSCK_DEADLINE_SECS="${3:-60}" \
    fsck_store unused facets.git "$tmp_dir/fsck.log" 2>/dev/null && rc=0 || rc=$?
  echo "$rc $(wc -l <"$tmp_dir/fsck-attempts" | tr -d ' ')"
}
[ "$(fsck_attempts 0 9)" = "0 1" ]
[ "$(fsck_attempts 4 9)" = "0 5" ]
[ "$(fsck_attempts 99 0)" = "1 1" ]
[ "$(fsck_attempts 99 3)" = "1 4" ]
grep -Fxq 'failed to load pack' "$tmp_dir/fsck.log"
[ "$(fsck_attempts 99 9 0)" = "1 1" ]
grep -Fxq 'the store never stayed unchanged during a fsck attempt' "$tmp_dir/fsck.log"
echo "store verification attempts ok"

# store_state: facets.git borrows the objects of main.git, so a change there counts too.
docker() { shift 2 && "$@"; } # docker exec <container> <command...>, run here
stores="$tmp_dir/stores"
git init -q --bare "$stores/main.git"
git init -q --bare "$stores/facets.git"
echo ../../main.git/objects >"$stores/facets.git/objects/info/alternates"
state_is_new() { # state_is_new <what changed>: the state of facets.git differs from the last one
  local state
  state="$(store_state unused "$stores/facets.git")"
  [ "$state" != "$last_state" ] || { echo "store_state missed: $1"; return 1; }
  last_state="$state"
}
last_state=""
state_is_new "first state"
[ "$(store_state unused "$stores/facets.git")" = "$last_state" ]
borrowed="$(echo borrowed | git --git-dir="$stores/main.git" hash-object -w --stdin)"
state_is_new "loose object added to main.git"
echo "$borrowed" | git --git-dir="$stores/main.git" pack-objects -q "$stores/main.git/objects/pack/pack" >/dev/null
git --git-dir="$stores/main.git" prune-packed -q
state_is_new "object of main.git moved to a pack"
echo own | git --git-dir="$stores/facets.git" hash-object -w --stdin >/dev/null
state_is_new "loose object added to facets.git"
echo "store state with borrowed objects ok"
