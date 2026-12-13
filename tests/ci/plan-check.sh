#!/usr/bin/env bash
# Compares ci.yml's Plan (.ci-out/plan.json, a dry run) with the merged run summary assembled by
# the final ci job from shard summaries (or the newest summary for local runs), then exports this
# run's cache entries.
#   check:       every task has the same hash in both, and the tasks the Plan announced as running
#                are the ones that ran. Otherwise the cache would be keyed on inputs the Plan did
#                not see (a file created between the two, an environment difference): fails, naming
#                the tasks. Writes the comparison to the step summary.
#   export DIR:  copies the cache entry of every task of the run (hash from the run itself) into
#                DIR, skipping entries older than the cache's 14-day limit; fails, naming them, if a
#                task that passed has no entry.
# Usage: tests/ci/plan-check.sh check [forced] | export DIR
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/../.."

# shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
summary=${CI_MERGED_RUN:-}
# shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
[ -n "$summary" ] || summary=$(ls -t .turbo/runs/*.json 2>/dev/null | head -n 1)
[ -n "$summary" ] || { echo "::error title=Plan check::no Turborepo run summary in .turbo/runs" >&2; exit 1; }
[ -s .ci-out/plan.json ] || { echo "::error title=Plan check::no .ci-out/plan.json (Plan step)" >&2; exit 1; }

case "${1:-}" in
  check)
    python3 - .ci-out/plan.json "$summary" "${2:-}" "${GITHUB_STEP_SUMMARY:-/dev/null}" <<'PY'
import json, sys
plan_path, run_path, forced, out = sys.argv[1], sys.argv[2], sys.argv[3] == "forced", sys.argv[4]
name = lambda t: t["taskId"].split("#")[-1]
plan = {name(t): t for t in json.load(open(plan_path, encoding="utf-8"))["tasks"]}
run = {name(t): t for t in json.load(open(run_path, encoding="utf-8"))["tasks"]}
errors = []
if sorted(plan) != sorted(run):
    errors.append(f"tasks differ: Plan {sorted(plan)}, run {sorted(run)}")
diff = sorted(t for t in plan if t in run and plan[t]["hash"] != run[t]["hash"])
if diff:
    errors.append("hash differs between Plan and run for: " + ", ".join(
        f"{t} ({plan[t]['hash']} != {run[t]['hash']})" for t in diff))
status = lambda t: (t.get("cache") or {}).get("status")
announced = sorted(t for t in plan if forced or status(plan[t]) != "HIT")
executed = sorted(t for t in run if status(run[t]) != "HIT" and (run[t].get("execution") or {}).get("exitCode") is not None)
not_run = sorted(t for t in run if status(run[t]) != "HIT" and (run[t].get("execution") or {}).get("exitCode") is None)
# A task announced but not started is one whose dependency failed (--continue): that failure
# already fails the run. Any other difference means the cache moved between Plan and run.
if sorted(set(announced) - set(not_run)) != executed:
    errors.append(f"announced to run {announced}, ran {executed}, not started (a dependency failed) {not_run}")
with open(out, "a", encoding="utf-8") as f:
    f.write("### Plan and run\n\n")
    f.write(f"{len(plan)} tasks; announced to run: {len(announced)}; ran: {len(executed)}; "
            f"from the cache: {len(run) - len(executed) - len(not_run)}; not started: {len(not_run)}; "
            f"same hash in Plan and run: {len(plan) - len(diff)}/{len(plan)}\n\n")
    for e in errors:
        f.write(f"- :x: {e}\n")
    f.write("\n")
if errors:
    for e in errors:
        print(f"::error title=Plan and run disagree::{e}. The Plan step and the run must see the same inputs: "
              "see docs/ci.md, \"What runs: inputs and result cache\".")
    sys.exit(1)
print(f"Plan and run agree: {len(plan)} tasks, same hashes; announced {len(announced)}, ran {len(executed)}")
PY
    ;;
  export)
    dir=${2:?usage: $0 export DIR}
    mkdir -p "$dir"
    missing="" expired="" n=0
    while read -r task hash code; do
      entry=$(find .turbo/cache -maxdepth 1 -type f -name "$hash*" 2>/dev/null | head -n 1)
      if [ -z "$entry" ]; then
        if [ "$code" = 0 ]; then missing="$missing $task"; fi
        continue
      fi
      if [ -n "$(find .turbo/cache -maxdepth 1 -type f -name "$hash*" -mtime +14)" ]; then
        expired="$expired $task"
        continue
      fi
      cp -p .turbo/cache/"$hash"* "$dir/"
      n=$((n + 1))
    done < <(jq -r '.tasks[] | "\(.taskId | split("#") | last) \(.hash) \(if .cache.status == "HIT" then 0 else (.execution.exitCode // "none") end)"' "$summary")
    total=$(jq '.tasks | length' "$summary")
    {
      echo "Result cache for the merge: $n of $total tasks exported${expired:+ (older than 14 days, re-run by the merge:$expired)}."
      echo
    } | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
    if [ -n "$missing" ]; then
      echo "::error title=Result cache::no cache entry for task(s) that passed:$missing" >&2
      exit 1
    fi
    ;;
  *)
    echo "usage: $0 check [forced] | export DIR" >&2
    exit 2
    ;;
esac
