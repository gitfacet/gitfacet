#!/usr/bin/env bash
# Core module E2E suite: all scenarios from tests/e2e/SCENARIOS.md, dual oracle (git client and
# upstream repo), without OIDC or GitHub (IDENTITY_PROVIDER=dev, local Git upstream in Docker).
#
# Usage: tests/e2e/run-core.sh [ID…]      e.g. tests/e2e/run-core.sh L05 X04
#   KEEP=1        keep facet-engine and upstream running on exit (Docker project gitacl-core)
#   RUST_LOG=…    gateway log level (.work/core/gateway-*.log)
#   E2E_CORE_JOBS=N  run the scenarios in N parallel workers (own Docker project each)
#   E2E_CORE_LOG_DIR=…  with E2E_CORE_JOBS>1, keep the workers' logs there
# shellcheck disable=SC2153,SC2329
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"
# shellcheck disable=SC1091
. "$HERE/core/scenarios.sh"

ids="${*:-$SCENARIOS}"
jobs="${E2E_CORE_JOBS:-1}"
case "$jobs" in ''|*[!0-9]*) jobs=1 ;; esac
if [ "$jobs" -gt 1 ] && [ "$(wc -w <<<"$ids" | tr -d ' ')" -gt 1 ]; then
  parallel_root="${CORE_WORK:-$E2E_DIR/.work/core}.parallel.$$"
  parallel_project="${GITACL_CORE_PROJECT:-gitacl-core}"
  mkdir -p "$parallel_root"
  logs=""
  # Keeps the workers' logs (CI: .ci-out/e2e-core, on the runner only) before the clean-up below
  # deletes them, so that a worker that died can still be read after the run.
  keep_worker_logs() {
    [ -n "${E2E_CORE_LOG_DIR:-}" ] || return 0
    mkdir -p "$E2E_CORE_LOG_DIR" && cp "$parallel_root"/worker-*.log "$E2E_CORE_LOG_DIR"/ 2>/dev/null
    return 0
  }
  # reap_worker <bucket>: what a worker killed outright (SIGKILL, out of memory) leaves behind, since
  # its own clean-up never ran: its host processes (listed in host.pids, checked by name in case
  # the PID was reused) and its Docker project.
  reap_worker() {
    local w="$parallel_root/w$1" p
    if [ -f "$w/host.pids" ]; then
      while IFS= read -r p; do
        case "$(ps -p "$p" -o command= 2>/dev/null)" in
          *git-acl-gateway*|*receive-pause.py*) kill "$p" 2>/dev/null || true ;;
        esac
      done <"$w/host.pids"
    fi
    # shellcheck disable=SC2034 # PROJECT is read by compose (core/lib.sh)
    if [ -z "${KEEP:-}" ]; then (PROJECT="${parallel_project}-w$1"; compose down -v -t 3 >/dev/null 2>&1) || true; fi
  }
  # Workers as "pid:bucket"; those already waited for (and reaped if they failed) in `done_buckets`.
  workers=""; done_buckets=" "
  # cleanup_parallel: on any exit, stop the workers not yet waited for, and reap each that did not
  # exit cleanly (killed before the interruption, or failing its own clean-up) before $parallel_root
  # and its host.pids are deleted.
  cleanup_parallel() {
    local w pid rc
    for w in $workers; do
      case "$done_buckets" in *" ${w#*:} "*) ;; *) kill -TERM "${w%%:*}" 2>/dev/null || true ;; esac
    done
    for w in $workers; do
      pid=${w%%:*}
      case "$done_buckets" in *" ${w#*:} "*) continue ;; esac
      rc=0; wait "$pid" 2>/dev/null || rc=$?
      [ "$rc" -eq 0 ] || reap_worker "${w#*:}"
    done
    keep_worker_logs
    rm -rf "$parallel_root"
  }
  # Interrupted: clean up (EXIT trap) and stop, rather than go on to a summary of stopped workers.
  trap cleanup_parallel EXIT
  trap 'exit 143' INT TERM
  i=0
  for SC in $ids; do
    bucket=$((i % jobs)); printf '%s\n' "$SC" >>"$parallel_root/bucket-$bucket"; i=$((i + 1))
  done
  expected=$i
  for bucket in $(seq 0 $((jobs - 1))); do
    bucket_file="$parallel_root/bucket-$bucket"; [ -s "$bucket_file" ] || continue
    log="$parallel_root/worker-$bucket.log"; logs="$logs $log"
    worker_ids=()
    while IFS= read -r worker_id; do
      worker_ids[${#worker_ids[@]}]="$worker_id"
    done <"$bucket_file"
    E2E_CORE_JOBS=1 GITACL_CORE_PROJECT="${parallel_project}-w${bucket}" CORE_WORK="$parallel_root/w${bucket}" \
      bash "$0" "${worker_ids[@]}" >"$log" 2>&1 &
    workers="$workers $!:$bucket"
  done
  # A worker that exits non-zero is named, with its exit code and the end of its log (otherwise
  # deleted with $parallel_root: a worker that dies before its summary leaves nothing), then reaped.
  # Workers are polled rather than waited for in order, so that one dying first is reaped at once.
  failed_workers=0
  finish_worker() { # finish_worker <pid> <bucket>
    local rc=0
    wait "$1" || rc=$?
    if [ "$rc" -ne 0 ]; then
      failed_workers=$((failed_workers + 1))
      echo
      echo "core: worker $2 ($(wc -l <"$parallel_root/bucket-$2" | tr -d ' ') scenarios: $(tr '\n' ' ' <"$parallel_root/bucket-$2" | sed 's/ $//')) exited with code $rc; last 80 lines of its log:"
      tail -n 80 "$parallel_root/worker-$2.log" | sed "s/^/  [worker $2] /"
      reap_worker "$2"
    fi
    done_buckets="$done_buckets$2 "
  }
  pending="$workers"
  while [ -n "$pending" ]; do
    still=""
    for w in $pending; do
      if kill -0 "${w%%:*}" 2>/dev/null; then still="$still $w"; else finish_worker "${w%%:*}" "${w#*:}"; fi
    done
    pending="$still"
    [ -z "$pending" ] || sleep 1
  done
  echo
  for log in $logs; do sed -nE '/^[A-Za-z0-9-]+ +(PASS|FAIL) /p' "$log"; done
  passed=0; checks=0; fails=0
  for log in $logs; do
    summary=$(grep -E '^core: ' "$log" | tail -n 1 || true)
    [ -n "$summary" ] || continue
    read -r p1 c1 f1 <<EOF
$(printf '%s' "$summary" | sed -E 's/^core: ([0-9]+)\/[0-9]+ scenarios OK \(([0-9]+) checks, ([0-9]+) failed\)$/\1 \2 \3/')
EOF
    passed=$((passed + ${p1:-0})); checks=$((checks + ${c1:-0})); fails=$((fails + ${f1:-0}))
  done
  # Scenarios with neither a PASS nor a FAIL line: their worker died before its results table.
  missing=""
  for SC in $ids; do
    # shellcheck disable=SC2086 # the list of logs, split on purpose
    grep -qE "^$SC +(PASS|FAIL) " $logs 2>/dev/null || missing="$missing $SC"
  done
  echo
  if [ "$failed_workers" -eq 0 ] && [ "$fails" -eq 0 ] && [ -z "$missing" ] && [ "$passed" -eq "$expected" ]; then
    echo "core: $passed/$expected scenarios OK ($checks checks, $fails failed)"
    exit 0
  fi
  echo "core: $passed/$expected scenarios passed ($checks checks, $fails failed, $failed_workers failed worker(s))"
  if [ -n "$missing" ]; then
    echo "core: $(wc -w <<<"$missing" | tr -d ' ') scenario(s) without result:$missing"
  fi
  exit 1
fi
trap core_down EXIT
core_up || { echo "core suite: startup failed" >&2; exit 1; }

RESULTS=""
passed=0; failed=0; total=0
for SC in $ids; do
  if ! declare -F "sc_$SC" >/dev/null; then
    echo "unknown scenario: $SC" >&2; failed=$((failed + 1)); total=$((total + 1)); continue
  fi
  total=$((total + 1))
  SC_FAILS=0
  rm -rf "$WORK/c/$SC"
  reset_depot
  started=$SECONDS
  echo "── $SC"
  "sc_$SC"
  took=$((SECONDS - started))
  if [ "$SC_FAILS" -eq 0 ]; then
    passed=$((passed + 1)); RESULTS="$RESULTS$SC PASS ${took}s"$'\n'
  else
    failed=$((failed + 1)); RESULTS="$RESULTS$SC FAIL ${took}s ($SC_FAILS)"$'\n'
  fi
done

echo
if command -v column >/dev/null 2>&1; then column -t <<<"$RESULTS"; else printf '%s' "$RESULTS"; fi
echo
echo "core: $passed/$total scenarios OK ($CHECKS checks, $FAILS failed)"
[ "$failed" -eq 0 ]
