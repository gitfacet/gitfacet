# shellcheck shell=bash
# Read-only Git store evidence for the load campaign.

store_checks() {
  local phase="${1:-load}" cache_dir repo kind stats pack loose size_pack size_loose bytes fsck_rc
  cache_dir="/tmp/git-acl"
  if ! docker inspect "$GW_CONT" >/dev/null 2>&1; then
    fail_reason store-missing "gateway container is not running for store checks"
    return 0
  fi
  local log_file="$WORK/gw-${SC:-store}-$phase.log"
  gw_logs >"$log_file" 2>&1 || :
  for kind in main facets; do
    repo="$(docker exec "$GW_CONT" sh -c "find '$cache_dir' -type d -name '${kind}.git' -print | sort | head -1" 2>/dev/null | tr -d '\r')"
    if [ -z "$repo" ]; then
      measure "${kind}_store_present_${phase}" 0
      fail_reason store-missing "${kind}.git was not found below $cache_dir"
      continue
    fi
    stats="$(docker exec "$GW_CONT" git --git-dir="$repo" count-objects -v 2>&1)" || {
      measure "${kind}_store_fsck_${phase}" 1
      fail_reason store-corrupt "git count-objects failed for $repo" "$stats"
      continue
    }
    pack="$(printf '%s\n' "$stats" | awk -F': ' '$1 == "packs" {print $2+0}')"
    loose="$(printf '%s\n' "$stats" | awk -F': ' '$1 == "count" {print $2+0}')"
    size_pack="$(printf '%s\n' "$stats" | awk -F': ' '$1 == "size-pack" {print $2+0}')"
    size_loose="$(printf '%s\n' "$stats" | awk -F': ' '$1 == "size" {print $2+0}')"
    bytes=$(( (size_pack + size_loose) * 1024 ))
    measure "${kind}_store_pack_count_${phase}" "$pack"
    measure "${kind}_store_loose_object_count_${phase}" "$loose"
    measure "${kind}_store_bytes_${phase}" "$bytes" bytes
    fsck_rc=0
    docker exec "$GW_CONT" git --git-dir="$repo" fsck --full --no-dangling --no-progress \
      >"$WORK/fsck-${kind}-${phase}.log" 2>&1 || fsck_rc=$?
    measure "${kind}_store_fsck_${phase}" "$fsck_rc"
    if [ "$fsck_rc" -ne 0 ]; then
      fail_reason store-fsck "git fsck failed for $repo" "$(cat "$WORK/fsck-${kind}-${phase}.log")"
    fi
  done
  local volume_kib volume_bytes limit_bytes
  volume_kib="$(docker exec "$GW_CONT" du -sk "$cache_dir" 2>/dev/null | awk '{print $1+0}')"
  volume_bytes=$((volume_kib * 1024))
  limit_bytes=$((12 * 1024 * 1024 * 1024))
  measure "cache_volume_bytes_${phase}" "$volume_bytes" bytes
  measure "cache_volume_limit_bytes_${phase}" "$limit_bytes" bytes
  if [ "$volume_bytes" -le "$limit_bytes" ]; then
    measure "cache_volume_under_60_percent_${phase}" 1
  else
    measure "cache_volume_under_60_percent_${phase}" 0
    fail_reason cache-volume "cache volume is ${volume_bytes} bytes, above 60% of 20 GiB"
  fi
  if grep -Eiq 'slotmap|corrupt|corruption' "$log_file"; then
    fail_reason gateway-integrity-log "gateway log contains slotmap or corruption evidence" \
      "$(grep -Ei 'slotmap|corrupt|corruption' "$log_file")"
  fi
}

maintenance_checks() {
  local phase="${1:-load}" wait_seconds="${LOAD_MAINTENANCE_SETTLE_SECS:-90}" log_file json stable=0 previous=-1 current remaining end_reason=no-lines
  log_file="$WORK/gw-${SC:-maintenance}-$phase.log"
  gw_logs >"$log_file" 2>&1 || :
  previous="$(grep -Ec 'facet maintenance (completed|deferred|failed|skipped)|maintenance fell back|repack deferred while readers' "$log_file" || true)"
  remaining="$wait_seconds"
  while [ "$remaining" -gt 0 ]; do
    sleep 1
    gw_logs >"$log_file" 2>&1 || :
    json="$(python3 "$LOAD_DIR/maintenance.py" "$log_file")"
    current="$(grep -Ec 'facet maintenance (completed|deferred|failed|skipped)|maintenance fell back|repack deferred while readers' "$log_file" || true)"
    active="$(printf '%s' "$json" | python3 -c 'import json,sys; r=json.load(sys.stdin)["maintenance"]["records"]; print(1 if r and r[-1].get("event")=="deferred" else 0)')"
    if [ "$current" -eq "$previous" ] && [ "$active" -eq 0 ]; then stable=$((stable + 1)); else stable=0; fi
    previous="$current"
    counts="$(docker exec "$GW_CONT" sh -c 'for repo in $(find /tmp/git-acl -type d \( -name main.git -o -name facets.git \)); do git --git-dir="$repo" count-objects -v; done' 2>/dev/null || true)"
    packs="$(printf '%s\n' "$counts" | awk -F': ' '$1 == "packs" {sum += $2} END {print sum+0}')"
    loose="$(printf '%s\n' "$counts" | awk -F': ' '$1 == "count" {sum += $2} END {print sum+0}')"
    if [ "$active" -eq 0 ] && [ "$current" -gt 0 ] \
      && [ "$packs" -le "${LOAD_MAINTENANCE_PACK_THRESHOLD:-0}" ] \
      && [ "$loose" -le "${LOAD_MAINTENANCE_LOOSE_THRESHOLD:-0}" ]; then
      end_reason=threshold
      break
    fi
    if [ "$active" -eq 0 ] && [ "$current" -eq 0 ]; then end_reason=no-lines; break; fi
    if [ "$stable" -ge 3 ] && [ "$active" -eq 0 ]; then end_reason=stable; break; fi
    remaining=$((remaining - 1))
  done
  [ "$remaining" -gt 0 ] || end_reason=deadline
  json="$(python3 "$LOAD_DIR/maintenance.py" "$log_file")"
  python3 - "$json" "$SC" "$phase" >>"$WORK/maintenance.jsonl" <<'PY'
import json, sys
payload = json.loads(sys.argv[1])
payload["scenario"] = sys.argv[2]
payload["phase"] = sys.argv[3]
print(json.dumps(payload))
PY
  measure "maintenance_runs_${phase}" "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["runs"])')"
  measure "maintenance_deferred_${phase}" "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["deferred"])')"
  measure "maintenance_failures_${phase}" "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["failures"])')"
  measure "maintenance_max_exclusive_ms_${phase}" "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["max_exclusive_ms"])')" ms
  measure "maintenance_max_duration_ms_${phase}" "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["max_duration_ms"])')" ms
  measure "maintenance_settle_wait_seconds_${phase}" "$((wait_seconds - remaining))" s
  measure "maintenance_settle_end_reason_${phase}" "$end_reason"
  [ "$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["maintenance"]["failures"])')" -eq 0 ] \
    || fail_reason maintenance-failed "native maintenance reported a failure"
}
