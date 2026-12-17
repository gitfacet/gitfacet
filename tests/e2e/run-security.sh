#!/usr/bin/env bash
# Security test suite (docs/security/remediation-plan.md § 8).
#
# Usage: tests/e2e/run-security.sh [ID…]      e.g. tests/e2e/run-security.sh T-PUSH-01 T-JWT-11
#   KEEP=1                 keep infrastructure running (Docker project gitacl-security)
#   SECURITY_IMAGE=<img>   image to test (default: built via dist/assemble.sh)
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
export GITACL_CORE_PROJECT="${GITACL_E2E_PROJECT:-gitacl-security}"
export CORE_WORK="${SECURITY_WORK:-$HERE/.work/security}"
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
# Security shards run concurrently, so replace the legacy fixed helper container name with a
# project-scoped name after loading the shared helper (the helper itself remains unchanged).
CONT="${PROJECT}-sec"

for tool in docker cargo git curl python3 openssl gzip; do
  command -v "$tool" >/dev/null || { echo "missing prerequisite: $tool" >&2; exit 1; }
done

ALL_TESTS="$(for f in "$HERE"/security/[a-z]*.sh; do sed -nE "s/^sc_(T_[A-Z]+_[0-9]+)\(\).*/\1/p" "$f"; done | tr _ - | tr "\n" " ")"
# T-FUITE-05 scans all recorded logs and response bodies: always runs last.
ALL_TESTS="$(printf '%s' "$ALL_TESTS" | sed 's/T-FUITE-05 //') T-FUITE-05"
part=""
if [ "${1:-}" = --part ]; then
  if [ "$#" -lt 2 ] || [ -z "${2:-}" ]; then
    echo "usage error: --part requires 1 or 2" >&2
    exit 2
  fi
  part="$2"
  case "$part" in
    1|2) ;;
    *) echo "usage error: --part must be 1 or 2 (got $part)" >&2; exit 2 ;;
  esac
  shift 2
fi
if [ -n "$part" ] && [ -z "${*:-}" ]; then
  base_tests="$(printf '%s' "$ALL_TESTS" | sed 's/ T-FUITE-05$//')"
  read -ra base_array <<<"$base_tests"
  midpoint=$(((${#base_array[@]} + 1) / 2))
  ids=""
  for i in "${!base_array[@]}"; do
    if { [ "$part" = 1 ] && [ "$i" -lt "$midpoint" ]; } ||
       { [ "$part" = 2 ] && [ "$i" -ge "$midpoint" ]; }; then
      ids="$ids ${base_array[$i]}"
    fi
  done
  ids="${ids# } T-FUITE-05"
else
  ids="${*:-$ALL_TESTS}"
fi

security_down() {
  sec_stop_all
  [ -n "${IDP_PID:-}" ] && kill "$IDP_PID" 2>/dev/null
  docker rm -f "$CONT" "${PROJECT}-passerelle-native" >/dev/null 2>&1
  core_down
  [ -z "${KEEP:-}" ] && rm -rf "$CORE_WORK"
}
trap security_down EXIT
core_up || { echo "security suite: startup failed" >&2; exit 1; }

RESULTS=""
passed=0; failed=0; total=0
for ID in $ids; do
  fn="sc_${ID//-/_}"
  total=$((total + 1))
  if ! declare -F "$fn" >/dev/null; then
    echo "unknown test: $ID" >&2; failed=$((failed + 1)); RESULTS="$RESULTS$ID FAIL unknown"$'\n'; continue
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
if command -v column >/dev/null 2>&1; then column -t <<<"$RESULTS"; else printf '%s' "$RESULTS"; fi
echo
echo "security: $passed/$total tests OK ($CHECKS checks, $FAILS failed)"
[ "$failed" -eq 0 ]
