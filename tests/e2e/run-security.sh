#!/usr/bin/env bash
# Banc de sécurité (docs/security/remediation-plan.md § 8).
#
# Usage : tests/e2e/run-security.sh [ID…]      ex. tests/e2e/run-security.sh T-PUSH-01 T-JWT-11
#   KEEP=1                 garde l'infrastructure (projet Docker gitacl-security)
#   SECURITY_IMAGE=<img>   image à tester (défaut : construite par dist/assemble.sh)
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
export GITACL_CORE_PROJECT="${GITACL_E2E_PROJECT:-gitacl-security}"
export CORE_WORK="$HERE/.work/security"
rm -rf "$CORE_WORK"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"
# shellcheck disable=SC1091
. "$HERE/security/lib.sh"
for f in "$HERE"/security/[a-z]*.sh; do
  [ "$(basename "$f")" = lib.sh ] && continue
  # shellcheck disable=SC1090
  . "$f"
done

for tool in docker cargo git curl python3 openssl gzip; do
  command -v "$tool" >/dev/null || { echo "prérequis absent : $tool" >&2; exit 1; }
done

ALL_TESTS="$(for f in "$HERE"/security/[a-z]*.sh; do sed -nE "s/^sc_(T_[A-Z]+_[0-9]+)\(\).*/\1/p" "$f"; done | tr _ - | tr "\n" " ")"
# T-FUITE-05 relit tous les journaux et corps enregistrés : toujours en dernier.
ALL_TESTS="$(printf '%s' "$ALL_TESTS" | sed 's/T-FUITE-05 //') T-FUITE-05"
ids="${*:-$ALL_TESTS}"

security_down() {
  sec_stop_all
  [ -n "${IDP_PID:-}" ] && kill "$IDP_PID" 2>/dev/null
  docker rm -f gitacl-sec "${PROJECT}-josh-vanilla" >/dev/null 2>&1
  core_down
  [ -z "${KEEP:-}" ] && rm -rf "$CORE_WORK"
}
trap security_down EXIT
core_up || { echo "banc sécurité : démarrage impossible" >&2; exit 1; }

RESULTS=""
passed=0; failed=0; total=0
for ID in $ids; do
  fn="sc_${ID//-/_}"
  total=$((total + 1))
  if ! declare -F "$fn" >/dev/null; then
    echo "test inconnu : $ID" >&2; failed=$((failed + 1)); RESULTS="$RESULTS$ID FAIL inconnu"$'\n'; continue
  fi
  SC="$ID"; SC_FAILS=0
  rm -rf "$WORK/c/$SC"
  reset_depot
  started=$SECONDS
  echo "── $ID"
  "$fn"
  took=$((SECONDS - started))
  if [ "$SC_FAILS" -eq 0 ]; then
    passed=$((passed + 1)); RESULTS="$RESULTS$ID PASS ${took}s"$'\n'
  else
    failed=$((failed + 1)); RESULTS="$RESULTS$ID FAIL ${took}s ($SC_FAILS)"$'\n'
  fi
done

echo
printf '%s' "$RESULTS" | column -t
echo
echo "sécurité : $passed/$total tests OK ($CHECKS vérifications, $FAILS en échec)"
[ "$failed" -eq 0 ]
