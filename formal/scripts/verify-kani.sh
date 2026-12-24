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
CARGO_BIN="${CARGO_BIN:-cargo}"
TIME_BIN="${TIME_BIN:-/usr/bin/time}"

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
  [kani_descendant_bounds_match_slash_prefix]=acl
  [kani_workflow_short_path_accepts_only_the_root]=acl
  [kani_log_view_fails_closed_without_rights]=acl
  [kani_symlink_target_normalization_is_canonical]=acl
  [kani_symlink_target_stays_in_repository]=acl
  [kani_symlink_chain_is_bounded_and_acyclic]=acl
  [kani_replay_check_path_validation_rejects_escape]=gitacl-core
  [kani_cache_key_injective_across_tenants_and_repos]=gitacl-core
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=gitfacet-engine
  [kani_bloom_position_in_bounds]=gitfacet-engine
  [kani_freshness_never_serves_when_fenced_or_mismatched]=gitfacet-engine
  [kani_fanout_and_lower_oid_algebraic]=gitfacet-engine
  [kani_fanout_split_preserves_every_digit]=gitfacet-engine
)

declare -A COVERS=(
  [kani_compile_check_rejects_unsafe_chars_and_dot_segments]=2
  [kani_fresh_child_visibility_is_sound_for_exact_exclusions]=3
  [kani_period_start_revocation_and_invalid_head_fail_closed]=2
  [kani_cell_of_returns_deepest_present_ancestor_or_none]=2
  [kani_side_branch_rejects_policy_paths]=2
  [kani_touches_hidden_protects_hidden_paths]=3
  [kani_cap_never_allows_service_admin]=1
  [kani_apply_inherit_false_severs_previous_role]=1
  [kani_service_never_admin_in_scope_or_path]=2
  [kani_descendant_bounds_match_slash_prefix]=2
  [kani_workflow_short_path_accepts_only_the_root]=2
  [kani_log_view_fails_closed_without_rights]=1
  [kani_symlink_target_normalization_is_canonical]=3
  [kani_symlink_target_stays_in_repository]=2
  [kani_symlink_chain_is_bounded_and_acyclic]=3
  [kani_replay_check_path_validation_rejects_escape]=2
  [kani_cache_key_injective_across_tenants_and_repos]=2
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=2
  [kani_bloom_position_in_bounds]=1
  [kani_freshness_never_serves_when_fenced_or_mismatched]=1
  [kani_fanout_and_lower_oid_algebraic]=2
  [kani_fanout_split_preserves_every_digit]=2
)

# Measured slow or memory-hungry proofs are run one at a time. Remaining proofs are grouped by package
# and launched concurrently, which avoids duplicate package metadata writes while sharing the CPUs.
declare -A HEAVY=(
  [kani_cache_key_injective_across_tenants_and_repos]=1
  [kani_bloom_position_in_bounds]=1
  [kani_apply_inherit_false_severs_previous_role]=1
  [kani_service_never_admin_in_scope_or_path]=1
  [kani_descendant_bounds_match_slash_prefix]=1
  [kani_touches_hidden_protects_hidden_paths]=1
  [kani_bloom_indices_in_bounds_and_conservative_on_malformed]=1
  [kani_freshness_never_serves_when_fenced_or_mismatched]=1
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
  local harness=$1 jobs=$2 package=${PACKAGE[$1]} log="$RESULTS/$1.log" time_file="$RESULTS/$1.time" start end rc=0 raw_rc=0
  start=$(date +%s%N)
  local harness_target="$TARGET/$package"
  mkdir -p "$harness_target"
  echo "BEGIN $harness"
  set +e
  # 4.5 times the slowest proof in CI (93 s, run 51586100581). test-formal-kani.sh checks that four
  # proofs can reach this limit without exhausting the 90 minutes of the job.
  runner=(timeout --signal=TERM --kill-after=20s "${KANI_TIMEOUT_SECONDS:-420}s")
  if command -v prlimit >/dev/null 2>&1; then
    runner=(prlimit "--as=$((KANI_MEMORY_LIMIT_KB * 1024))" -- "${runner[@]}")
  fi
  "${runner[@]}" \
    "$TIME_BIN" -v -o "$time_file" \
    env CARGO_TARGET_DIR="$harness_target" CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$jobs}" "$CARGO_BIN" --locked kani --manifest-path "$SERVER/Cargo.toml" -p "$package" \
      --harness "$harness" --jobs "$jobs" --output-format terse 2>&1 | tee "$log"
  raw_rc=${PIPESTATUS[0]}
  rc=$raw_rc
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
  elif [[ "$raw_rc" -eq 137 || "$raw_rc" -eq 139 ]]; then
    status_note="memory_exceeded"
    rc=1
  elif [[ "$raw_rc" -eq 124 ]] || grep -Eiq 'timed out|timeout' "$log"; then
    status_note="timeout"
    rc=1
  fi
  if [[ "$rc" -ne 0 && -z "$status_note" ]]; then status_note="failed"; fi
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
  local jobs=$1 rc=0 h
  shift
  for h in "$@"; do run_one "$h" "$jobs" || rc=1; done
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
# The lanes that run together share the CPUs. CBMC solves one harness on one thread, so the limit
# mostly bounds the rustc processes of the compilation (CARGO_BUILD_JOBS, unless already set).
cpus=$(nproc)
lanes=$(( (${#light_acl[@]} > 0) + (${#light_core[@]} > 0) + (${#light_engine[@]} > 0) ))
light_jobs=$(( lanes > 0 && cpus > lanes ? cpus / lanes : 1 ))
light_jobs=${KANI_LIGHT_JOBS:-$light_jobs}
heavy_jobs=${KANI_HEAVY_JOBS:-$cpus}
echo "$cpus CPUs: $lanes light lanes with $light_jobs jobs each, then heavy proofs one at a time with $heavy_jobs jobs"
pids=()
if ((${#light_acl[@]})); then run_serial "$light_jobs" "${light_acl[@]}" & pids+=("$!"); fi
if ((${#light_core[@]})); then run_serial "$light_jobs" "${light_core[@]}" & pids+=("$!"); fi
if ((${#light_engine[@]})); then run_serial "$light_jobs" "${light_engine[@]}" & pids+=("$!"); fi
failed=0
for p in "${pids[@]}"; do wait "$p" || failed=1; done
for h in "${heavy[@]}"; do run_one "$h" "$heavy_jobs" || failed=1; done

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
