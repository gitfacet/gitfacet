#!/usr/bin/env bash
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/endurance-harness.XXXXXX")"
bin="$work/bin"
mkdir -p "$bin"
trap 'rm -rf "$work"' EXIT

cat >"$bin/docker" <<'EOF'
#!/usr/bin/env bash
set -u
case "${1:-}" in
  logs)
    printf '%s\n' 'INFO gateway request accepted' 'ERROR simulated gateway push failure'
    ;;
  inspect)
    printf '%s\n' 'running false 0'
    ;;
  exec)
    if printf '%s\n' "$*" | grep -q 'df /tmp'; then
      printf '%s\n' 'Filesystem 1K-blocks Used Available Use% Mounted on' 'tmpfs 1 0 1 0% /tmp'
    else
      printf '%s\n' '--- /sys/fs/cgroup/memory.events ---' 'oom 0' '--- /sys/fs/cgroup/memory.current ---' '1'
    fi
    ;;
  rm|compose)
    ;;
  *)
    printf 'unexpected docker call: %s\n' "$*" >&2
    exit 1
    ;;
esac
EOF
chmod +x "$bin/docker"

record_failure_source="$work/record-failure.sh"
awk '
  /^record_failure\(\) \{/ { capture = 1 }
  capture { print }
  capture && /^}$/ { exit }
' "$HERE/run-endurance.sh" >"$record_failure_source"
set +e
direct_output="$(
  exec 2>&1
  set -u
  # shellcheck disable=SC2030,SC2034 # consumed by the sourced function
  WORK="$work/direct" CONT=gitacl-endurance PATH="$bin:$PATH"
  mkdir -p "$WORK"
  # shellcheck disable=SC1090
  . "$record_failure_source"
  record_failure push 2 'fatal: direct regression'
  printf '%s\n' 'record_failure returned successfully'
)"
direct_rc=$?
set -e
[ "$direct_rc" -eq 0 ]
grep -Fq 'record_failure returned successfully' <<<"$direct_output"

set +e
# shellcheck disable=SC2030,SC2031,SC2034,SC2154,SC2329 # sourced harness consumes these names
output="$(
  exec 2>&1
  set -u
  export PATH="$bin:$PATH"
  export CORE_WORK="$work/work" ENDURANCE_ROUNDS=3 GITACL_CORE_PROJECT=endurance-test
  # shellcheck disable=SC1091
  . "$HERE/run-endurance.sh"
  D() { echo "$WORK/round-$1"; }
  clone() {
    local dir
    dir="$(D "$2")"
    rm -rf "$dir"
    mkdir -p "$dir/.git"
    OUT=""
  }
  put() { :; }
  commit() { :; }
  push() {
    printf '%s\n' "$2" >>"$WORK/push-rounds"
    if [ "$2" = r2 ]; then
      OUT=$'fatal: simulated push disconnect\ngit stderr: simulated server failure'
      return 1
    fi
    OUT=""
  }
  run_rounds
  printf 'successful clones: %s/%s\nsuccessful pushes: %s/%s\nfailures: %s\n' \
    "$clones" "$ROUNDS" "$pushes" "$ROUNDS" "$failures"
  [ "$failures" -eq 0 ]
)"
rc=$?
set -e

[ "$rc" -ne 0 ]
grep -Fq 'fatal: simulated push disconnect' <<<"$output"
grep -Fq 'ERROR simulated gateway push failure' <<<"$output"
grep -Fq 'successful clones: 3/3' <<<"$output"
grep -Fq 'successful pushes: 2/3' <<<"$output"
grep -Fq 'r1' "$work/work/push-rounds"
grep -Fq 'r2' "$work/work/push-rounds"
grep -Fq 'r3' "$work/work/push-rounds"
[ -s "$work/work/git-push-2.stderr" ]
[ -s "$work/work/gateway-push-2.log" ]
[ -s "$work/work/container-state-push-2.txt" ]
[ -s "$work/work/container-cgroup-push-2.txt" ]
[ -s "$work/work/container-tmp-push-2.txt" ]
printf '%s\n' 'run-endurance regression test passed'
