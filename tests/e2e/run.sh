#!/usr/bin/env bash
# End-to-end suite: git client -> Rust gateway from server/ -> hardened FacetEngine -> upstream.
# Usage: tests/e2e/run.sh            all scenarios
#        tests/e2e/run.sh 04 08      only the specified scenarios (by number)
# Variable: STRICT_OBSERVATIONS=1 -> an observation mismatch also returns a non-zero exit code.
# Exit code: 0 if all MUST HOLD properties pass (SPEC GAPS are counted separately and do not fail),
# 1 otherwise, 3 if the environment fails to start.
set -u -o pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
case "${1:-}" in
  up|reset|inspect|proxy-test|self-test|down)
    exec bash "$HERE/lib/proxy_cli.sh" "$@"
    ;;
esac
. "$HERE/lib/e2e.sh"

SCENARIOS=()
if [ $# -eq 0 ]; then
  # Work-in-progress scenarios, run only when explicitly named (see README): 13 (needs OIDC identity).
  for f in "$HERE"/scenarios/[0-9][0-9]-*.sh; do
    case "$(basename "$f")" in 13-*) continue ;; esac
    SCENARIOS+=("$f")
  done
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
echo "Environment ready in $((SECONDS - start_env))s (FacetEngine $RUST_TAG, gateway built from server/ with rust:$RUST_TAG)"

for s in "${SCENARIOS[@]}"; do
  id="$(basename "$s" | cut -c1-2)"
  { time bash "$s" 2>&1; } 2>"$WORK/time-$id"
  rc=$?
  tail -1 "$WORK/time-$id" >"$WORK/dur-$id"
  if ! grep -q "^$id|" "$RESULTS_FILE"; then
    printf '%s|?|ERROR|scenario aborted (code %s)|-|-|-\n' "$id" "$rc" >>"$RESULTS_FILE"
  fi
done

echo
echo "====================================== RESULTS ======================================"
echo "NO  CATEGORY          RESULT       TIME   MUST HOLD   OBS.  GAPS    WHAT IS VERIFIED"
fail=0; ecart_obs=0; ecarts=0
while IFS='|' read -r id kind status desc must o e; do
  d="$(cat "$WORK/dur-$id" 2>/dev/null || echo '?')"
  printf '%-3s %-17s %-10s %6ss  %-10s  %-5s %-7s %s\n' "$id" "$kind" "$status" "$d" "$must" "$o" "$e" "$desc"
  case "$status" in FAIL|ERROR) fail=1 ;; OBS-GAP) ecart_obs=1 ;; esac
  case "$e" in ''|*[!0-9]*) ;; *) ecarts=$((ecarts + e)) ;; esac
done <"$RESULTS_FILE"
echo "====================================================================================="
echo "OK = everything matches; FAIL = a MUST HOLD property failed;"
echo "OBS-GAP = an observation differs from the recorded value;"
echo "GAPS = differences vs. MVP specification (openspec/), recorded and never hidden: $ecarts total."

code=0
[ "$fail" = 1 ] && code=1
[ "$fail" = 0 ] && [ "$ecart_obs" = 1 ] && [ "${STRICT_OBSERVATIONS:-0}" = 1 ] && code=4
echo "Exit code: $code"
exit "$code"
