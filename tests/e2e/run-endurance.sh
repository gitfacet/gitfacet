#!/usr/bin/env bash
# Endurance harness (#16): the all-in-one image (dist/) survives a long series of writes without
# josh-proxy's internal repository exceeding its 32-packfile limit.
#
# josh-proxy r26.08.28 stops reading its repo past 32 packs ("The slotmap turned out to be too
# small with 32 entries"); each clone adds one, each push adds two. The gateway repacks them
# itself (GITACL_JOSH_DIR set by entrypoint.sh, thresholds 20 and 28): no manual repacking is
# performed by this harness.
#
# Flow: hardened container (same options as the security gate) in front of a local Git upstream;
# N rounds (default 45) of fresh clone then push by an authorized identity.
# Verifies: all clones and pushes succeed, upstream receives N commits, never more than 28 packs
# observed, at least one "josh pack repack" line in the log, zero "slotmap" lines.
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
HARD=28
CONT=gitacl-endurance
JOSH_DIR=/tmp/josh-data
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
  -e JOSH_REMOTE=http://upstream:80 \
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

packs() {
  docker exec "$CONT" sh -c "ls '$JOSH_DIR/overlay/objects/pack' 2>/dev/null | grep -c '\.pack\$'" | tr -d '\r'
}

# --- Rounds ---
# shellcheck disable=SC2034 # read by D (core/lib.sh)
SC=endurance
max=0 clones=0 pushes=0 failures=0
echo "Endurance: $ROUNDS clones and $ROUNDS pushes..."
for i in $(seq 1 "$ROUNDS"); do
  if clone alice "r$i"; then clones=$((clones + 1)); else
    failures=$((failures + 1)); echo "  round $i: clone failed" >&2; printf '%s\n' "$OUT" | tail -5 >&2
  fi
  n="$(packs)"; [ "${n:-0}" -gt "$max" ] && max="$n"
  if [ -d "$(D "r$i")/.git" ]; then
    put "r$i" dev/endurance.md "round $i"
    commit "r$i" "endurance: round $i"
    if push alice "r$i"; then pushes=$((pushes + 1)); else
      failures=$((failures + 1)); echo "  round $i: push failed" >&2; printf '%s\n' "$OUT" | tail -5 >&2
    fi
  fi
  n="$(packs)"; [ "${n:-0}" -gt "$max" ] && max="$n"
  rm -rf "$(D "r$i")"
  [ $((i % 5)) -eq 0 ] && echo "  round $i: $n packs (max $max)"
done

# josh mirror (upstream copy, not repacked by gateway): reported for information.
mirror="$(docker exec "$CONT" sh -c "ls '$JOSH_DIR/mirror/objects/pack' 2>/dev/null | grep -c '\.pack\$'" | tr -d '\r')"
docker logs "$CONT" >"$LOG" 2>&1
repacks="$(grep -cE 'josh pack repack|regroupement des paquets de josh' "$LOG")"
slotmap="$(grep -ci 'slotmap' "$LOG")"
added=$(( $(up_count) - BASE_COUNT ))

echo
echo "successful clones   : $clones/$ROUNDS"
echo "successful pushes   : $pushes/$ROUNDS"
echo "commits upstream    : $added"
echo "packs (max)         : $max (limit $HARD)"
echo "mirror packs        : ${mirror:-?} (info)"
echo "repacks             : $repacks"
echo "'slotmap' lines     : $slotmap"

ok=1
[ "$clones" -eq "$ROUNDS" ] && [ "$pushes" -eq "$ROUNDS" ] && [ "$failures" -eq 0 ] || { echo "FAIL: failed operations" >&2; ok=0; }
[ "$added" -eq "$ROUNDS" ] || { echo "FAIL: $added commits upstream, expected $ROUNDS" >&2; ok=0; }
[ "$max" -le "$HARD" ] || { echo "FAIL: $max packs observed (> $HARD)" >&2; ok=0; }
[ "$repacks" -ge 1 ] || { echo "FAIL: no repack logged" >&2; ok=0; }
[ "$slotmap" -eq 0 ] || { echo "FAIL: josh saturated (slotmap)" >&2; grep -i slotmap "$LOG" | head -3 >&2; ok=0; }
[ "$ok" -eq 1 ] && echo "endurance: OK"
[ "$ok" -eq 1 ]
