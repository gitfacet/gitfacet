#!/usr/bin/env bash
# Load and robustness suite: reproduces the defects found by the stress test of Dec 11, 2026
# (scenarios A..I) and locks in what held (J..N). Scenarios: tests/e2e/load/cases.sh.
#
# Each scenario runs against the distributable image (dist/, production entrypoint) on a fresh
# container, in front of a local Git upstream behind an instrumented relay (latency, counters,
# write faults). A scenario reports failure reasons (stable tokens). Outcomes:
#   PASS   no failure reason
#   XFAIL  listed in load/known-failures.tsv and failed only for its listed reasons (green)
#   XPASS  listed but passed: the defect is fixed, remove the line (red)
#   FAIL   unlisted failure, or a listed scenario failing for another reason (red)
#
# Usage: tests/e2e/run-load.sh [scenario…]          (default: every scenario of the profile)
#   LOAD_PROFILE=small|large   dataset and budgets (default small: every pull request)
#   LOAD_IMAGE=...             already built image (otherwise dist/assemble.sh + docker build)
#   KEEP=1                     keep containers and upstream on exit
set -u -o pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/load/lib.sh"
# shellcheck disable=SC1091
. "$HERE/load/cases.sh"

SMALL="A1 B1 C1 D1 E1 E2 E3 E4 E5 R2 R-RIGHTS Q1 Q2 F1 F2 G1 H1 J1 K1 L1 M1 N1 V1"
LARGE="$SMALL I1"
CAMPAIGN_SCENARIOS="P1"
if [ "$#" -gt 0 ]; then
  SCENARIOS="$*"
elif [ -n "${LOAD_SCENARIOS:-}" ]; then
  SCENARIOS="$LOAD_SCENARIOS"
elif [ "$PROFILE" = large ]; then
  SCENARIOS="$LARGE"
else
  SCENARIOS="$SMALL"
fi
if [ "${LOAD_CAMPAIGN:-0}" = 1 ]; then
  case " $SCENARIOS " in
    *" $CAMPAIGN_SCENARIOS "*) ;;
    *) SCENARIOS="${SCENARIOS} ${CAMPAIGN_SCENARIOS}" ;;
  esac
fi
KNOWN="$LOAD_DIR/known-failures.tsv"

trap load_down EXIT
mkdir -p "$WORK"
: >"$WORK/measures.tsv"

# --- Image ---
IMAGE="${LOAD_IMAGE:-}"
if [ -z "$IMAGE" ]; then
  IMAGE=git-acl-dist:load
  echo "Building ${IMAGE}…"
  rm -rf "$WORK/dist"
  "$REPO_ROOT/dist/assemble.sh" "$WORK/dist" >"$WORK/assemble.log" 2>&1 \
    || { tail -20 "$WORK/assemble.log" >&2; exit 1; }
  docker build -q -t "$IMAGE" "$WORK/dist" >"$WORK/build.log" 2>&1 \
    || { tail -20 "$WORK/build.log" >&2; exit 1; }
fi

load_up || exit 1
echo "Profile $PROFILE: $GEN_FOLDERS folders + $GEN_BULK_FOLDERS bulk, $GEN_TOTAL_FILES files," \
  "bundle $((GEN_BUNDLE_BYTES >> 20)) MiB; upstream latency ${GITHUB_LATENCY_MS} ms; image $IMAGE"

# known_reasons <scenario>: allowed reasons (space separated) if listed, empty otherwise.
known_reasons() { awk -F'\t' -v s="$1" '$1 == s {gsub(",", " ", $2); print $2}' "$KNOWN"; }
known_issue() { awk -F'\t' -v s="$1" '$1 == s {print $3}' "$KNOWN"; }

RESULTS=""
BAD=0
T_ALL="$(now)"
for SC in $SCENARIOS; do
  case "$SC" in
    5.9b) fn=ld_Q1 ;;
    5.10) fn=ld_Q2 ;;
    *) fn="ld_${SC//-/_}" ;;
  esac
  if ! declare -F "$fn" >/dev/null; then echo "unknown scenario: $SC" >&2; exit 2; fi
  echo "== $SC"
  t0="$(now)"
  REASONS=""
  "$fn"
  gw_stop
  secs="$(since "$t0")"
  allowed="$(known_reasons "$SC")"
  unexpected=""
  for r in $REASONS; do
    case " $allowed " in *" $r "*) ;; *) unexpected="${unexpected:+$unexpected }$r" ;; esac
  done
  if [ -z "$REASONS" ] && [ -z "$allowed" ]; then
    outcome=PASS
  elif [ -z "$REASONS" ]; then
    outcome=XPASS; BAD=$((BAD + 1))
    echo "    XPASS: $SC is listed in load/known-failures.tsv ($(known_issue "$SC")) but passed:" \
      "the defect looks fixed, remove its line" >&2
  elif [ -z "$allowed" ] || [ -n "$unexpected" ]; then
    outcome=FAIL; BAD=$((BAD + 1))
    [ -n "$allowed" ] && echo "    unexpected reason(s) for $SC: $unexpected (expected: $allowed)" >&2
  else
    outcome=XFAIL
  fi
  echo "   -> $outcome ($secs s)${REASONS:+ reasons: $REASONS}"
  RESULTS="$RESULTS$SC	$outcome	${REASONS:--}	$secs	$(known_issue "$SC")
"
done

{
  echo "| Scenario | Outcome | Reasons | Seconds | Issue |"
  echo "|---|---|---|---|---|"
  printf '%s' "$RESULTS" | awk -F'\t' 'NF {printf "| %s | %s | %s | %s | %s |\n", $1, $2, $3, $4, $5}'
} >"$WORK/results.md"
echo
echo "Load suite ($PROFILE, $(since "$T_ALL") s):"
printf '%s' "$RESULTS" | awk -F'\t' 'NF {printf "  %-4s %-6s %6ss  %s\n", $1, $2, $4, $3}'
echo "Measures: $WORK/measures.tsv; summary: $WORK/results.md"
[ -n "${GITHUB_STEP_SUMMARY:-}" ] && { echo "### Load suite ($PROFILE)"; echo; cat "$WORK/results.md"; } >>"$GITHUB_STEP_SUMMARY"
if [ "$BAD" -gt 0 ]; then
  echo "load suite: $BAD scenario(s) FAIL or XPASS" >&2
  exit 1
fi
echo "load suite: OK (PASS or expected failures only)"
