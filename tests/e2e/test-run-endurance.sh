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
# shellcheck disable=SC2030,SC2031 # PATH is intentionally scoped to the harness subprocess
output="$(
  PATH="$bin:$PATH" \
  CORE_WORK="$work/work" \
  ENDURANCE_TEST_MODE=1 ENDURANCE_ROUNDS=3 \
  bash "$HERE/run-endurance.sh" 2>&1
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
