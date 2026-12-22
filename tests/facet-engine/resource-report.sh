#!/usr/bin/env bash
set -euo pipefail
out=${1:?output path}
{
  echo "# runner resources"
  echo "timestamp=$(date -u +%FT%TZ)"
  echo "cpu_count=$(getconf _NPROCESSORS_ONLN 2>/dev/null || nproc 2>/dev/null || echo unknown)"
  echo "memory=$(free -h 2>/dev/null | awk '/^Mem:/ {print $2}' || sysctl -n hw.memsize 2>/dev/null || echo unknown)"
  echo "disk=$(df -h / | awk 'NR==2 {print $2 ":" $3 ":" $4 ":" $5}')"
  echo "load_average=$(uptime 2>/dev/null || true)"
  echo "other_running_containers="
  docker ps --format '{{.Names}} image={{.Image}} status={{.Status}}' 2>/dev/null | sed -n '1,200p' || true
  echo "gateway_container_limits="
  ids=$(docker ps -aq --filter "label=gitfacet.load.gateway=true")
  if [ -z "$ids" ]; then
    echo "not-started configured_memory=${GATEWAY_MEMORY:-unknown} configured_pids=512"
  else
    while read -r id; do
      [ -n "$id" ] || continue
      docker inspect --format '{{.Name}} memory={{.HostConfig.Memory}} cpus={{.HostConfig.NanoCpus}} pids={{.HostConfig.PidsLimit}}' "$id"
    done <<<"$ids"
  fi
} >"$out"
cat "$out"
