#!/usr/bin/env bash
# Wait until the machine is quiet, so that Kani does not slow down another CI job.
# Three samples in a row must show a low load and enough free memory. After the time limit, the
# proofs start anyway: verify-kani.sh still reports a memory or time overrun as a failure.
set -euo pipefail

max_load=${QUIET_MAX_LOAD:-4}
min_free_mb=${QUIET_MIN_FREE_MB:-6144}
interval=${QUIET_INTERVAL_SECONDS:-30}
limit=${QUIET_LIMIT_SECONDS:-3000}
proc=${QUIET_PROC_DIR:-/proc}

quiet=0
while true; do
  read -r load _ <"$proc/loadavg"
  free_mb=$(awk '/^MemAvailable:/ {print int($2 / 1024)}' "$proc/meminfo")
  if ((${load%.*} < max_load && free_mb >= min_free_mb)); then quiet=$((quiet + 1)); else quiet=0; fi
  echo "load=$load free_mb=$free_mb quiet_samples=$quiet/3 waited=${SECONDS}s"
  ((quiet < 3)) || exit 0
  if ((SECONDS + interval > limit)); then
    echo "::warning title=formal-kani::the machine is still busy after ${SECONDS}s, starting the proofs anyway"
    exit 0
  fi
  sleep "$interval"
done
