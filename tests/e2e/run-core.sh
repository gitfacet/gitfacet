#!/usr/bin/env bash
# Core module E2E suite: all scenarios from tests/e2e/SCENARIOS.md, dual oracle (git client and
# upstream repo), without OIDC or GitHub (IDENTITY_PROVIDER=dev, local Git upstream in Docker).
#
# Usage: tests/e2e/run-core.sh [ID…]      e.g. tests/e2e/run-core.sh L05 X04
#   KEEP=1        keep josh and upstream running on exit (Docker project gitacl-core)
#   RUST_LOG=…    gateway log level (.work/core/gateway-*.log)
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"
# shellcheck disable=SC1091
. "$HERE/core/scenarios.sh"

ids="${*:-$SCENARIOS}"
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
printf '%s' "$RESULTS" | column -t
echo
echo "core: $passed/$total scenarios OK ($CHECKS checks, $FAILS failed)"
[ "$failed" -eq 0 ]
