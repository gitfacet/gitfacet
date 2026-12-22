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
mkdir -p "$TARGET"
RESULTS="$TARGET/results"
rm -rf "$RESULTS"
mkdir -p "$RESULTS"
KANI_MEMORY_LIMIT_KB="${KANI_MEMORY_LIMIT_KB:-12582912}"

# Frozen proof inventory. Any source proof added or removed must update this table deliberately.
declare -A PACKAGE=(
  [kani_compile_check_rejects_unsafe_chars_and_dot_segments]=acl
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=acl
  [kani_period_start_revocation_and_invalid_head_fail_closed]=acl
  [kani_cell_of_returns_deepest_present_ancestor_or_none]=acl
  [kani_side_branch_rejects_policy_paths]=acl
  [kani_touches_hidden_protects_hidden_paths]=acl
  [kani_touches_hidden_sec_child]=acl
  [kani_touches_hidden_unrelated_prefix]=acl
  [kani_touches_hidden_nested_exact]=acl
  [kani_touches_hidden_nested_child]=acl
  [kani_touches_hidden_nested_parent]=acl
  [kani_touches_hidden_nested_unrelated]=acl
  [kani_touches_hidden_empty_set]=acl
  [kani_touches_hidden_interleaved]=acl
  [kani_descendant_bounds_match_slash_prefix]=acl
  [kani_cap_never_allows_service_admin]=acl
  [kani_apply_inherit_false_severs_previous_role]=acl
  [kani_service_never_admin_in_scope_or_path]=acl
  [kani_replay_check_path_validation_rejects_escape]=gitacl-core
  [kani_cache_key_injective_across_tenants_and_repos]=gitacl-core
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=gitfacet-engine
  [kani_freshness_never_serves_when_fenced_or_mismatched]=gitfacet-engine
  [kani_fanout_and_lower_oid_algebraic]=gitfacet-engine
  [kani_fanout_hex_split_at]=gitfacet-engine
)
# Heavy harnesses are serialized on ubuntu-latest (4 vCPU, 16 GiB RAM). Each process is capped at
# 12 GiB so a pathological proof fails explicitly instead of exhausting the shared runner.
declare -A COVERS=(
  [kani_compile_check_rejects_unsafe_chars_and_dot_segments]=2
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=3
  [kani_period_start_revocation_and_invalid_head_fail_closed]=2
  [kani_cell_of_returns_deepest_present_ancestor_or_none]=2
  [kani_side_branch_rejects_policy_paths]=2
  [kani_touches_hidden_protects_hidden_paths]=0
  [kani_touches_hidden_sec_child]=0
  [kani_touches_hidden_unrelated_prefix]=0
  [kani_touches_hidden_nested_exact]=0
  [kani_touches_hidden_nested_child]=0
  [kani_touches_hidden_nested_parent]=0
  [kani_touches_hidden_nested_unrelated]=0
  [kani_touches_hidden_empty_set]=0
  [kani_touches_hidden_interleaved]=0
  [kani_descendant_bounds_match_slash_prefix]=2
  [kani_cap_never_allows_service_admin]=1
  [kani_apply_inherit_false_severs_previous_role]=1
  [kani_service_never_admin_in_scope_or_path]=1
  [kani_replay_check_path_validation_rejects_escape]=2
  [kani_cache_key_injective_across_tenants_and_repos]=2
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=2
  [kani_freshness_never_serves_when_fenced_or_mismatched]=1
  [kani_fanout_and_lower_oid_algebraic]=2
  [kani_fanout_hex_split_at]=0
)

declare -A HEAVY=(
  [kani_apply_inherit_false_severs_previous_role]=1
  [kani_service_never_admin_in_scope_or_path]=1
  [kani_touches_hidden_protects_hidden_paths]=1
  [kani_touches_hidden_sec_child]=1
  [kani_touches_hidden_unrelated_prefix]=1
  [kani_touches_hidden_nested_exact]=1
  [kani_touches_hidden_nested_child]=1
  [kani_touches_hidden_nested_parent]=1
  [kani_touches_hidden_nested_unrelated]=1
  [kani_touches_hidden_empty_set]=1
  [kani_touches_hidden_interleaved]=1
  [kani_descendant_bounds_match_slash_prefix]=1
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=1
  [kani_freshness_never_serves_when_fenced_or_mismatched]=1
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=1
  [kani_replay_check_path_validation_rejects_escape]=1
  [kani_fanout_and_lower_oid_algebraic]=1
)

mapfile -t discovered < <(grep -RhoE 'fn kani_[A-Za-z0-9_]+' "$SERVER/crates" --include='*.rs' | awk '{print $2}' | sort -u)
mapfile -t expected < <(printf '%s\n' "${!PACKAGE[@]}" | sort -u)
proof_count=$(grep -RhcE '^[[:space:]]*#\[kani::proof\]' "$SERVER/crates" --include='*.rs' | awk '{sum += $1} END {print sum + 0}')
if [[ "${#discovered[@]}" -ne "${#expected[@]}" || "$proof_count" -ne "${#expected[@]}" ]] || ! diff -u <(printf '%s\n' "${discovered[@]}") <(printf '%s\n' "${expected[@]}"); then
  echo "Kani harness inventory differs from the frozen list" >&2
  exit 1
fi

run_one() {
  local harness=$1 package=${PACKAGE[$1]} log="$RESULTS/$1.log" time_file="$RESULTS/$1.time" start end rc=0
  start=$(date +%s%N)
  local harness_target="$TARGET/$package"
  mkdir -p "$harness_target"
  echo "BEGIN $harness"
  set +e
  runner=(timeout --signal=TERM --kill-after=20s "${KANI_TIMEOUT_SECONDS:-300}s")
  if command -v prlimit >/dev/null 2>&1; then
    runner=(prlimit "--as=$((KANI_MEMORY_LIMIT_KB * 1024))" -- "${runner[@]}")
  fi
  "${runner[@]}" \
    /usr/bin/time -v -o "$time_file" \
    env CARGO_TARGET_DIR="$harness_target" cargo --locked kani --manifest-path "$SERVER/Cargo.toml" -p "$package" \
      --harness "$harness" --jobs 4 --output-format terse 2>&1 | tee "$log"
  rc=${PIPESTATUS[0]}
  set -e
  end=$(date +%s%N)
  local elapsed=$(( (end-start)/1000000 )) rss covers actual expected
  rss=$(awk -F: '/Maximum resident set size/ {gsub(/^[ \t]+/,"",$2); print $2; exit}' "$time_file" 2>/dev/null || true)
  covers=$(grep -Eo '\*\* [0-9]+ of [0-9]+ cover properties satisfied' "$log" | tail -1 || true)
  actual=$(sed -nE 's/\*\* ([0-9]+) of ([0-9]+) cover properties satisfied/\1/p' <<<"$covers")
  expected=$(sed -nE 's/\*\* ([0-9]+) of ([0-9]+) cover properties satisfied/\2/p' <<<"$covers")
  if [[ -z "$covers" && "${COVERS[$harness]}" == 0 ]]; then
    actual=0
    expected=0
  elif [[ -z "$covers" || "$actual" != "${COVERS[$harness]}" || "$expected" != "${COVERS[$harness]}" ]]; then
    rc=1
  fi
  if ! grep -Eiq 'VERIFICATION.*SUCCESSFUL|verification successful|proof harness.*succeeded' "$log"; then rc=1; fi
  local status_note=""
  if grep -Eiq 'out of memory|memory exhausted|solver ran out of memory|cannot allocate memory|bad_alloc' "$log"; then
    status_note="memory_exceeded"
    rc=1
  elif [[ -n "$rss" ]] && (( rss >= KANI_MEMORY_LIMIT_KB )); then
    status_note="memory_exceeded"
    rc=1
  elif [[ "$rc" -eq 137 || "$rc" -eq 139 ]]; then
    status_note="memory_exceeded"
    rc=1
  elif [[ "$rc" -eq 124 ]] || grep -Eiq 'timed out|timeout' "$log"; then
    status_note="timeout"
    rc=1
  fi
  printf '%s\t%s\t%s\t%s\t%s/%s\t%s\n' "$harness" "$rc" "$elapsed" "${rss:-unknown}" "${actual:-0}" "${expected:-0}" "${status_note:-ok}" >"$RESULTS/$1.result"
  echo "END $harness result=$rc time_ms=$elapsed peak_rss_kb=${rss:-unknown} covers=${actual:-0}/${expected:-0} status=${status_note:-ok}"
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
failed=0
for p in "${pids[@]}"; do wait "$p" || failed=1; done
for h in "${heavy[@]}"; do run_one "$h" || failed=1; done

printf '\nKani harness results\n'
printf 'harness\tresult\ttime_ms\tpeak_rss_kb\tcovers\n'
for h in "${expected[@]}"; do
  if [[ -f "$RESULTS/$h.result" ]]; then
    cat "$RESULTS/$h.result"
  else
    printf '%s\t1\tabsent\tabsent\t0/%s\n' "$h" "${COVERS[$h]}"
    failed=1
  fi
done
if (( failed != 0 )); then
  echo "Kani verification failed" >&2
  exit 1
fi
