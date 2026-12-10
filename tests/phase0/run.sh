#!/usr/bin/env bash
# Phase 0 test harness: verifies josh assumptions git-acl depends on.
# Usage: tests/phase0/run.sh            all scenarios
#        tests/phase0/run.sh 06 07      only the listed scenarios (by number)
# Env: STRICT_OBSERVATIONS=1 -> an observation mismatch also returns a non-zero exit code.
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
. "$HERE/lib/common.sh"

SCENARIOS=()
if [ $# -eq 0 ]; then
  for f in "$HERE"/scenarios/[0-9][0-9]-*.sh; do SCENARIOS+=("$f"); done
else
  for n in "$@"; do
    f="$(ls "$HERE"/scenarios/"$n"-*.sh 2>/dev/null | head -1)"
    [ -n "$f" ] || { echo "scenario not found: $n" >&2; exit 2; }
    SCENARIOS+=("$f")
  done
fi

RESULTS_FILE="$WORK/results"; : >"$RESULTS_FILE"
export RESULTS_FILE GITACL_ENV_MANAGED=1

on_exit() { env_down; cleanup_work; }
trap on_exit EXIT
trap 'exit 130' INT TERM

env_down
TIMEFORMAT='%R'
start_env=$SECONDS
env_up || { echo "Unable to start environment." >&2; exit 3; }
echo "Environment ready in $((SECONDS - start_env))s (josh-proxy $JOSH_TAG@${JOSH_DIGEST:0:19}...)"

for s in "${SCENARIOS[@]}"; do
  id="$(basename "$s" | cut -c1-2)"
  { time bash "$s" 2>&1; } 2>"$WORK/time-$id"
  rc=$?
  tail -1 "$WORK/time-$id" >"$WORK/dur-$id"
  if ! grep -q "^$id|" "$RESULTS_FILE"; then
    printf '%s|?|ERROR|scenario aborted (code %s)|-|-\n' "$id" "$rc" >>"$RESULTS_FILE"
  fi
done

echo
echo "================================ RESULTS ================================"
echo "NO  CATEGORY          RESULT       TIME   MUST HOLD   OBS.  WHAT IS VERIFIED"
fail=0; ecart=0
while IFS='|' read -r id kind status desc must o; do
  d="$(cat "$WORK/dur-$id" 2>/dev/null || echo '?')"
  printf '%-3s %-17s %-8s %8ss  %-10s  %-5s %s\n' "$id" "$kind" "$status" "$d" "$must" "$o" "$desc"
  case "$status" in FAIL|ERROR) fail=1 ;; DIFF) ecart=1 ;; esac
done <"$RESULTS_FILE"
echo "========================================================================="
echo "OK = everything matches; FAIL = a MUST HOLD property failed;"
echo "DIFF = an observation differs from its recorded value (josh behavior changed)."

code=0
[ "$fail" = 1 ] && code=1
[ "$fail" = 0 ] && [ "$ecart" = 1 ] && [ "${STRICT_OBSERVATIONS:-0}" = 1 ] && code=4
echo "Exit code: $code"
exit "$code"
