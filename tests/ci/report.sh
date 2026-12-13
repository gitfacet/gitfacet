#!/usr/bin/env bash
# Markdown report of the merged Turborepo shard run (.turbo/runs/merged.json) or the latest local
# run, plus measures from tests/ci/measure.sh. It reports what ran, cache hits, duration, and use.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
cd "$REPO_ROOT" || exit 1

# shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
summary=${CI_MERGED_RUN:-}
# shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
[ -n "$summary" ] || summary=$(ls -t .turbo/runs/*.json 2>/dev/null | head -n 1)
if [ -n "$summary" ]; then
  python3 - "$summary" <<'PY'
import json, sys
d = json.load(open(sys.argv[1], encoding="utf-8"))
rows = []
for t in d.get("tasks", []):
    name = t["taskId"].split("#")[-1]
    ex = t.get("execution") or {}
    secs = (ex.get("endTime", 0) - ex.get("startTime", 0)) / 1000 if ex.get("endTime") else 0
    cache = (t.get("cache") or {}).get("status")
    code = ex.get("exitCode")
    if cache == "HIT":
        status = "cached"
    elif code == 0:
        status = "passed"
    elif code is None:
        status = "not run"
    else:
        status = f"FAILED ({code})"
    rows.append((name, status, secs, ex.get("startTime", 0)))
start = min((r[3] for r in rows if r[3]), default=0)
print("### Tasks")
print()
print("| task | result | duration | started after |")
print("|---|---|---|---|")
for name, status, secs, st in sorted(rows, key=lambda r: -r[2]):
    off = f"{(st - start) / 1000:.0f} s" if st and status != "cached" else ""
    print(f"| {name} | {status} | {secs:.0f} s | {off} |")
print()
PY
fi

if [ -s .ci-out/measures.tsv ]; then
  echo "### Machine use"
  echo
  echo "CPU time counts the whole machine (containers and image builds included); busy cores = CPU"
  echo "time / duration. With one task at a time (profile run), each line is that task alone."
  echo
  echo "| measured | exit | duration | CPU time | busy cores | peak memory added | machine |"
  echo "|---|---|---|---|---|---|---|"
  awk -F'\t' '{printf "| %s | %s | %s s | %s s | %s | %s MiB | %s cores, %s MiB |\n", $1, $2, $3, $4, $5, $6, $7, $8}' .ci-out/measures.tsv
  echo
fi

# Compute queue (tests/ci/tasks.sh compute): CPU-heavy steps, one at a time.
if [ -s .ci-out/compute.tsv ]; then
  echo "### CPU-heavy steps (one at a time)"
  echo
  echo "| priority | waited | ran | exit | command |"
  echo "|---|---|---|---|---|"
  awk -F'\t' '{printf "| %s | %s s | %s s | %s | `%s` |\n", $1, $2, $3, $4, substr($5, 1, 90)}' .ci-out/compute.tsv
  awk -F'\t' '{w += $3} END {printf "\nTotal: %d s of CPU-heavy steps.\n\n", w}' .ci-out/compute.tsv
fi
