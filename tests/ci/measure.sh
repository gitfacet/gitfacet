#!/usr/bin/env bash
# measure.sh <label> <command...>: runs the command and records how it used the machine:
# wall time, CPU time of the whole machine during the command (user + system, containers and image
# builds included), CPU time / wall time (average busy cores), and peak memory used above the level
# at start. Meant for one task at a time (`turbo run --concurrency=1`, see docs/ci.md): the figures
# are machine-wide, so anything running alongside is counted too.
#
# Linux (CI runner): reads /proc/stat and /proc/meminfo. macOS: reads them inside the Docker VM
# (where the containers run) through a sampler container, and adds the host processes' CPU time
# from /usr/bin/time.
#
# Appends one line to ${MEASURES:-.ci-out/measures.tsv}:
#   label  exit  wall_s  cpu_s  cpu_per_wall  peak_mem_mib  cores  mem_total_mib  where
set -uo pipefail

label=$1
shift
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
MEASURES="${MEASURES:-$REPO_ROOT/.ci-out/measures.tsv}"
mkdir -p "$(dirname "$MEASURES")"
samples="$(mktemp "${TMPDIR:-/tmp}/measure.XXXXXX")"

# shellcheck disable=SC2016 # awk programs inside a shell string
# One sample per second: "<busy jiffies> <cores> <used KiB> <total KiB>". A single process writing
# straight to the file: a pipeline here would leave its first half running after the last is killed,
# holding the CI step's output open.
SAMPLER='while :; do
  awk '"'"'/^cpu / {b=$2+$3+$4+$7+$8+$9} /^cpu[0-9]/ {n++} END {printf "%d %d ", b, n}'"'"' /proc/stat
  awk '"'"'/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2} END {printf "%d %d\n", t-a, t}'"'"' /proc/meminfo
  sleep 1
done'

host_time=""
if [ -r /proc/stat ]; then
  where=host
  sh -c "$SAMPLER" >"$samples" &
  sampler=$!
  stop_sampler() { kill "$sampler" 2>/dev/null; wait "$sampler" 2>/dev/null; }
else
  where=docker-vm+host
  # shellcheck disable=SC1091
  . "$REPO_ROOT/tests/phase0/versions.env"
  name="ci-measure-$$"
  docker run -d --rm --name "$name" "nginx:${NGINX_TAG}@${NGINX_DIGEST}" sh -c "$SAMPLER" >/dev/null
  stop_sampler() {
    docker logs "$name" 2>/dev/null >"$samples"
    docker rm -f "$name" >/dev/null 2>&1
  }
  host_time="$(mktemp "${TMPDIR:-/tmp}/measure-time.XXXXXX")"
fi

sleep 1.2
start=$(perl -MTime::HiRes=time -e 'printf "%.2f", time')
if [ -n "$host_time" ]; then
  /usr/bin/time -l -o "$host_time" "$@"
  rc=$?
else
  "$@"
  rc=$?
fi
end=$(perl -MTime::HiRes=time -e 'printf "%.2f", time')
sleep 1.2
stop_sampler

host_cpu=0
host_rss=0
if [ -n "$host_time" ]; then
  host_cpu=$(awk '/ real / {print $3 + $5}' "$host_time")
  host_rss=$(awk '/maximum resident set size/ {printf "%d", $1 / 1048576}' "$host_time")
  rm -f "$host_time"
fi

# samples: busy_jiffies cores used_kib total_kib (USER_HZ = 100 jiffies per second).
line=$(awk -v l="$label" -v rc="$rc" -v s="$start" -v e="$end" -v hc="${host_cpu:-0}" -v hr="${host_rss:-0}" -v w="$where" '
  NR == 1 {b0 = $1; m0 = $3}
  {b1 = $1; if ($3 > mx) mx = $3; tot = $4; n = $2}
  END {
    wall = e - s; cpu = (b1 - b0) / 100 + hc
    printf "%s\t%d\t%.0f\t%.0f\t%.2f\t%.0f\t%d\t%.0f\t%s\n", l, rc, wall, cpu, (wall > 0 ? cpu / wall : 0),
      (mx - m0) / 1024 + hr, n, tot / 1024, w
  }' "$samples")
rm -f "$samples"
printf '%s\n' "$line" >>"$MEASURES"
printf 'measure: %s\n' "$line" | awk -F'\t' '{printf "measure %s: exit %s, wall %s s, cpu %s s (%s busy cores), peak memory +%s MiB (%s cores, %s MiB total, %s)\n", substr($1, 10), $2, $3, $4, $5, $6, $7, $8, $9}'
exit "$rc"
