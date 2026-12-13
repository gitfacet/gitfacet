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
# Usage: tests/ci/plan-check.sh check [forced] | export DIR | stage-promoted DIR | promote DIR
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
cd "$HERE/../.."

[ -s .ci-out/plan.json ] || { echo "::error title=Plan check::no .ci-out/plan.json (Plan step)" >&2; exit 1; }

resolve_summary() {
  # shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
  summary=${CI_MERGED_RUN:-}
  # shellcheck disable=SC2012 # newest run summary (generated names, no spaces)
  [ -n "$summary" ] || summary=$(ls -t .turbo/runs/*.json 2>/dev/null | head -n 1)
  [ -n "$summary" ] || { echo "::error title=Plan check::no Turborepo run summary in .turbo/runs" >&2; exit 1; }
}

run_promote_helper() {
  local mode="$1" dir="$2"
  command -v zstd >/dev/null 2>&1 || { echo "::error title=Promoted cache::zstd binary is required" >&2; exit 1; }
  [ -s .ci-out/imported-hashes ] || {
    if [ "$mode" = stage-promoted ]; then
      echo "copied=0"
      return 0
    fi
    echo "::error title=Promoted cache::missing .ci-out/imported-hashes" >&2
    exit 1
  }
  python3 - "$mode" "$dir" <<'PY'
import io
import json
import pathlib
import posixpath
import re
import shutil
import subprocess
import sys
import tarfile

mode = sys.argv[1]
target_dir = pathlib.Path(sys.argv[2])
max_uncompressed = 32 * 1024 * 1024
suffixes = ("-meta.json", "-manifest.json", ".tar.zst")
log_re = re.compile(r"^\.turbo/turbo-[a-z0-9-]+\.log$")
tar_log_re = re.compile(r"^(?:[0-9]+/)?(\.turbo/turbo-[a-z0-9-]+\.log)$")
entry_re = re.compile(r"^([0-9a-f]+)(-meta\.json|-manifest\.json|\.tar\.zst)$")

plan = json.loads(pathlib.Path(".ci-out/plan.json").read_text(encoding="utf-8"))
turbo_tasks = json.loads(pathlib.Path("turbo.json").read_text(encoding="utf-8")).get("tasks", {})
imported = {line.strip() for line in pathlib.Path(".ci-out/imported-hashes").read_text(encoding="utf-8").splitlines() if line.strip()}
published = set(subprocess.check_output(["bash", "tests/ci/tasks.sh", "published"], text=True).split())

eligible = set()
for task in plan.get("tasks", []):
    if (task.get("cache") or {}).get("status") != "HIT":
        continue
    task_id = str(task.get("taskId") or "")
    name = task_id.split("#")[-1]
    h = str(task.get("hash") or "")
    if not h or h not in imported or name in published:
        continue
    cfg = turbo_tasks.get(name, turbo_tasks.get(task_id))
    if not isinstance(cfg, dict) or cfg.get("outputs") != []:
        continue
    eligible.add(h)

cache_dir = pathlib.Path(".turbo/cache")
if mode == "stage-promoted":
    src_dir, dst_dir = cache_dir, target_dir
    if not src_dir.is_dir() or not eligible:
        print("copied=0")
        raise SystemExit(0)
    hashes_to_check = []
    for h in sorted(eligible):
        files = [src_dir / f"{h}{sfx}" for sfx in suffixes]
        if all(p.is_file() and not p.is_symlink() for p in files):
            hashes_to_check.append(h)
elif mode == "promote":
    src_dir, dst_dir = target_dir, cache_dir
    if not src_dir.is_dir():
        raise SystemExit(f"promoted source directory missing: {src_dir}")
    seen_hashes = set()
    for item in sorted(src_dir.iterdir()):
        if item.is_symlink() or not item.is_file():
            raise SystemExit(f"unsafe non-regular entry in promoted cache: {item.name}")
        m = entry_re.fullmatch(item.name)
        if not m:
            raise SystemExit(f"unsafe promoted cache filename: {item.name}")
        h = m.group(1)
        if h not in eligible:
            raise SystemExit(f"ineligible promoted cache hash: {h}")
        seen_hashes.add(h)
    hashes_to_check = sorted(seen_hashes)
    for h in hashes_to_check:
        for sfx in suffixes:
            p = src_dir / f"{h}{sfx}"
            if p.is_symlink() or not p.is_file():
                raise SystemExit(f"incomplete promoted cache entry for {h}: missing {p.name}")
else:
    raise SystemExit(f"unknown mode: {mode}")

def validate_hash_entry(src: pathlib.Path, h: str) -> list[pathlib.Path]:
    meta_path = src / f"{h}-meta.json"
    manifest_path = src / f"{h}-manifest.json"
    tar_path = src / f"{h}.tar.zst"

    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    if not isinstance(meta, dict) or meta.get("hash") != h:
        raise ValueError(f"{meta_path.name}: meta hash mismatch")

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(manifest, dict):
        raise ValueError(f"{manifest_path.name}: manifest must be a JSON object")
    files = manifest.get("files")
    order = manifest.get("order")
    if not isinstance(files, dict) or not isinstance(order, list):
        raise ValueError(f"{manifest_path.name}: missing files dict or order list")
    if set(files.keys()) != set(order):
        raise ValueError(f"{manifest_path.name}: files/order key mismatch")
    for k, info in files.items():
        if not isinstance(k, str) or not log_re.fullmatch(k):
            raise ValueError(f"{manifest_path.name}: disallowed manifest path {k!r}")
        if not isinstance(info, dict) or info.get("is_dir") is not False:
            raise ValueError(f"{manifest_path.name}: manifest entry for {k!r} must have is_dir == false")

    proc = subprocess.Popen(["zstd", "-dc", str(tar_path)], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    assert proc.stdout is not None and proc.stderr is not None
    raw = proc.stdout.read(max_uncompressed + 1)
    if len(raw) > max_uncompressed:
        proc.kill()
        proc.wait()
        raise ValueError(f"{tar_path.name}: decompressed payload exceeds {max_uncompressed} bytes")
    rc = proc.wait()
    err = proc.stderr.read().decode("utf-8", errors="replace").strip()
    if rc != 0:
        raise ValueError(f"{tar_path.name}: zstd decompression failed ({rc}): {err}")

    tar_logs = set()
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:*") as tf:
        for member in tf.getmembers():
            if not member.isfile() or member.issym() or member.islnk():
                raise ValueError(f"{tar_path.name}: disallowed tar member type for {member.name!r}")
            if member.name.startswith("/") or ".." in pathlib.PurePosixPath(member.name).parts:
                raise ValueError(f"{tar_path.name}: unsafe tar path {member.name!r}")
            norm = posixpath.normpath(member.name)
            m_log = tar_log_re.fullmatch(norm)
            if not m_log:
                raise ValueError(f"{tar_path.name}: disallowed workspace file in cache archive: {member.name!r}")
            tar_logs.add(m_log.group(1))

    if tar_logs != set(files.keys()):
        raise ValueError(f"{tar_path.name}: tar log set {sorted(tar_logs)} != manifest keys {sorted(files.keys())}")
    return [meta_path, manifest_path, tar_path]

validated_triplets = []
for h in hashes_to_check:
    try:
        validated_triplets.append(validate_hash_entry(src_dir, h))
    except (ValueError, json.JSONDecodeError, tarfile.TarError, OSError) as exc:
        if mode == "stage-promoted":
            print(f"::warning title=Promoted cache::skipping candidate {h}: {exc}", file=sys.stderr)
            continue
        raise

dst_dir.mkdir(parents=True, exist_ok=True)
copied_hashes = 0
for triplet in validated_triplets:
    if mode == "promote" and any((dst_dir / src.name).exists() for src in triplet):
        continue
    for src in triplet:
        shutil.copy2(src, dst_dir / src.name)
    copied_hashes += 1

if mode == "stage-promoted":
    print(f"copied={copied_hashes}")
PY
}

case "${1:-}" in
  check)
    resolve_summary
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
    resolve_summary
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
  stage-promoted|promote)
    dir=${2:?usage: $0 $1 DIR}
    run_promote_helper "$1" "$dir"
    ;;
  *)
    echo "usage: $0 check [forced] | export DIR | stage-promoted DIR | promote DIR" >&2
    exit 2
    ;;
esac
