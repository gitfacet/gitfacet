#!/usr/bin/env bash
# Banc E2E du module core : tous les scénarios de tests/e2e/SCENARIOS.md, double oracle (client
# git et dépôt amont), sans OIDC ni GitHub (IDENTITY_PROVIDER=dev, amont Git local en Docker).
#
# Usage : tests/e2e/run-core.sh [ID…]      ex. tests/e2e/run-core.sh L05 X04
#   KEEP=1        garde josh et l'amont démarrés à la fin (projet Docker gitacl-core)
#   RUST_LOG=…    niveau du journal des passerelles (.work/core/gateway-*.log)
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"
# shellcheck disable=SC1091
. "$HERE/core/scenarios.sh"

ids="${*:-$SCENARIOS}"
trap core_down EXIT
core_up || { echo "banc core : démarrage impossible" >&2; exit 1; }

RESULTS=""
passed=0; failed=0; total=0
for SC in $ids; do
  if ! declare -F "sc_$SC" >/dev/null; then
    echo "scénario inconnu : $SC" >&2; failed=$((failed + 1)); total=$((total + 1)); continue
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
echo "core : $passed/$total scénarios OK ($CHECKS vérifications, $FAILS en échec)"
[ "$failed" -eq 0 ]
