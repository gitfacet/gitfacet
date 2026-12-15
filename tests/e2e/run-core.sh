#!/usr/bin/env bash
# Core module E2E suite: all scenarios from tests/e2e/SCENARIOS.md, dual oracle (git client and
# upstream repo), without OIDC or GitHub (IDENTITY_PROVIDER=dev, local Git upstream in Docker).
#
# Usage: tests/e2e/run-core.sh [ID…]      e.g. tests/e2e/run-core.sh L05 X04
#   KEEP=1        keep josh and upstream running on exit (Docker project gitacl-core)
#   RUST_LOG=…    gateway log level (.work/core/gateway-*.log)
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
  pids=""; logs=""
  cleanup_parallel() {
    local pid
    for pid in $pids; do kill -TERM "$pid" 2>/dev/null || true; done
    for pid in $pids; do wait "$pid" 2>/dev/null || true; done
    rm -rf "$parallel_root"
  }
  trap cleanup_parallel EXIT INT TERM
  i=0
  for SC in $ids; do
    bucket=$((i % jobs)); printf '%s\n' "$SC" >>"$parallel_root/bucket-$bucket"; i=$((i + 1))
  done
  for bucket in $(seq 0 $((jobs - 1))); do
    bucket_file="$parallel_root/bucket-$bucket"; [ -s "$bucket_file" ] || continue
    log="$parallel_root/worker-$bucket.log"; logs="$logs $log"
    worker_ids=()
    while IFS= read -r worker_id; do
      worker_ids[${#worker_ids[@]}]="$worker_id"
    done <"$bucket_file"
    E2E_CORE_JOBS=1 GITACL_CORE_PROJECT="${parallel_project}-w${bucket}" CORE_WORK="$parallel_root/w${bucket}" \
      bash "$0" "${worker_ids[@]}" >"$log" 2>&1 &
    pids="$pids $!"
  done
  failed_workers=0
  for pid in $pids; do wait "$pid" || failed_workers=$((failed_workers + 1)); done
  echo
  for log in $logs; do sed -nE '/^[A-Za-z0-9-]+ +(PASS|FAIL) /p' "$log"; done
  passed=0; total=0; checks=0; fails=0
  for log in $logs; do
    summary=$(grep -E '^core: ' "$log" | tail -n 1 || true)
    [ -n "$summary" ] || continue
    read -r p1 t1 c1 f1 <<EOF
$(printf '%s' "$summary" | sed -E 's/^core: ([0-9]+)\/([0-9]+) scenarios OK \(([0-9]+) checks, ([0-9]+) failed\)$/\1 \2 \3 \4/')
EOF
    passed=$((passed + ${p1:-0})); total=$((total + ${t1:-0})); checks=$((checks + ${c1:-0})); fails=$((fails + ${f1:-0}))
  done
  echo; echo "core: $passed/$total scenarios OK ($checks checks, $fails failed)"
  if [ "$failed_workers" -ne 0 ] || [ "$fails" -ne 0 ]; then exit 1; fi
  exit 0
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
