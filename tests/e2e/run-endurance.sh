#!/usr/bin/env bash
# Endurance harness: the all-in-one image survives a long series of writes without
# corrupting the native materialized facet repositories. The native maintenance API owns
# reader/writer coordination when invoked. This harness deliberately never runs `git repack` inside
# the live container, because that would bypass the engine lock and race an active reader.
#
# Flow: hardened container (same options as the security gate) in front of a local Git upstream;
# N rounds (default 45) of fresh clone then push by an authorized identity.
# Verifies: all clones and pushes succeed, upstream receives N commits, native facet objects pass
# `git fsck`, and no slotmap or corruption errors are logged. Pack count is reported for sizing.
#
# Usage: tests/e2e/run-endurance.sh
#   ENDURANCE_ROUNDS=45     number of rounds
#   ENDURANCE_IMAGE=...     already built image (otherwise dist/assemble.sh + docker build)
#   KEEP=1                  keep container and upstream on exit
set -u -o pipefail

export GITACL_CORE_PROJECT="${GITACL_CORE_PROJECT:-gitacl-endurance}"
export CORE_WORK="${CORE_WORK:-$(cd "$(dirname "$0")" && pwd)/.work/endurance}"
HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck disable=SC1091
. "$HERE/core/lib.sh"

ROUNDS="${ENDURANCE_ROUNDS:-45}"
RUNNER_ARCH="$(uname -m)"
CONT=gitacl-endurance
LOG="$WORK/container.log"

endurance_down() {
  docker logs "$CONT" >"$LOG" 2>&1 || true
  if [ -z "${KEEP:-}" ]; then
    docker rm -f "$CONT" >/dev/null 2>&1
    compose down -v -t 3 >/dev/null 2>&1
  fi
}
trap endurance_down EXIT

fail() { echo "endurance: $*" >&2; exit 1; }

# Keep the complete client output and a gateway snapshot for every failed round. Git often
# reports only "unexpected disconnect" while the useful HTTP or engine error is in the gateway.
record_failure() {
  local kind round output gateway_log state_file cgroup_file tmp_file
  kind="$1"
  round="$2"
  output="$3"
  gateway_log="$WORK/gateway-${kind}-${round}.log"
  state_file="$WORK/container-state-${kind}-${round}.txt"
  cgroup_file="$WORK/container-cgroup-${kind}-${round}.txt"
  tmp_file="$WORK/container-tmp-${kind}-${round}.txt"
  printf '%s\n' "$output" >"$WORK/git-${kind}-${round}.stderr"
  docker logs "$CONT" >"$gateway_log" 2>&1 || true
  docker inspect --format '{{.State.Status}} {{.State.OOMKilled}} {{.State.ExitCode}}' "$CONT" \
    >"$state_file" 2>&1 || true
  docker exec "$CONT" sh -c '
    for file in /sys/fs/cgroup/memory.events /sys/fs/cgroup/memory.current /sys/fs/cgroup/pids.current /sys/fs/cgroup/pids.events; do
      echo "--- $file ---"
      cat "$file" 2>/dev/null || true
    done
  ' >"$cgroup_file" 2>&1 || true
  docker exec "$CONT" df /tmp >"$tmp_file" 2>&1 || true
  {
    echo "endurance: $kind failed in round $round"
    echo "--- complete git output ---"
    printf '%s\n' "$output"
    echo "--- gateway log tail ---"
    tail -100 "$gateway_log" || true
    echo "--- container state ---"
    cat "$state_file" || true
    echo "--- container cgroup ---"
    cat "$cgroup_file" || true
    echo "--- container /tmp ---"
    cat "$tmp_file" || true
    echo "--- gateway log file: $gateway_log ---"
  } >&2
}

run_rounds() {
  # shellcheck disable=SC2034 # consumed by D from core/lib.sh
  SC=endurance
  clones=0
  pushes=0
  failures=0
  for i in $(seq 1 "$ROUNDS"); do
    if clone alice "r$i"; then
      clones=$((clones + 1))
    else
      failures=$((failures + 1))
      record_failure clone "$i" "$OUT"
    fi
    if [ -d "$(D "r$i")/.git" ]; then
      put "r$i" dev/endurance.md "round $i"
      commit "r$i" "endurance: round $i"
      if push alice "r$i"; then
        pushes=$((pushes + 1))
      else
        failures=$((failures + 1))
        record_failure push "$i" "$OUT"
      fi
      rm -rf "$(D "r$i")"
    fi
    # Do not run git maintenance here. FacetEngine must coordinate repack with ReaderGuard and
    # the repository writer lock. The final fsck below checks the result without mutating it.
  done
}

# A hermetic round-loop mode is used by the CI regression test. It exercises the exact failure
# handling above without starting Docker or an upstream repository.
if [ "${ENDURANCE_TEST_MODE:-0}" = 1 ]; then
  trap - EXIT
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
      OUT="fatal: simulated push disconnect\ngit stderr: simulated server failure"
      return 1
    fi
    OUT=""
  }
  run_rounds
  printf 'successful clones: %s/%s\nsuccessful pushes: %s/%s\nfailures: %s\n' \
    "$clones" "$ROUNDS" "$pushes" "$ROUNDS" "$failures"
  [ "$failures" -eq 0 ]
  exit $?
fi

storage_repositories() {
  docker exec "$CONT" sh -c 'find /tmp/git-acl -type d \( -name main.git -o -name facets.git \) -print | sort'
}

verify_facet_integrity() {
  local repo failures=0 main_checked=0 facets_checked=0 repositories slug log_file
  repositories="$(storage_repositories)" || {
    echo "endurance: could not discover storage repositories" >&2
    return 1
  }
  while IFS= read -r repo; do
    [ -n "$repo" ] || continue
    case "$(basename "$repo")" in
      main.git) main_checked=$((main_checked + 1)) ;;
      facets.git) facets_checked=$((facets_checked + 1)) ;;
    esac
    slug="$(printf '%s' "${repo#/}" | tr '/ ' '__')"
    log_file="$WORK/fsck-${slug}.log"
    if ! docker exec "$CONT" git --git-dir="$repo" fsck --full --no-dangling --no-progress \
        >"$log_file" 2>&1; then
      failures=$((failures + 1))
      echo "endurance: repository integrity check failed for $repo" >&2
      cat "$log_file" >&2
    fi
  done <<EOF
$repositories
EOF
  echo "integrity repos   : $((main_checked + facets_checked)) (main.git=$main_checked, facets.git=$facets_checked)"
  if [ "$main_checked" -eq 0 ] || [ "$facets_checked" -eq 0 ]; then
    echo "endurance: missing required storage repositories (main.git=$main_checked, facets.git=$facets_checked)" >&2
    return 1
  fi
  return "$failures"
}

# --- Image ---
IMAGE="${ENDURANCE_IMAGE:-}"
if [ -z "$IMAGE" ]; then
  IMAGE=git-acl-dist:endurance
  echo "Building ${IMAGE}..."
  rm -rf "$WORK/dist"
  "$REPO_ROOT/dist/assemble.sh" "$WORK/dist" >"$WORK/assemble.log" 2>&1 \
    || { tail -20 "$WORK/assemble.log" >&2; fail "image assembly"; }
  docker build -q -t "$IMAGE" "$WORK/dist" >"$WORK/build.log" 2>&1 \
    || { tail -20 "$WORK/build.log" >&2; fail "image build"; }
fi

# --- Upstream and dataset ---
echo "Starting upstream ($PROJECT)..."
compose up -d --build --quiet-pull upstream >"$WORK/compose-up.log" 2>&1 \
  || { cat "$WORK/compose-up.log" >&2; fail "upstream startup"; }
# Same root as core/lib.sh's seed_all: antoine and etienne are the repository admins (ADR-019).
seed_build "$WORK/seed" $'version: 2\ngrants:\n  "@all": read\n  antoine: admin\n  etienne: admin' $'\n  "@all": read'
up_exec new-repo private depot >/dev/null 2>&1 || compose exec -T upstream new-repo private depot >/dev/null
up_exec sh -c "cat >/tmp/seed.bundle && git -C $REPO_PATH fetch -q /tmp/seed.bundle '+main:refs/heads/main' && rm -f /tmp/seed.bundle" \
  <"$WORK/seed.bundle" || fail "dataset loading"
BASE_COUNT="$(up_count)"

# --- Hardened all-in-one container (security gate options) ---
# Virtual tmpfs limit covers the #90 2 * size + 2 GiB free-space threshold on /tmp
# (tmpfs pages count against --memory, so 4g covers the 3g tmpfs plus process headroom).
docker rm -f "$CONT" >/dev/null 2>&1
docker run -d --name "$CONT" \
  --read-only \
  --tmpfs /tmp:rw,noexec,nosuid,nodev,size=3g,uid=2001,gid=2001,mode=0700 \
  --cap-drop=ALL \
  --security-opt=no-new-privileges:true \
  --user 2001:2001 \
  --pids-limit 256 --memory 4g \
  --network "${PROJECT}_default" \
  -p 127.0.0.1::8080 \
  -e IDENTITY_PROVIDER=dev -e GITACL_DEV_ALLOW_REMOTE=1 \
  -e GITACL_REPO=private/depot -e UPSTREAM_BACKEND=local-git \
  -e GITACL_CACHE_DIR=/tmp/git-acl -e GITACL_STATE_DIR=/tmp/git-acl -e GITACL_UPSTREAM_URL=http://upstream:80 \
  -e GITACL_UPSTREAM_USER=svc -e GITACL_UPSTREAM_TOKEN=jeton-de-service-amont \
  "$IMAGE" >/dev/null || fail "container startup"
port="$(docker port "$CONT" 8080 | sed -nE 's/.*:([0-9]+)$/\1/p' | head -1)"
GW="http://127.0.0.1:$port"
# shellcheck disable=SC2034 # read by clone (core/lib.sh)
URL="$GW/private/depot.git"
for _ in $(seq 1 120); do
  [ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready")" = 200 ] && break
  sleep 0.5
done
[ "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "$GW/ready")" = 200 ] \
  || { docker logs "$CONT" 2>&1 | tail -20 >&2; fail "container not ready"; }

# The harness observes native maintenance logs and never mutates the repository outside the
# engine's ReaderGuard and writer lock.
run_rounds
added=$(( $(up_count) - BASE_COUNT ))
docker logs "$CONT" >"$LOG" 2>&1
reader_guards="$(grep -ci 'ReaderGuard' "$LOG" || true)"
repack_lines="$(grep -ciE 'repack|maintenance' "$LOG" || true)"
packfiles="$(docker exec "$CONT" sh -c 'find /tmp/git-acl -type f -name "*.pack" | wc -l' 2>/dev/null | tr -d '[:space:]')"
[ -n "$packfiles" ] || packfiles=0
integrity_failures=0
verify_facet_integrity || integrity_failures=$?

echo "runner architecture: $RUNNER_ARCH"
[ "$RUNNER_ARCH" = x86_64 ] || echo "WARNING: release image is linux/amd64 on $RUNNER_ARCH; emulation can cause timeouts" >&2
echo "successful clones : $clones/$ROUNDS"
echo "successful pushes : $pushes/$ROUNDS"
echo "commits upstream  : $added"
echo "ReaderGuard lines : $reader_guards"
echo "maintenance lines: $repack_lines"
echo "facet packfiles  : $packfiles"
echo "integrity errors : $integrity_failures"
ok=1
[ "$clones" -eq "$ROUNDS" ] && [ "$pushes" -eq "$ROUNDS" ] && [ "$failures" -eq 0 ] || ok=0
[ "$added" -eq "$ROUNDS" ] || ok=0
[ "$(grep -ci 'slotmap' "$LOG" || true)" -eq 0 ] || ok=0
[ "$integrity_failures" -eq 0 ] || ok=0
[ "$ok" -eq 1 ] && echo "endurance: OK"
[ "$ok" -eq 1 ]
