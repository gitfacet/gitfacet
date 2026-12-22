#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
SERVER="$ROOT/server"
TARGET="${CARGO_TARGET_DIR:-$ROOT/formal/rust/target-kani}"
export CARGO_TARGET_DIR="$TARGET"
if [[ "${1:-}" == "--clean" ]]; then
  rm -rf "$TARGET"
elif [[ $# -ne 0 ]]; then
  echo "usage: $0 [--clean]" >&2
  exit 2
fi
mkdir -p "$TARGET" "$ROOT/.kani-results"
RESULTS="$ROOT/.kani-results"

# Frozen proof inventory. Any source proof added or removed must update this table deliberately.
declare -A PACKAGE=(
  [kani_compile_check_rejects_unsafe_chars_and_dot_segments]=acl
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=acl
  [kani_period_start_revocation_and_invalid_head_fail_closed]=acl
  [kani_cell_of_returns_deepest_present_ancestor_or_none]=acl
  [kani_side_branch_rejects_policy_paths]=acl
  [kani_touches_hidden_protects_hidden_paths]=acl
  [kani_cap_never_allows_service_admin]=acl
  [kani_apply_inherit_false_severs_previous_role]=acl
  [kani_service_never_admin_in_scope_or_path]=acl
  [kani_replay_check_path_validation_rejects_escape]=gitacl-core
  [kani_cache_key_injective_across_tenants_and_repos]=gitacl-core
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=gitfacet-engine
  [kani_freshness_never_serves_when_fenced_or_mismatched]=gitfacet-engine
  [kani_fanout_and_lower_oid_algebraic]=gitfacet-engine
)
# Heavy harnesses are serialized on ubuntu-latest (4 vCPU, 16 GiB RAM). The order is descending
# measured memory from the last run, with conservative defaults for a cold runner.
declare -A HEAVY=(
  [kani_apply_inherit_false_severs_previous_role]=1
  [kani_service_never_admin_in_scope_or_path]=1
  [kani_touches_hidden_protects_hidden_paths]=1
  [kani_freshness_never_serves_when_fenced_or_mismatched]=1
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=1
  [kani_replay_check_path_validation_rejects_escape]=1
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=1
  [kani_fanout_and_lower_oid_algebraic]=1
)

mapfile -t discovered < <(grep -RhoE 'fn kani_[A-Za-z0-9_]+' "$SERVER/crates" --include='*.rs' | awk '{print $2}' | sort -u)
mapfile -t expected < <(printf '%s\n' "${!PACKAGE[@]}" | sort -u)
if [[ "${#discovered[@]}" -ne "${#expected[@]}" ]] || ! diff -u <(printf '%s\n' "${discovered[@]}") <(printf '%s\n' "${expected[@]}"); then
  echo "Kani harness inventory differs from the frozen list" >&2
  exit 1
fi

run_one() {
  local harness=$1 package=${PACKAGE[$1]} log="$RESULTS/$1.log" time_file="$RESULTS/$1.time" start end rc=0
  start=$(date +%s%N)
  set +e
  local harness_target="$TARGET/$package"
  mkdir -p "$harness_target"
  /usr/bin/time -v -o "$time_file" \
    env CARGO_TARGET_DIR="$harness_target" cargo --locked kani --manifest-path "$SERVER/Cargo.toml" -p "$package" \
      --harness "$harness" --jobs 4 --output-format terse >"$log" 2>&1
  rc=$?
  set -e
  end=$(date +%s%N)
  local elapsed=$(( (end-start)/1000000 )) rss
  rss=$(awk -F: '/Maximum resident set size/ {gsub(/^[ \t]+/,"",$2); print $2; exit}' "$time_file")
  if grep -Eiq 'cover[^\n]*(not[[:space:]]+satisfied|unreachable|uncovered|failed)' "$log"; then rc=1; fi
  if ! grep -Eiq 'VERIFICATION.*SUCCESSFUL|verification successful|proof harness.*succeeded' "$log"; then rc=1; fi
  printf '%s\t%s\t%s\t%s\n' "$harness" "$rc" "$elapsed" "${rss:-unknown}" >"$RESULTS/$1.result"
  return "$rc"
}

run_group() {
  local harnesses=("$@") pids=() h rc=0
  for h in "${harnesses[@]}"; do
    run_one "$h" & pids+=("$!")
  done
  for p in "${pids[@]}"; do wait "$p" || rc=1; done
  return "$rc"
}

light=()
heavy=()
for h in "${expected[@]}"; do
  if [[ ${HEAVY[$h]:-0} == 1 ]]; then heavy+=("$h"); else light+=("$h"); fi
done
# Kani mutates package-local build metadata, so proofs sharing a package are serialized.
# Different packages still run in parallel. Heavy proofs never overlap each other.
run_serial() {
  local rc=0 h
  for h in "$@"; do run_one "$h" || rc=1; done
  return "$rc"
}
light_acl=() light_core=() light_engine=()
for h in "${light[@]}"; do
  case "${PACKAGE[$h]}" in
    acl) light_acl+=("$h") ;;
    gitacl-core) light_core+=("$h") ;;
    gitfacet-engine) light_engine+=("$h") ;;
  esac
done
pids=()
if ((${#light_acl[@]})); then run_serial "${light_acl[@]}" & pids+=("$!"); fi
if ((${#light_core[@]})); then run_serial "${light_core[@]}" & pids+=("$!"); fi
if ((${#light_engine[@]})); then run_serial "${light_engine[@]}" & pids+=("$!"); fi
failed=${failed:-0}
for p in "${pids[@]}"; do wait "$p" || failed=1; done
for h in "${heavy[@]}"; do run_one "$h" || failed=1; done

printf '\nKani harness results\n'
printf 'harness\tresult\ttime_ms\tpeak_rss_kb\n'
for h in "${expected[@]}"; do cat "$RESULTS/$h.result"; done
if (( failed != 0 )); then
  echo "Kani verification failed" >&2
  exit 1
fi
