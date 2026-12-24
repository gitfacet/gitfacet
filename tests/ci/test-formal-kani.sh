#!/usr/bin/env bash
# Tests for the formal-kani job, without Kani:
#   1. the lock is shared by the runners of one machine, even when the root of /ci-cache is read-only,
#      and a runner that does not get it in time fails without running Kani;
#   2. wait-for-quiet-machine.sh compares the load with the number of CPUs;
#   3. verify-kani.sh never runs a slow proof next to another one, nor more jobs than CPUs;
#   4. verify-kani.sh reports a proof that runs out of time and still runs the others.
# Usage: tests/ci/test-formal-kani.sh <script of the "Verify bounded Rust harnesses" step>
#        (verify-dist-and-workflows.sh extracts it from formal-kani.yml)
set -euo pipefail

step=$(realpath "${1:?extracted step script}")
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/formal-kani.XXXXXX")"
cleanup() {
  touch "$work/release"
  wait
  chmod -R u+w "$work"
  rm -rf "$work"
}
trap cleanup EXIT
fail() { echo "FAIL $*" >&2; exit 1; }
wait_for() { # wait_for <pattern> <file>: at most one minute
  local i
  for ((i = 0; i < 600; i++)); do
    if grep -qs -- "$1" "$2"; then return 0; fi
    sleep 0.1
  done
  cat "$2" >&2 || true
  fail "no '$1' in $2"
}

echo "--- lock"
mkdir -p "$work/bin" "$work/repo/formal/scripts"
printf '#!/bin/sh\nexit 0\n' >"$work/bin/sudo" # no real apt-get on a machine without GNU time
chmod +x "$work/bin/sudo"
cat >"$work/repo/formal/scripts/wait-for-quiet-machine.sh" <<'STUB'
echo "quiet limit ${QUIET_LIMIT_SECONDS:-unset}"
STUB
cat >"$work/repo/formal/scripts/verify-kani.sh" <<'STUB'
echo "start $RUNNER" >>"$EVENTS"
until [ -e "$RELEASE" ]; do sleep 0.05; done
echo "end $RUNNER" >>"$EVENTS"
STUB

# runner <name> <cargo home> [VAR=value...]: the step on one runner, stopped after $step_limit seconds
# (status 124). /ci-cache is shared, /tmp is not.
runner() {
  local name=$1 cargo_home=$2
  shift 2
  mkdir -p "$work/tmp-$name"
  sed -e "s#/tmp#$work/tmp-$name#g" -e "s#/ci-cache#$cache#g" "$step" >"$work/step-$name.sh"
  (cd "$work/repo" && env PATH="$work/bin:$PATH" RUNNER="$name" EVENTS="$work/events" RELEASE="$work/release" \
    RUNNER_ENVIRONMENT=self-hosted KANI_HOME="$work/kani" CARGO_HOME="$cargo_home" "$@" \
    timeout "${step_limit:-60}" bash "$work/step-$name.sh") >"$work/$name.log" 2>&1
}
# new_cache <name> <mode of the root> <mode of cargo> <mode of turbo>
new_cache() {
  cache="$work/$1/ci-cache"
  mkdir -p "$cache/cargo" "$cache/turbo"
  chmod "$3" "$cache/cargo"
  chmod "$4" "$cache/turbo"
  chmod "$2" "$cache"
  rm -f "$work/events" "$work/release"
}
# expect_lock <label> <lock file> <cargo home>: one runner, which must take that lock.
expect_lock() {
  touch "$work/release"
  runner solo "$3" || { cat "$work/solo.log" >&2; fail "$1: the step failed"; }
  [ -e "$2" ] || { cat "$work/solo.log" >&2; fail "$1: no lock in $2"; }
  echo "ok  $1"
}

if [ "$(id -u)" = 0 ]; then
  echo "skip: root can write to a read-only directory"
else
  # The mount of the self-hosted runners: the root belongs to another user, its directories do not.
  new_cache readonly-root 555 755 755
  runner one "$cache/cargo" &
  one=$!
  wait_for "start one" "$work/events"
  [ -e "$cache/cargo/formal-kani.lock" ] || { cat "$work/one.log" >&2; fail "read-only /ci-cache: the lock is not in /ci-cache/cargo"; }
  if grep -q '::warning' "$work/one.log"; then fail "read-only /ci-cache: unexpected warning"; fi
  if flock -n "$cache/cargo/formal-kani.lock" true; then fail "read-only /ci-cache: the lock is free during the proofs"; fi
  runner two "$work/home/.cargo" & # another CARGO_HOME, same lock
  two=$!
  wait_for "waiting for the lock" "$work/two.log"
  sleep 0.5
  [ "$(cat "$work/events")" = "start one" ] || fail "read-only /ci-cache: two runners at the same time"
  touch "$work/release"
  wait "$one" "$two"
  [ "$(tr '\n' ' ' <"$work/events")" = "start one end one start two end two " ] || fail "order: $(cat "$work/events")"
  echo "ok  read-only /ci-cache: the lock is in /ci-cache/cargo and the second runner waits"

  new_cache readonly-cargo 555 555 755
  expect_lock "read-only /ci-cache/cargo: /ci-cache/turbo" "$cache/turbo/formal-kani.lock" "$cache/cargo"
  new_cache readonly 555 555 555
  expect_lock "nothing writable: /tmp" "$work/tmp-solo/formal-kani.lock" "$cache/cargo"
  grep -q '::warning title=formal-kani::' "$work/solo.log" || fail "nothing writable: no warning"
fi
new_cache writable 755 755 755
expect_lock "writable /ci-cache" "$cache/formal-kani.lock" "$cache/cargo"
limit=$(sed -n 's/^quiet limit //p' "$work/solo.log")
if ! [[ "$limit" =~ ^[0-9]+$ ]] || ((limit < 2900 || limit > 3000)); then
  fail "the time spent on the lock must count in the 50 minutes: $limit"
fi

# Another job keeps the lock: the step fails at the limit, before apt, the quiet wait and the proofs.
new_cache held 755 755 755
touch "$work/release"
exec 8>"$cache/formal-kani.lock"
flock 8
rc=0
step_limit=15 runner late "$cache/cargo" KANI_LOCK_TIMEOUT_SECONDS=1 || rc=$?
exec 8>&-
[ "$rc" != 124 ] || fail "lock held by another job: the step was still waiting after 15 seconds"
[ "$rc" = 1 ] || { cat "$work/late.log" >&2; fail "lock held by another job: exit status $rc instead of 1"; }
grep -q '^::error title=formal-kani::.*formal-kani.lock' "$work/late.log" || { cat "$work/late.log" >&2; fail "lock held by another job: no error message"; }
if grep -q 'quiet limit' "$work/late.log" || [ -e "$work/events" ]; then fail "lock held by another job: the step went on without the lock"; fi
echo "ok  lock held by another job: the step fails at the limit without running Kani"

# The cases below are independent: they run at the same time.
pids=()
wait_cases() {
  local pid rc=0
  for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
  pids=()
  [ "$rc" = 0 ] || exit 1
}

echo "--- quiet machine"
# quiet <expected: quiet|busy> <load> <free MB> [VAR=value...]
quiet() {
  local expected=$1 load=$2 free_mb=$3 out got=quiet proc limit=3
  shift 3
  # Room for a slow test machine: a quiet case ends after three samples.
  if [ "$expected" = quiet ]; then limit=30; fi
  proc=$(mktemp -d "$work/proc.XXXXXX")
  echo "$load 1.00 1.00 1/100 1" >"$proc/loadavg"
  echo "MemAvailable: $((free_mb * 1024)) kB" >"$proc/meminfo"
  out=$(env QUIET_PROC_DIR="$proc" QUIET_INTERVAL_SECONDS=1 QUIET_LIMIT_SECONDS="$limit" "$@" \
    bash "$ROOT/formal/scripts/wait-for-quiet-machine.sh")
  if grep -q 'still busy' <<<"$out"; then got=busy; fi
  [ "$got" = "$expected" ] || { echo "$out" >&2; fail "load $load, $free_mb MB, $*: $got instead of $expected"; }
  if [ "$got" = quiet ] && [ "$(grep -c '^load=' <<<"$out")" != 3 ]; then fail "load $load: not 3 samples"; fi
  echo "ok  load $load, $free_mb MB, $*: $got"
}
quiet quiet 6.50 9000 QUIET_CPU_COUNT=8 & pids+=("$!")
quiet busy 8.00 9000 QUIET_CPU_COUNT=8 & pids+=("$!")
quiet busy 6.50 6000 QUIET_CPU_COUNT=8 & pids+=("$!")
quiet quiet 3.90 9000 QUIET_CPU_COUNT=2 & pids+=("$!")
quiet busy 4.00 9000 QUIET_CPU_COUNT=2 & pids+=("$!")
quiet busy 6.50 9000 QUIET_CPU_COUNT=8 QUIET_MAX_LOAD=4 & pids+=("$!")
wait_cases

echo "--- proof schedule"
cat >"$work/bin/time" <<'STUB'
#!/usr/bin/env bash
# time -v -o <file> <command...>
echo "Maximum resident set size (kbytes): 1000" >"$3"
shift 3
exec "$@"
STUB
cat >"$work/bin/cargo" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
while (($#)); do
  case "$1" in --harness) harness=$2 ;; --jobs) jobs=$2 ;; esac
  shift
done
echo "start $harness $jobs ${CARGO_BUILD_JOBS:-unset}" >>"$EVENTS"
if [ "$harness" = "${STUCK:-}" ]; then sleep 60; fi
sleep 0.1
echo "end $harness $jobs ${CARGO_BUILD_JOBS:-unset}" >>"$EVENTS"
covers=$(sed -n '/^declare -A COVERS/,/^)/p' "$VERIFY_KANI" | sed -n "s/.*\[$harness\]=//p")
echo "VERIFICATION:- SUCCESSFUL"
echo "** $covers of $covers cover properties satisfied"
STUB
cat >"$work/bin/nproc" <<'STUB'
#!/bin/sh
echo "$FAKE_CPUS"
STUB
chmod +x "$work/bin/time" "$work/bin/cargo" "$work/bin/nproc"
# schedule <CPUs> <most light jobs at once> <heavy jobs> [VAR=value...]
schedule() {
  local cpus=$1 light=$2 heavy=$3 dir
  shift 3
  dir=$(mktemp -d "$work/schedule.XXXXXX")
  env -u CARGO_BUILD_JOBS PATH="$work/bin:$PATH" FAKE_CPUS="$cpus" EVENTS="$dir/events" CARGO_TARGET_DIR="$dir/target" \
    CARGO_BIN="$work/bin/cargo" TIME_BIN="$work/bin/time" VERIFY_KANI="$ROOT/formal/scripts/verify-kani.sh" "$@" \
    bash "$ROOT/formal/scripts/verify-kani.sh" >"$dir/log" 2>&1 || { tail -n 40 "$dir/log" >&2; fail "verify-kani.sh with stubs"; }
  python3 -I - "$dir/events" "$light" "$heavy" <<'PY' || fail "proof schedule on $cpus CPUs $*"
import sys
# More than 30 seconds each on the idle 8-CPU runner, up to 5.6 GB (run 51512389842).
SLOW = {
    "kani_apply_inherit_false_severs_previous_role",
    "kani_bloom_indices_in_bounds_and_conservative_on_malformed",
    "kani_bloom_position_in_bounds",
    "kani_cache_key_injective_across_tenants_and_repos",
    "kani_service_never_admin_in_scope_or_path",
    "kani_touches_hidden_protects_hidden_paths",
}
events, light, heavy = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
running, seen, most, problems = {}, set(), 0, []
for line in open(events):
    event, harness, jobs, build_jobs = line.split()
    if event == "end":
        del running[harness]
        continue
    running[harness] = int(jobs)
    seen.add(harness)
    slow = SLOW & set(running)
    if slow and len(running) > 1:
        problems.append(f"slow proof next to another one: {sorted(running)}")
    if jobs != build_jobs:
        problems.append(f"{harness}: --jobs {jobs}, CARGO_BUILD_JOBS {build_jobs}")
    if harness in SLOW and int(jobs) != heavy:
        problems.append(f"{harness}: {jobs} jobs instead of {heavy}")
    if not slow and len(running) > 1:
        most = max(most, sum(running.values()))
if not SLOW <= seen:
    problems.append(f"not run: {sorted(SLOW - seen)}")
if not 0 < most <= light:
    problems.append(f"{most} light jobs at once, limit {light}")
sys.exit("\n".join(problems) or 0)
PY
  echo "ok  $cpus CPUs $*: slow proofs alone with $heavy jobs, at most $light light jobs at once"
}
schedule 8 8 8 & pids+=("$!")
schedule 2 3 2 & pids+=("$!") # three lanes, one job each
schedule 8 3 5 KANI_LIGHT_JOBS=1 KANI_HEAVY_JOBS=5 & pids+=("$!")
wait_cases

echo "--- proof time limit"
stuck=kani_bloom_position_in_bounds # a slow proof: the other slow proofs run after it
out=$(env PATH="$work/bin:$PATH" FAKE_CPUS=8 EVENTS="$work/stuck-events" CARGO_TARGET_DIR="$work/stuck" STUCK="$stuck" \
  KANI_TIMEOUT_SECONDS=2 CARGO_BIN="$work/bin/cargo" TIME_BIN="$work/bin/time" \
  VERIFY_KANI="$ROOT/formal/scripts/verify-kani.sh" bash "$ROOT/formal/scripts/verify-kani.sh" 2>&1) && fail "a proof over the limit must fail the job"
table=$(sed -n '/^Kani harness results/,$p' <<<"$out")
[ "$(sed -n $'s/\t.*\ttimeout$//p' <<<"$table")" = "$stuck" ] || { echo "$out" >&2; fail "$stuck is not the only timeout in the table"; }
[ "$(grep -c $'\tok$' <<<"$table")" = 21 ] || { echo "$out" >&2; fail "the other 21 proofs did not all run"; }
echo "ok  a proof over the limit is reported as a timeout, the other 21 still run"

# timeout-minutes: 90 must hold 2 minutes of setup, the 50 minutes of the lock and the quiet machine,
# the 389 seconds that the proofs take (run 51586100581), and four proofs that reach their limit.
limit=$(sed -nE 's/.*KANI_TIMEOUT_SECONDS:-([0-9]+)\}.*/\1/p' "$ROOT/formal/scripts/verify-kani.sh")
[[ "$limit" =~ ^[0-9]+$ ]] || fail "no default for KANI_TIMEOUT_SECONDS: '$limit'"
total=$((120 + 3000 + 389 + 4 * limit))
((total <= 90 * 60)) || fail "four proofs stopped after $limit s need $total s, more than the 90 minutes of the job"
echo "ok  four proofs stopped after $limit s fit in the 90 minutes of the job ($total s)"
